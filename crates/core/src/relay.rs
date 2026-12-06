//! 心臓部の組み立てと、外へ見せる窓口。

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Duration, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use crate::budget::Budget;
use crate::command::{Command, CommandError};
use crate::events::{Event, EventLog, unix_ms};
use crate::fanout::{Fanout, InputState, Phase};
use crate::ingest;
use crate::model::{
    ConfigError, DestinationConfig, DestinationState, InputConfig, InputId, RelayConfig, Secret,
};
use crate::queue::DestQueue;
use crate::record::{self, RecShared, RecState};
use crate::snapshot::{
    DestinationView, InputView, LastError, MemoryView, RecordingView, RelayView, Snapshot,
};
use crate::worker::{self, DestShared};

/// 状態の写しを書き出す間隔。
const SNAPSHOT_INTERVAL: Duration = Duration::from_secs(1);
/// たまっていてよい命令の数。
const COMMAND_QUEUE: usize = 64;

#[derive(Debug, Default, Clone)]
struct IngestStatus {
    accepting: bool,
    listen_error: Option<String>,
}

/// 直近1秒の受信量・送信量を出すための控え。
#[derive(Default)]
struct Rates {
    at: Option<Instant>,
    input_totals: [u64; 2],
    input_bps: [u64; 2],
    destination_totals: HashMap<String, u64>,
    destination_bps: HashMap<String, u64>,
}

/// 心臓部の中で共有するもの。
pub(crate) struct Ctx {
    pub config: RelayConfig,
    pub budget: Arc<Budget>,
    pub fanout: Fanout,
    pub events: EventLog,
    /// 入力のキー。動いている途中で取り替えられる。
    input_keys: Mutex<Vec<InputConfig>>,
    destinations: Mutex<BTreeMap<String, Arc<DestShared>>>,
    /// 録画。入力ごとに1本まで。
    recordings: Mutex<[Option<Arc<RecShared>>; 2]>,
    ingest: Mutex<IngestStatus>,
    rates: Mutex<Rates>,
    started: Instant,
}

impl Ctx {
    pub(crate) fn new(config: RelayConfig) -> Self {
        Self {
            budget: Budget::new(config.limits.global_budget_bytes),
            input_keys: Mutex::new(config.inputs.clone()),
            config,
            fanout: Fanout::default(),
            events: EventLog::default(),
            destinations: Mutex::new(BTreeMap::new()),
            recordings: Mutex::new([None, None]),
            ingest: Mutex::new(IngestStatus::default()),
            rates: Mutex::new(Rates::default()),
            started: Instant::now(),
        }
    }

    /// 送られてきたキーが、どの入力のものか。
    pub(crate) fn input_for_key(&self, key: &str) -> Option<InputId> {
        self.input_keys
            .lock()
            .expect("input keys lock")
            .iter()
            .find(|input| input.key.matches(key))
            .map(|input| input.id)
    }

    /// 入力のキーを取り替える。ほかの入力と同じキーや空のキーは受け付けない。
    fn set_input_key(&self, id: InputId, key: Secret) -> Result<(), ConfigError> {
        let mut inputs = self.input_keys.lock().expect("input keys lock");
        if key.is_empty() {
            return Err(ConfigError::Inputs("input key is empty"));
        }
        if inputs
            .iter()
            .any(|other| other.id != id && other.key == key)
        {
            return Err(ConfigError::Inputs("two inputs share the same key"));
        }
        let Some(input) = inputs.iter_mut().find(|input| input.id == id) else {
            return Err(ConfigError::Inputs("this input is not enabled"));
        };
        input.key = key;
        Ok(())
    }

    fn register(&self, shared: Arc<DestShared>) {
        self.destinations
            .lock()
            .expect("destinations lock")
            .insert(shared.config.id.clone(), shared);
    }

    /// 送信係が終わるときに呼ぶ。同じ ID で置き換えられていたら何もしない。
    pub(crate) fn unregister(&self, shared: &Arc<DestShared>) {
        let mut destinations = self.destinations.lock().expect("destinations lock");
        if destinations
            .get(&shared.config.id)
            .is_some_and(|current| Arc::ptr_eq(current, shared))
        {
            destinations.remove(&shared.config.id);
        }
    }

    fn destinations(&self) -> Vec<Arc<DestShared>> {
        self.destinations
            .lock()
            .expect("destinations lock")
            .values()
            .cloned()
            .collect()
    }

    fn recordings(&self) -> Vec<Arc<RecShared>> {
        self.recordings
            .lock()
            .expect("recordings lock")
            .iter()
            .flatten()
            .cloned()
            .collect()
    }

    /// 録画が終わったときに呼ぶ。同じ入力で録り直されていたら何もしない。
    pub(crate) fn forget_recording(&self, shared: &Arc<RecShared>) {
        let mut recordings = self.recordings.lock().expect("recordings lock");
        let place = &mut recordings[shared.input.index()];
        if place
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, shared))
        {
            *place = None;
        }
    }

    /// 1秒ごとの仕事：滞留時間の点検と、受信量・送信量の計算。
    fn tick(&self) {
        let now = Instant::now();
        let destinations = self.destinations();
        for destination in &destinations {
            destination.queue.check_age(now);
        }
        for recording in self.recordings() {
            recording.queue.check_age(now);
        }
        let mut rates = self.rates.lock().expect("rates lock");
        let elapsed = rates.at.map(|at| now.duration_since(at).as_secs_f64());
        let per_second = |delta: u64| match elapsed {
            Some(seconds) if seconds > 0.0 => (delta as f64 * 8.0 / seconds) as u64,
            _ => 0,
        };
        for slot in self.fanout.slots() {
            let index = slot.id().index();
            let total = slot.counters.received_bytes.load(Ordering::Relaxed);
            rates.input_bps[index] = per_second(total.saturating_sub(rates.input_totals[index]));
            rates.input_totals[index] = total;
        }
        let mut totals = HashMap::with_capacity(destinations.len());
        let mut bps = HashMap::with_capacity(destinations.len());
        for destination in &destinations {
            let id = &destination.config.id;
            let total = destination.sent_bytes.load(Ordering::Relaxed);
            let previous = rates.destination_totals.get(id).copied().unwrap_or(total);
            bps.insert(id.clone(), per_second(total.saturating_sub(previous)));
            totals.insert(id.clone(), total);
        }
        rates.destination_totals = totals;
        rates.destination_bps = bps;
        rates.at = Some(now);
    }

    fn snapshot(&self) -> Snapshot {
        let now = Instant::now();
        let rates = self.rates.lock().expect("rates lock");
        let ingest = self.ingest.lock().expect("ingest lock").clone();

        let inputs = self
            .config
            .inputs
            .iter()
            .map(|input| {
                let slot = self.fanout.slot(input.id);
                let view = slot.view();
                let counters = &slot.counters;
                let last_message = counters.last_message_unix_ms.load(Ordering::Relaxed);
                InputView {
                    id: input.id,
                    state: match view.state {
                        InputState::Idle => "idle",
                        InputState::Publishing => "publishing",
                        InputState::WaitingReconnect => "waiting_reconnect",
                    },
                    since_unix_ms: view.since.map(unix_ms),
                    bitrate_bps: rates.input_bps[input.id.index()],
                    received_bytes: counters.received_bytes.load(Ordering::Relaxed),
                    messages: counters.messages.load(Ordering::Relaxed),
                    last_message_unix_ms: (last_message > 0).then_some(last_message),
                    last_end_reason: view.last_end_reason,
                    video_codec: view.video_codec.map(|codec| codec.label()),
                    video_codec_verified: view.video_codec.map(|codec| codec.is_verified()),
                    audio_codec: view.audio_codec.map(|codec| codec.label()),
                    width: view.declared_video.map(|video| video.width),
                    height: view.declared_video.map(|video| video.height),
                    framerate: view.declared_video.and_then(|video| video.framerate),
                    keyframe_interval_min_ms: view.keyframe_interval_ms.map(|(min, _)| min),
                    keyframe_interval_max_ms: view.keyframe_interval_ms.map(|(_, max)| max),
                    timestamp_regressions: counters.timestamp_regressions.load(Ordering::Relaxed),
                    ignored_messages: counters.ignored_messages.load(Ordering::Relaxed),
                }
            })
            .collect();

        let destinations = self
            .destinations()
            .into_iter()
            .map(|destination| {
                let status = destination.status();
                let queue = destination.queue.stats(now);
                let (reason, retry_in_ms, attempt) = match status.state {
                    DestinationState::NeedsAttention { reason }
                    | DestinationState::NeedsResync { reason } => (Some(reason), None, None),
                    DestinationState::Backoff { until, attempt } => (
                        None,
                        Some(until.saturating_duration_since(now).as_millis() as u64),
                        Some(attempt),
                    ),
                    _ => (None, None, None),
                };
                DestinationView {
                    id: destination.config.id.clone(),
                    name: destination.config.name.clone(),
                    input: destination.config.input,
                    state: status.state.name(),
                    reason,
                    retry_in_ms,
                    attempt,
                    since_unix_ms: unix_ms(status.since),
                    last_connected_unix_ms: status.last_connected.map(unix_ms),
                    sent_bytes: destination.sent_bytes.load(Ordering::Relaxed),
                    send_rate_bps: rates
                        .destination_bps
                        .get(&destination.config.id)
                        .copied()
                        .unwrap_or(0),
                    queue_bytes: queue.bytes,
                    queue_age_ms: queue.oldest_age.as_millis() as u64,
                    reconnects: status.reconnects,
                    overflow_count: queue.overflow_count,
                    last_error: status.last_error.map(|error| LastError {
                        code: error.code,
                        at_unix_ms: unix_ms(error.at),
                        detail: error.detail,
                    }),
                }
            })
            .collect();

        Snapshot {
            at_unix_ms: unix_ms(SystemTime::now()),
            uptime_ms: now.duration_since(self.started).as_millis() as u64,
            relay: RelayView {
                accepting: ingest.accepting,
                listen_error: ingest.listen_error,
            },
            memory: MemoryView {
                payload_bytes: self.budget.used(),
                budget_bytes: self.budget.limit(),
            },
            inputs,
            destinations,
            recordings: self
                .recordings()
                .into_iter()
                .map(|recording| {
                    let queue = recording.queue.stats(now);
                    let (state, reason) = match recording.state() {
                        RecState::Starting => ("starting", None),
                        RecState::Recording => ("recording", None),
                        RecState::Failed(reason) => ("failed", Some(reason)),
                    };
                    RecordingView {
                        input: recording.input,
                        state,
                        reason,
                        dir: recording.dir.display().to_string(),
                        file_name: recording.file_name.clone(),
                        started_unix_ms: unix_ms(recording.started),
                        written_bytes: recording.written_bytes.load(Ordering::Relaxed),
                        position_ms: recording.position_ms.load(Ordering::Relaxed),
                        queue_bytes: queue.bytes,
                        queue_age_ms: queue.oldest_age.as_millis() as u64,
                    }
                })
                .collect(),
        }
    }
}

enum Message {
    Command(Command),
    Shutdown(oneshot::Sender<()>),
}

/// 動いている心臓部への窓口。
pub struct Relay {
    ctx: Arc<Ctx>,
    commands: mpsc::Sender<Message>,
    snapshots: watch::Receiver<Arc<Snapshot>>,
    supervisor: JoinHandle<()>,
}

impl Relay {
    /// 心臓部を起動する。受付はまだ始めない（[`Command::StartRelay`] を送る）。
    /// tokio の実行環境の中で呼ぶこと。
    pub fn start(
        config: RelayConfig,
        destinations: Vec<DestinationConfig>,
    ) -> Result<Relay, ConfigError> {
        config.validate()?;
        if destinations.len() > config.limits.max_destinations {
            return Err(ConfigError::Destination("too many destinations"));
        }
        for (index, destination) in destinations.iter().enumerate() {
            destination.validate()?;
            if destinations[..index]
                .iter()
                .any(|other| other.id == destination.id)
            {
                return Err(ConfigError::Destination("the same id is listed twice"));
            }
        }

        let ctx = Arc::new(Ctx::new(config));
        let (commands, receiver) = mpsc::channel(COMMAND_QUEUE);
        let (snapshot_tx, snapshots) = watch::channel(Arc::new(ctx.snapshot()));
        let supervisor = Supervisor {
            ctx: Arc::clone(&ctx),
            workers: BTreeMap::new(),
            retired: Vec::new(),
            recorders: [None, None],
            ingest: None,
        };
        let supervisor = tokio::spawn(supervisor.run(receiver, snapshot_tx, destinations));
        Ok(Relay {
            ctx,
            commands,
            snapshots,
            supervisor,
        })
    }

    /// 命令を送る。返事を待たずに戻る。結果は状態の写しと出来事に現れる。
    pub fn send(&self, command: Command) -> Result<(), CommandError> {
        match &command {
            Command::UpsertDestination(destination) => destination.validate()?,
            Command::UpsertDestinations(destinations) => {
                for destination in destinations {
                    destination.validate()?;
                }
            }
            _ => {}
        }
        self.commands
            .try_send(Message::Command(command))
            .map_err(|error| match error {
                mpsc::error::TrySendError::Full(_) => CommandError::Busy,
                mpsc::error::TrySendError::Closed(_) => CommandError::Closed,
            })
    }

    /// 1秒ごとに更新される状態の写し。
    pub fn snapshot(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.snapshots.clone()
    }

    /// いまの状態の写しをその場で作る（送受信量の欄は直近の1秒ごとの値）。
    pub fn snapshot_now(&self) -> Snapshot {
        self.ctx.snapshot()
    }

    /// 直近の出来事（古い順、最大200件）。
    pub fn events(&self) -> Vec<Event> {
        self.ctx.events.list()
    }

    /// 心臓部の外で起きたこと（通知を出せなかった、など）を、出来事の一覧に足す。
    /// 秘密情報は入れないこと。
    pub fn note(&self, code: &'static str, detail: impl Into<String>) {
        self.ctx.events.record(code, None, None, detail);
    }

    /// 止める。新しい入力を断り、決められた時間だけ残りを送ってから、すべての接続を閉じる。
    /// 戻ったときには、心臓部の仕事は1つも残っていない。
    pub async fn shutdown(self) {
        let (done, finished) = oneshot::channel();
        // 命令の列がいっぱいでも、止める合図は待ってでも届ける。
        if self.commands.send(Message::Shutdown(done)).await.is_ok() {
            // 送り主が落ちていたら、下の join で分かる。
            let _ = finished.await;
        }
        if let Err(error) = self.supervisor.await
            && error.is_panic()
        {
            std::panic::resume_unwind(error.into_panic());
        }
    }
}

struct WorkerHandle {
    cancel: CancellationToken,
    task: JoinHandle<()>,
    shared: Arc<DestShared>,
}

struct Supervisor {
    ctx: Arc<Ctx>,
    workers: BTreeMap<String, WorkerHandle>,
    /// 外した配信先の、まだ終わっていない送信係。
    retired: Vec<JoinHandle<()>>,
    /// 録画の書き込み係。入力ごとに1つまで。
    recorders: [Option<(CancellationToken, JoinHandle<()>)>; 2],
    ingest: Option<(CancellationToken, JoinHandle<()>)>,
}

impl Supervisor {
    async fn run(
        mut self,
        mut receiver: mpsc::Receiver<Message>,
        snapshots: watch::Sender<Arc<Snapshot>>,
        destinations: Vec<DestinationConfig>,
    ) {
        for destination in destinations {
            self.spawn_worker(destination, None);
        }
        let ticker_cancel = CancellationToken::new();
        let ticker = tokio::spawn(tick(
            Arc::clone(&self.ctx),
            snapshots,
            ticker_cancel.clone(),
        ));

        let mut done = None;
        while let Some(message) = receiver.recv().await {
            match message {
                Message::Command(command) => self.handle(command).await,
                Message::Shutdown(sender) => {
                    done = Some(sender);
                    break;
                }
            }
        }

        self.stop_ingest("relay_stopped").await;
        for handle in self.workers.values() {
            handle.cancel.cancel();
        }
        for (cancel, _) in self.recorders.iter().flatten() {
            cancel.cancel();
        }
        let recorders = std::mem::take(&mut self.recorders)
            .into_iter()
            .flatten()
            .map(|(_, task)| task);
        let tasks = std::mem::take(&mut self.workers)
            .into_values()
            .map(|handle| handle.task)
            .chain(std::mem::take(&mut self.retired))
            .chain(recorders);
        for task in tasks {
            if let Err(error) = task.await {
                self.ctx
                    .events
                    .record("destination_task_failed", None, None, error.to_string());
            }
        }
        ticker_cancel.cancel();
        if let Err(error) = ticker.await {
            self.ctx
                .events
                .record("snapshot_task_failed", None, None, error.to_string());
        }
        if let Some(done) = done {
            // 待っている側がもういなくても、止める仕事は済んでいる。
            let _ = done.send(());
        }
    }

    async fn handle(&mut self, command: Command) {
        self.retired.retain(|task| !task.is_finished());
        match command {
            Command::StartRelay => self.start_ingest().await,
            Command::StopRelay => self.stop_ingest("relay_stopped").await,
            Command::UpsertDestination(destination) => self.upsert(destination),
            Command::UpsertDestinations(destinations) => {
                for destination in destinations {
                    self.upsert(destination);
                }
            }
            Command::RemoveDestination(id) => {
                if let Some(handle) = self.workers.remove(&id) {
                    handle.cancel.cancel();
                    self.retired.push(handle.task);
                }
            }
            Command::StartDestinations(starts) => {
                for start in starts {
                    let Some(handle) = self.workers.get(&start.id) else {
                        continue;
                    };
                    let input = handle.shared.config.input;
                    let active = matches!(
                        *self.ctx.fanout.slot(input).phase().borrow(),
                        Phase::Active { .. }
                    );
                    if !active {
                        // 入力が来る前に予約はさせない。入力が始まるたびに、人が開始を決める。
                        self.ctx.events.record(
                            "destination_start_ignored",
                            Some(input),
                            Some(&start.id),
                            "the input is not active",
                        );
                        continue;
                    }
                    handle.shared.start(start.key);
                }
            }
            Command::StopDestinations(ids) => {
                for id in ids {
                    if let Some(handle) = self.workers.get(&id) {
                        handle.shared.stop();
                    }
                }
            }
            Command::RetryDestination(id) => {
                if let Some(handle) = self.workers.get(&id) {
                    // 待っているときだけ効く。配信中に届いた合図をためておかない。
                    handle.shared.retry.notify_waiters();
                }
            }
            Command::StartRecording {
                input,
                dir,
                file_name,
            } => self.start_recording(input, dir, file_name),
            Command::StopRecording(input) => {
                let index = input.index();
                if let Some((cancel, task)) = self.recorders[index].take() {
                    cancel.cancel();
                    // 残りを書き終えるのは待たない（命令の列を止めないため）。終わりは止めるときに見届ける。
                    self.retired.push(task);
                }
                // 失敗して止まっていた録画の知らせを片づける。録っている最中のものは、
                // 書き込み係が終わるときに自分で片づける。
                let mut recordings = self.ctx.recordings.lock().expect("recordings lock");
                if recordings[index]
                    .as_ref()
                    .is_some_and(|recording| matches!(recording.state(), RecState::Failed(_)))
                {
                    recordings[index] = None;
                }
            }
            Command::SetInputKey { input, key } => match self.ctx.set_input_key(input, key) {
                Ok(()) => self
                    .ctx
                    .events
                    .record("input_key_changed", Some(input), None, ""),
                Err(error) => self.ctx.events.record(
                    "input_key_rejected",
                    Some(input),
                    None,
                    error.to_string(),
                ),
            },
        }
    }

    fn start_recording(&mut self, input: InputId, dir: std::path::PathBuf, file_name: String) {
        let index = input.index();
        let ignore = |ctx: &Ctx, why: &'static str| {
            ctx.events
                .record("recording_start_ignored", Some(input), None, why);
        };
        if self.recorders[index]
            .as_ref()
            .is_some_and(|(_, task)| !task.is_finished())
        {
            return ignore(&self.ctx, "this input is already being recorded");
        }
        if !self.ctx.config.inputs.iter().any(|known| known.id == input) {
            return ignore(&self.ctx, "this input is not enabled");
        }
        if !matches!(
            *self.ctx.fanout.slot(input).phase().borrow(),
            Phase::Active { .. }
        ) {
            return ignore(&self.ctx, "the input is not active");
        }
        if file_name.is_empty() || file_name.contains(['/', '\\']) {
            return ignore(&self.ctx, "the file name is not valid");
        }
        let limits = &self.ctx.config.limits;
        let shared = Arc::new(RecShared::new(
            input,
            dir,
            file_name,
            DestQueue::new(limits.queue_max_bytes, limits.queue_max_age),
        ));
        self.ctx.recordings.lock().expect("recordings lock")[index] = Some(Arc::clone(&shared));
        let cancel = CancellationToken::new();
        let task = tokio::spawn(record::run(Arc::clone(&self.ctx), shared, cancel.clone()));
        if let Some((_, finished)) = self.recorders[index].replace((cancel, task)) {
            self.retired.push(finished);
        }
    }

    fn upsert(&mut self, destination: DestinationConfig) {
        if let Err(error) = destination.validate() {
            self.ctx.events.record(
                "destination_rejected",
                None,
                Some(&destination.id),
                error.to_string(),
            );
            return;
        }
        let previous = self.workers.remove(&destination.id);
        if previous.is_none() && self.workers.len() >= self.ctx.config.limits.max_destinations {
            self.ctx.events.record(
                "destination_rejected",
                None,
                Some(&destination.id),
                "the maximum number of destinations is reached",
            );
            return;
        }
        let previous = previous.map(|handle| {
            handle.cancel.cancel();
            handle.task
        });
        self.spawn_worker(destination, previous);
    }

    fn spawn_worker(&mut self, destination: DestinationConfig, previous: Option<JoinHandle<()>>) {
        let limits = &self.ctx.config.limits;
        let initial = if previous.is_some() {
            DestinationState::Stopping
        } else if destination.enabled {
            DestinationState::Idle
        } else {
            DestinationState::Disabled
        };
        let shared = Arc::new(DestShared::new(
            destination,
            DestQueue::new(limits.queue_max_bytes, limits.queue_max_age),
            initial,
        ));
        self.ctx.register(Arc::clone(&shared));
        let cancel = CancellationToken::new();
        let task = tokio::spawn(worker::run(
            Arc::clone(&self.ctx),
            Arc::clone(&shared),
            cancel.clone(),
            previous,
        ));
        self.workers.insert(
            shared.config.id.clone(),
            WorkerHandle {
                cancel,
                task,
                shared,
            },
        );
    }

    async fn start_ingest(&mut self) {
        if self.ingest.is_some() {
            return;
        }
        let address = self.ctx.config.ingest_addr;
        match TcpListener::bind(address).await {
            Ok(listener) => {
                let cancel = CancellationToken::new();
                let task =
                    tokio::spawn(ingest::run(listener, Arc::clone(&self.ctx), cancel.clone()));
                self.ingest = Some((cancel, task));
                *self.ctx.ingest.lock().expect("ingest lock") = IngestStatus {
                    accepting: true,
                    listen_error: None,
                };
                self.ctx
                    .events
                    .record("relay_started", None, None, address.to_string());
            }
            Err(error) => {
                let detail = format!("could not listen on {address}: {error}");
                self.ctx
                    .events
                    .record("relay_start_failed", None, None, detail.clone());
                *self.ctx.ingest.lock().expect("ingest lock") = IngestStatus {
                    accepting: false,
                    listen_error: Some(detail),
                };
            }
        }
    }

    async fn stop_ingest(&mut self, reason: &'static str) {
        let Some((cancel, task)) = self.ingest.take() else {
            return;
        };
        cancel.cancel();
        if let Err(error) = task.await {
            self.ctx
                .events
                .record("input_task_failed", None, None, error.to_string());
        }
        for slot in self.ctx.fanout.slots() {
            slot.end_session(reason);
        }
        self.ctx.ingest.lock().expect("ingest lock").accepting = false;
        self.ctx.events.record("relay_stopped", None, None, "");
    }
}

async fn tick(ctx: Arc<Ctx>, snapshots: watch::Sender<Arc<Snapshot>>, cancel: CancellationToken) {
    let mut interval = tokio::time::interval(SNAPSHOT_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = cancel.cancelled() => return,
            _ = interval.tick() => {
                ctx.tick();
                snapshots.send_replace(Arc::new(ctx.snapshot()));
            }
        }
    }
}
