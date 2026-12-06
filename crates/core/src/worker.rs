//! 送信係。配信先1件につき1つ動き、接続・書き込み・再接続をすべて自分だけで受け持つ。
//!
//! ほかの配信先の送信係とは何も共有しない（共有するのは読み取り専用のペイロードだけ）。
//! だから、この配信先が遅い・切れた・拒否された、のどれが起きても、ほかは止まらない。

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use rustls::pki_types::ServerName;
use splitfeed_rtmp::amf0::Value;
use splitfeed_rtmp::chunk::{DecoderLimits, RawMessage};
use splitfeed_rtmp::message::{Command, type_id};
use tokio::net::{TcpStream, lookup_host};
use tokio::sync::{Notify, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Duration, timeout, timeout_at};
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;

use crate::backoff;
use crate::fanout::{AttachError, Phase, Resync};
use crate::media::MessageKind;
use crate::model::{DestinationConfig, DestinationState, ReasonCode, Scheme, Secret, StartPolicy};
use crate::queue::{DestQueue, Overflow};
use crate::relay::Ctx;
use crate::session::{
    CSID_AUDIO, CSID_DATA, CSID_VIDEO, Framed, SEND_CHUNK_SIZE, SessionError, Transport,
    handshake_client,
};

/// 閉じるときの挨拶（配信終了の知らせ）にかけてよい時間。
const GOODBYE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub(crate) struct LastError {
    pub code: ReasonCode,
    pub at: SystemTime,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Status {
    pub state: DestinationState,
    pub since: SystemTime,
    pub last_connected: Option<SystemTime>,
    pub reconnects: u64,
    pub last_error: Option<LastError>,
}

/// 送信係と、状態の写しを作る側とで共有するもの。
pub(crate) struct DestShared {
    pub config: DestinationConfig,
    pub queue: Arc<DestQueue>,
    pub sent_bytes: AtomicU64,
    /// 要確認からの手動再試行の合図。
    pub retry: Notify,
    /// 送ってよいかどうか。開始の命令で `true`、停止の命令と入力の終わりで決まりの値に戻る。
    armed: watch::Sender<bool>,
    /// 配信のたびに変わるキー。保存せず、ここにだけ置く。
    session_key: Mutex<Option<Secret>>,
    status: Mutex<Status>,
}

impl DestShared {
    pub fn new(
        config: DestinationConfig,
        queue: Arc<DestQueue>,
        initial: DestinationState,
    ) -> Self {
        Self {
            config,
            queue,
            sent_bytes: AtomicU64::new(0),
            retry: Notify::new(),
            armed: watch::Sender::new(false),
            session_key: Mutex::new(None),
            status: Mutex::new(Status {
                state: initial,
                since: SystemTime::now(),
                last_connected: None,
                reconnects: 0,
                last_error: None,
            }),
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().expect("status lock").clone()
    }

    fn update(&self, change: impl FnOnce(&mut Status)) {
        change(&mut self.status.lock().expect("status lock"));
    }

    /// 送り始めてよい、と知らせる。配信のたびに変わるキーは、ここで受け取る。
    pub fn start(&self, key: Option<Secret>) {
        if self.config.key_per_session
            && let Some(key) = key
            && !key.is_empty()
        {
            *self.session_key.lock().expect("session key lock") = Some(key);
            // キーを断られて要確認になっていたら、新しいキーでつなぎ直させる。
            self.retry.notify_waiters();
        }
        self.armed.send_replace(true);
    }

    /// 送るのをやめる、と知らせる。配信のたびに変わるキーは忘れる。
    pub fn stop(&self) {
        self.session_key.lock().expect("session key lock").take();
        self.armed.send_replace(false);
    }

    /// 入力が終わったときの状態に戻す。
    fn reset(&self) {
        self.session_key.lock().expect("session key lock").take();
        self.armed
            .send_replace(self.config.start == StartPolicy::WithInput);
    }

    /// いま使えるキー。配信のたびに変わる配信先で、まだ受け取っていなければ `None`。
    fn key(&self) -> Option<Secret> {
        if self.config.key_per_session {
            self.session_key.lock().expect("session key lock").clone()
        } else {
            Some(self.config.stream_key.clone())
        }
    }
}

/// うまくいかなかった理由。
#[derive(Debug)]
pub(crate) struct Failure {
    pub code: ReasonCode,
    pub detail: String,
}

impl Failure {
    fn new(code: ReasonCode, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }

    /// 人が直すまで自動では再試行しないものかどうか。
    fn needs_attention(&self) -> bool {
        matches!(
            self.code,
            ReasonCode::AuthRejected
                | ReasonCode::ConnectRejected
                | ReasonCode::TlsCertificateInvalid
                | ReasonCode::InvalidConfig
        )
    }
}

impl From<SessionError> for Failure {
    fn from(error: SessionError) -> Self {
        match error {
            SessionError::Io(error) => io_failure(error),
            SessionError::Protocol(error) => Failure::new(ReasonCode::Protocol, error.to_string()),
        }
    }
}

fn overloaded(overflow: Overflow) -> Failure {
    Failure::new(
        overflow.reason(),
        "the queue reached its limit; disconnected this destination only",
    )
}

fn io_failure(error: std::io::Error) -> Failure {
    use std::io::ErrorKind;
    let code = match error.kind() {
        ErrorKind::UnexpectedEof
        | ErrorKind::ConnectionReset
        | ErrorKind::ConnectionAborted
        | ErrorKind::BrokenPipe => ReasonCode::RemoteClosed,
        _ => ReasonCode::Io,
    };
    Failure::new(code, error.to_string())
}

fn tls_failure(error: std::io::Error) -> Failure {
    let certificate = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        .is_some_and(|inner| matches!(inner, rustls::Error::InvalidCertificate(_)));
    let code = if certificate {
        ReasonCode::TlsCertificateInvalid
    } else {
        ReasonCode::TlsHandshakeFailed
    };
    Failure::new(code, error.to_string())
}

/// 配信先が返した文字列を、記録に残してよい形にする。
/// 英数字と一部の記号だけ残し、万一キーが混じっていたら伏せる。
fn safe_code(raw: &str, key: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(80)
        .collect();
    if !key.is_empty() && cleaned.contains(key) {
        "[redacted]".to_owned()
    } else {
        cleaned
    }
}

enum Next {
    WaitInput,
    /// 送ってよいと言われるまで（とキーがそろうまで）待つ。
    Gate,
    Connect,
    Backoff(Failure),
    Attention(Failure),
    Resync {
        epoch: u64,
        cause: Resync,
    },
    Exit,
}

enum LiveEnd {
    Cancelled,
    InputEnded,
    /// 送るのをやめるよう言われた。
    Stopped,
    Failed(Failure),
}

struct Worker {
    ctx: Arc<Ctx>,
    shared: Arc<DestShared>,
    cancel: CancellationToken,
    attempt: u32,
    /// いまの接続で使っているキー。
    key: Secret,
}

pub(crate) async fn run(
    ctx: Arc<Ctx>,
    shared: Arc<DestShared>,
    cancel: CancellationToken,
    previous: Option<JoinHandle<()>>,
) {
    let mut worker = Worker {
        ctx,
        shared,
        cancel,
        attempt: 0,
        key: Secret::new(""),
    };
    if let Some(previous) = previous
        && let Err(error) = previous.await
    {
        worker.event("destination_task_failed", error.to_string());
    }
    worker.main().await;
    worker.set(DestinationState::Stopping);
    worker.ctx.unregister(&worker.shared);
}

impl Worker {
    fn id(&self) -> &str {
        &self.shared.config.id
    }

    fn event(&self, code: &'static str, detail: impl Into<String>) {
        self.ctx.events.record(
            code,
            Some(self.shared.config.input),
            Some(self.id()),
            detail,
        );
    }

    fn set(&self, state: DestinationState) {
        let mut changed = false;
        self.shared.update(|status| {
            if status.state.name() != state.name() {
                changed = true;
                status.since = SystemTime::now();
            }
            status.state = state;
            if matches!(state, DestinationState::Live) {
                status.last_connected = Some(SystemTime::now());
            }
        });
        if changed {
            let detail = match state {
                DestinationState::NeedsAttention { reason }
                | DestinationState::NeedsResync { reason } => {
                    format!("{} ({})", state.name(), reason.as_str())
                }
                _ => state.name().to_owned(),
            };
            self.event("destination_state", detail);
        }
    }

    fn record_failure(&self, failure: &Failure) {
        self.shared.update(|status| {
            status.last_error = Some(LastError {
                code: failure.code,
                at: SystemTime::now(),
                detail: failure.detail.clone(),
            });
        });
        let code = if failure.code.is_overload() {
            "destination_overloaded"
        } else {
            "destination_failed"
        };
        self.event(
            code,
            format!("{}: {}", failure.code.as_str(), failure.detail),
        );
    }

    async fn main(&mut self) {
        if !self.shared.config.enabled {
            self.set(DestinationState::Disabled);
            self.cancel.cancelled().await;
            return;
        }
        let mut phase = self.ctx.fanout.slot(self.shared.config.input).phase();
        let mut next = Next::WaitInput;
        loop {
            next = match next {
                Next::WaitInput => {
                    self.shared.reset();
                    self.key = Secret::new("");
                    self.set(DestinationState::Idle);
                    match self.wait_active(&mut phase, None).await {
                        Some(_) => Next::Gate,
                        None => Next::Exit,
                    }
                }
                Next::Gate => self.wait_go(&mut phase).await,
                Next::Connect => self.connect_and_run(&mut phase).await,
                Next::Backoff(failure) => {
                    self.record_failure(&failure);
                    self.attempt += 1;
                    self.shared.update(|status| status.reconnects += 1);
                    let limits = &self.ctx.config.limits;
                    let delay = backoff::delay(
                        self.attempt,
                        limits.backoff_base,
                        limits.backoff_max,
                        rand::random::<f64>(),
                    );
                    self.set(DestinationState::Backoff {
                        until: Instant::now() + delay,
                        attempt: self.attempt,
                    });
                    let mut armed = self.shared.armed.subscribe();
                    tokio::select! {
                        _ = self.cancel.cancelled() => Next::Exit,
                        _ = wait_over(&mut phase, None) => Next::WaitInput,
                        _ = wait_disarmed(&mut armed) => Next::Gate,
                        _ = tokio::time::sleep(delay) => Next::Gate,
                    }
                }
                Next::Attention(failure) => {
                    self.record_failure(&failure);
                    self.attempt = 0;
                    self.set(DestinationState::NeedsAttention {
                        reason: failure.code,
                    });
                    let mut armed = self.shared.armed.subscribe();
                    tokio::select! {
                        _ = self.cancel.cancelled() => Next::Exit,
                        // 配信のたびに変わるキーは、入力が終わったら忘れる決まり。
                        // 断られたキーを次の入力まで持ち越さない。
                        _ = wait_over(&mut phase, None), if self.shared.config.key_per_session => {
                            Next::WaitInput
                        }
                        _ = wait_disarmed(&mut armed) => Next::Gate,
                        _ = self.shared.retry.notified() => {
                            self.event("destination_retry_requested", "");
                            Next::Gate
                        }
                    }
                }
                Next::Resync { epoch, cause } => {
                    self.set(DestinationState::NeedsResync {
                        reason: cause.reason(),
                    });
                    let mut armed = self.shared.armed.subscribe();
                    tokio::select! {
                        _ = wait_disarmed(&mut armed) => Next::Gate,
                        active = self.wait_active(&mut phase, Some(epoch)) => match active {
                            Some(_) => Next::Gate,
                            None => Next::Exit,
                        },
                    }
                }
                Next::Exit => break,
            };
        }
    }

    /// 入力が始まるのを待つ。`after` があれば、それより新しい入力を待つ。
    /// 止めるよう言われたら `None`。
    async fn wait_active(
        &self,
        phase: &mut watch::Receiver<Phase>,
        after: Option<u64>,
    ) -> Option<u64> {
        loop {
            if let Phase::Active { epoch, .. } = *phase.borrow_and_update()
                && after.is_none_or(|old| epoch > old)
            {
                return Some(epoch);
            }
            tokio::select! {
                _ = self.cancel.cancelled() => return None,
                changed = phase.changed() => {
                    if changed.is_err() {
                        return None;
                    }
                }
            }
        }
    }

    /// 送ってよいと言われ、キーもそろうまで待つ。入力がなければ、入力待ちへ戻る。
    async fn wait_go(&self, phase: &mut watch::Receiver<Phase>) -> Next {
        let mut armed = self.shared.armed.subscribe();
        loop {
            let go = *armed.borrow_and_update();
            let has_key = self.shared.key().is_some();
            if matches!(*phase.borrow(), Phase::Active { .. }) {
                if go && has_key {
                    return Next::Connect;
                }
                self.set(if has_key {
                    DestinationState::Held
                } else {
                    DestinationState::NeedsKey
                });
            }
            tokio::select! {
                _ = self.cancel.cancelled() => return Next::Exit,
                _ = wait_over(phase, None) => return Next::WaitInput,
                changed = armed.changed() => {
                    if changed.is_err() {
                        return Next::Exit;
                    }
                }
            }
        }
    }

    async fn connect_and_run(&mut self, phase: &mut watch::Receiver<Phase>) -> Next {
        let Some(key) = self.shared.key() else {
            return Next::Gate;
        };
        self.key = key;
        let mut armed = self.shared.armed.subscribe();
        self.set(DestinationState::Connecting);
        let connected = tokio::select! {
            _ = self.cancel.cancelled() => return Next::Exit,
            _ = wait_over(phase, None) => return Next::WaitInput,
            _ = wait_disarmed(&mut armed) => return Next::Gate,
            result = connect(&self.ctx, &self.shared.config, &self.key) => result,
        };
        let (mut framed, stream_id) = match connected {
            Ok(connected) => connected,
            Err(failure) => return self.failed(failure),
        };

        let slot = self.ctx.fanout.slot(self.shared.config.input);
        let generation =
            match slot.attach(self.id(), Arc::clone(&self.shared.queue), Instant::now()) {
                Ok(generation) => generation,
                Err(AttachError::NoInput) => {
                    self.goodbye(&mut framed, stream_id).await;
                    return Next::WaitInput;
                }
                Err(AttachError::Resync(cause)) => {
                    self.goodbye(&mut framed, stream_id).await;
                    return match *phase.borrow() {
                        Phase::Active { epoch, .. } => Next::Resync { epoch, cause },
                        Phase::Idle => Next::WaitInput,
                    };
                }
            };
        self.set(DestinationState::Live);
        let live_since = Instant::now();

        let end = self
            .live(&mut framed, stream_id, phase, generation, &mut armed)
            .await;
        match end {
            LiveEnd::Cancelled | LiveEnd::InputEnded | LiveEnd::Stopped => {
                self.set(DestinationState::Stopping);
                self.shared.queue.close();
                self.drain(&mut framed, stream_id).await;
                slot.detach(self.id());
                self.goodbye(&mut framed, stream_id).await;
                match end {
                    LiveEnd::Cancelled => Next::Exit,
                    LiveEnd::Stopped => {
                        self.attempt = 0;
                        self.key = Secret::new("");
                        Next::Gate
                    }
                    _ => Next::WaitInput,
                }
            }
            LiveEnd::Failed(failure) => {
                slot.detach(self.id());
                // 十分長く配信できていたなら、待ち時間を最初の値に戻す。
                if live_since.elapsed() >= self.ctx.config.limits.backoff_max {
                    self.attempt = 0;
                }
                self.failed(failure)
            }
        }
    }

    fn failed(&self, failure: Failure) -> Next {
        if failure.needs_attention() {
            Next::Attention(failure)
        } else {
            Next::Backoff(failure)
        }
    }

    /// 配信中。待ち行列から取り出して送り、配信先からの知らせも読む。
    async fn live(
        &self,
        framed: &mut Framed<Transport>,
        stream_id: u32,
        phase: &mut watch::Receiver<Phase>,
        generation: u64,
        armed: &mut watch::Receiver<bool>,
    ) -> LiveEnd {
        let write_timeout = self.ctx.config.limits.write_timeout;
        loop {
            tokio::select! {
                _ = self.cancel.cancelled() => return LiveEnd::Cancelled,
                _ = wait_over(phase, Some(generation)) => return LiveEnd::InputEnded,
                _ = wait_disarmed(armed) => return LiveEnd::Stopped,
                popped = self.shared.queue.pop() => {
                    let message = match popped {
                        Ok(message) => message,
                        Err(overflow) => return LiveEnd::Failed(overloaded(overflow)),
                    };
                    let chunk_stream = match message.kind {
                        MessageKind::Video => CSID_VIDEO,
                        MessageKind::Audio => CSID_AUDIO,
                        MessageKind::Metadata => CSID_DATA,
                    };
                    let sending = framed.send(
                        chunk_stream,
                        message.kind.type_id(),
                        stream_id,
                        message.timestamp_ms,
                        &message.payload,
                    );
                    // 書き込みが進まないあいだに待ち行列があふれたら、待たずにここで切る。
                    let written = tokio::select! {
                        written = timeout(write_timeout, sending) => written,
                        overflow = self.shared.queue.overflowed() => {
                            return LiveEnd::Failed(overloaded(overflow));
                        }
                    };
                    match written {
                        Ok(Ok(())) => {
                            self.shared
                                .sent_bytes
                                .fetch_add(message.payload.len() as u64, Ordering::Relaxed);
                        }
                        Ok(Err(error)) => return LiveEnd::Failed(io_failure(error)),
                        Err(_) => {
                            return LiveEnd::Failed(Failure::new(
                                ReasonCode::WriteTimeout,
                                "a write did not finish in time",
                            ));
                        }
                    }
                }
                incoming = framed.read_message() => {
                    match incoming {
                        Ok(Some(message)) => {
                            if let Some(failure) = self.remote_error(&message) {
                                return LiveEnd::Failed(failure);
                            }
                        }
                        Ok(None) => {
                            return LiveEnd::Failed(Failure::new(
                                ReasonCode::RemoteClosed,
                                "the destination closed the connection",
                            ));
                        }
                        Err(error) => return LiveEnd::Failed(error.into()),
                    }
                    match timeout(write_timeout, framed.ack_if_due()).await {
                        Ok(Ok(())) => {}
                        Ok(Err(error)) => return LiveEnd::Failed(io_failure(error)),
                        Err(_) => {
                            return LiveEnd::Failed(Failure::new(
                                ReasonCode::WriteTimeout,
                                "a write did not finish in time",
                            ));
                        }
                    }
                }
            }
        }
    }

    /// 配信中に配信先から届いた知らせが、エラーかどうか。
    fn remote_error(&self, message: &RawMessage) -> Option<Failure> {
        if !matches!(
            message.type_id,
            type_id::COMMAND_AMF0 | type_id::COMMAND_AMF3
        ) {
            return None;
        }
        let command = Command::decode(message.type_id, &message.payload).ok()?;
        if command.name != "onStatus" || command.status_level() != Some("error") {
            return None;
        }
        let code = safe_code(
            command.status_code().unwrap_or("unknown"),
            self.key.expose(),
        );
        Some(Failure::new(ReasonCode::RemoteError, code))
    }

    /// 待ち行列に残った分を、決められた時間だけ送る。送れなかった分は捨てる。
    async fn drain(&self, framed: &mut Framed<Transport>, stream_id: u32) {
        let limits = &self.ctx.config.limits;
        let deadline = Instant::now() + limits.drain_timeout;
        let mut unsent = 0usize;
        while let Some(Ok(message)) = self.shared.queue.try_pop() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                unsent += 1;
                break;
            }
            let chunk_stream = match message.kind {
                MessageKind::Video => CSID_VIDEO,
                MessageKind::Audio => CSID_AUDIO,
                MessageKind::Metadata => CSID_DATA,
            };
            let sending = framed.send(
                chunk_stream,
                message.kind.type_id(),
                stream_id,
                message.timestamp_ms,
                &message.payload,
            );
            match timeout(remaining.min(limits.write_timeout), sending).await {
                Ok(Ok(())) => {
                    self.shared
                        .sent_bytes
                        .fetch_add(message.payload.len() as u64, Ordering::Relaxed);
                }
                Ok(Err(_)) | Err(_) => {
                    unsent += 1;
                    break;
                }
            }
        }
        unsent += self.shared.queue.stats(Instant::now()).messages;
        self.shared.queue.clear();
        if unsent > 0 {
            self.event(
                "destination_drain_incomplete",
                format!("{unsent} messages were discarded"),
            );
        }
    }

    /// 配信の終了を知らせて閉じる。接続はどのみち捨てるので、失敗しても記録だけ残す。
    async fn goodbye(&self, framed: &mut Framed<Transport>, stream_id: u32) {
        let key = self.key.expose();
        let farewell = async {
            let unpublish = Command::new("FCUnpublish", 6.0, vec![Value::Null, Value::string(key)]);
            framed.send_command(0, &unpublish).await?;
            let delete = Command::new(
                "deleteStream",
                7.0,
                vec![Value::Null, Value::Number(f64::from(stream_id))],
            );
            framed.send_command(0, &delete).await?;
            framed.shutdown().await
        };
        match timeout(GOODBYE_TIMEOUT, farewell).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => self.event("destination_close_incomplete", error.to_string()),
            Err(_) => self.event("destination_close_incomplete", "timed out"),
        }
    }
}

/// 入力が完全に終わるのを待つ。`generation` があれば、それと違う世代になったときも戻る。
pub(crate) async fn wait_over(phase: &mut watch::Receiver<Phase>, generation: Option<u64>) {
    loop {
        match *phase.borrow_and_update() {
            Phase::Idle => return,
            Phase::Active {
                generation: current,
                ..
            } => {
                if generation.is_some_and(|joined| joined != current) {
                    return;
                }
            }
        }
        if phase.changed().await.is_err() {
            return;
        }
    }
}

/// 送るのをやめるよう言われるのを待つ。
async fn wait_disarmed(armed: &mut watch::Receiver<bool>) {
    loop {
        if !*armed.borrow_and_update() {
            return;
        }
        if armed.changed().await.is_err() {
            // 知らせる側がいなくなった。止める合図は別に届くので、ここでは待ち続ける。
            std::future::pending::<()>().await;
        }
    }
}

/// 次の宛先を試し始めるまでの間。
///
/// 名前から宛先が複数出てきたとき（IPv6 と IPv4 など）、先頭が返事をしないまま
/// 持ち時間を使い切ると、つながるはずの宛先を試せない。だから少し待っても決まらなければ、
/// 前のを待ちながら次も試し、先につながったほうを使う（RFC 8305 の考え方の簡略版）。
const NEXT_ADDRESS_DELAY: Duration = Duration::from_millis(250);

/// 宛先を順に試し、最初につながった接続を返す。
async fn connect_tcp(
    addresses: Vec<SocketAddr>,
    deadline: tokio::time::Instant,
) -> Result<TcpStream, Failure> {
    let mut remaining = addresses.into_iter();
    // 捨てられるとき、まだ試している途中のものは取りやめになる。
    let mut attempts = JoinSet::new();
    let mut last_error = None;
    loop {
        if attempts.is_empty() {
            match remaining.next() {
                Some(address) => {
                    attempts.spawn(TcpStream::connect(address));
                }
                None => {
                    let detail = last_error
                        .map(|error: std::io::Error| error.to_string())
                        .unwrap_or_default();
                    return Err(Failure::new(ReasonCode::ConnectFailed, detail));
                }
            }
        }
        tokio::select! {
            Some(joined) = attempts.join_next() => match joined {
                Ok(Ok(stream)) => return Ok(stream),
                Ok(Err(error)) => last_error = Some(error),
                Err(error) => last_error = Some(std::io::Error::other(error)),
            },
            () = tokio::time::sleep(NEXT_ADDRESS_DELAY), if remaining.len() > 0 => {
                if let Some(address) = remaining.next() {
                    attempts.spawn(TcpStream::connect(address));
                }
            }
            () = tokio::time::sleep_until(deadline) => {
                return Err(Failure::new(ReasonCode::ConnectTimeout, "connecting took too long"));
            }
        }
    }
}

/// 名前を引き、つなぎ、rtmps なら暗号の取り決めまで進める。証明書の検証は必ず行う。
pub(crate) async fn open_transport(
    tls: &Arc<rustls::ClientConfig>,
    scheme: Scheme,
    host: &str,
    port: u16,
    deadline: tokio::time::Instant,
) -> Result<Transport, Failure> {
    let timed_out = || Failure::new(ReasonCode::ConnectTimeout, "connecting took too long");

    let addresses = timeout_at(deadline, lookup_host((host, port)))
        .await
        .map_err(|_| timed_out())?
        .map_err(|error| Failure::new(ReasonCode::DnsFailed, error.to_string()))?
        .collect::<Vec<_>>();
    if addresses.is_empty() {
        return Err(Failure::new(
            ReasonCode::DnsFailed,
            "the name has no address",
        ));
    }

    let tcp = connect_tcp(addresses, deadline).await?;
    tcp.set_nodelay(true).map_err(io_failure)?;

    match scheme {
        Scheme::Rtmp => Ok(Transport::Plain(tcp)),
        Scheme::Rtmps => {
            let name = ServerName::try_from(host.to_owned()).map_err(|_| {
                Failure::new(
                    ReasonCode::InvalidConfig,
                    "the host is not a valid server name",
                )
            })?;
            let connector = TlsConnector::from(Arc::clone(tls));
            match timeout_at(deadline, connector.connect(name, tcp)).await {
                Ok(Ok(stream)) => Ok(Transport::Tls(Box::new(stream))),
                Ok(Err(error)) => Err(tls_failure(error)),
                Err(_) => Err(timed_out()),
            }
        }
    }
}

/// 配信先へつなぎ、配信開始まで進める。成功したら、配信先が決めたストリーム番号も返す。
async fn connect(
    ctx: &Ctx,
    config: &DestinationConfig,
    key: &Secret,
) -> Result<(Framed<Transport>, u32), Failure> {
    let limits = &ctx.config.limits;
    let deadline = tokio::time::Instant::now() + limits.connect_timeout;
    let transport = open_transport(
        &ctx.config.tls,
        config.scheme,
        &config.host,
        config.port,
        deadline,
    )
    .await?;

    match timeout(
        limits.connect_timeout,
        negotiate(transport, config, key, limits.max_message_size),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => Err(Failure::new(
            ReasonCode::SetupTimeout,
            "the destination did not finish the RTMP setup in time",
        )),
    }
}

/// `_result` を待つ。断られたら `Err(状態の名前)`。
async fn wait_result(
    framed: &mut Framed<Transport>,
    transaction_id: f64,
    key: &str,
) -> Result<Result<Command, String>, Failure> {
    loop {
        let Some(message) = framed.read_message().await? else {
            return Err(Failure::new(
                ReasonCode::RemoteClosed,
                "the destination closed the connection during setup",
            ));
        };
        framed.ack_if_due().await.map_err(io_failure)?;
        if !matches!(
            message.type_id,
            type_id::COMMAND_AMF0 | type_id::COMMAND_AMF3
        ) {
            continue;
        }
        let command = Command::decode(message.type_id, &message.payload)
            .map_err(|error| Failure::new(ReasonCode::Protocol, error.to_string()))?;
        if command.transaction_id != transaction_id {
            continue;
        }
        match command.name.as_str() {
            "_result" => return Ok(Ok(command)),
            "_error" => {
                return Ok(Err(safe_code(
                    command.status_code().unwrap_or("unknown"),
                    key,
                )));
            }
            _ => {}
        }
    }
}

async fn negotiate(
    mut transport: Transport,
    config: &DestinationConfig,
    key: &Secret,
    max_message_size: u32,
) -> Result<(Framed<Transport>, u32), Failure> {
    let key = key.expose();
    handshake_client(&mut transport).await?;
    let mut framed = Framed::new(
        transport,
        DecoderLimits {
            max_message_size,
            ..DecoderLimits::default()
        },
    );
    framed.set_send_chunk_size(SEND_CHUNK_SIZE).await?;

    let connect = Command::new(
        "connect",
        1.0,
        vec![Value::object([
            ("app", Value::string(&config.app)),
            ("type", Value::string("nonprivate")),
            (
                "flashVer",
                Value::string("FMLE/3.0 (compatible; SplitFeed)"),
            ),
            ("tcUrl", Value::string(&config.tc_url())),
        ])],
    );
    framed.send_command(0, &connect).await.map_err(io_failure)?;
    if let Err(code) = wait_result(&mut framed, 1.0, key).await? {
        return Err(Failure::new(ReasonCode::ConnectRejected, code));
    }

    let stream_name = Value::string(key);
    for (name, transaction_id) in [("releaseStream", 2.0), ("FCPublish", 3.0)] {
        let command = Command::new(name, transaction_id, vec![Value::Null, stream_name.clone()]);
        framed.send_command(0, &command).await.map_err(io_failure)?;
    }
    let create = Command::new("createStream", 4.0, vec![Value::Null]);
    framed.send_command(0, &create).await.map_err(io_failure)?;
    let stream_id = match wait_result(&mut framed, 4.0, key).await? {
        Ok(reply) => reply
            .args
            .iter()
            .find_map(Value::as_f64)
            .filter(|id| (0.0..=f64::from(u32::MAX)).contains(id))
            .map(|id| id as u32)
            .ok_or_else(|| {
                Failure::new(ReasonCode::Protocol, "createStream returned no stream id")
            })?,
        Err(code) => return Err(Failure::new(ReasonCode::ConnectRejected, code)),
    };

    let publish = Command::new(
        "publish",
        5.0,
        vec![Value::Null, stream_name, Value::string("live")],
    );
    framed
        .send_command(stream_id, &publish)
        .await
        .map_err(io_failure)?;

    // 配信開始の知らせ（onStatus）を待つ。
    loop {
        let Some(message) = framed.read_message().await? else {
            return Err(Failure::new(
                ReasonCode::RemoteClosed,
                "the destination closed the connection after publish",
            ));
        };
        framed.ack_if_due().await.map_err(io_failure)?;
        if !matches!(
            message.type_id,
            type_id::COMMAND_AMF0 | type_id::COMMAND_AMF3
        ) {
            continue;
        }
        let command = Command::decode(message.type_id, &message.payload)
            .map_err(|error| Failure::new(ReasonCode::Protocol, error.to_string()))?;
        let code = command.status_code().unwrap_or_default();
        match command.name.as_str() {
            "onStatus" if code == "NetStream.Publish.Start" => return Ok((framed, stream_id)),
            "onStatus" if command.status_level() == Some("error") => {
                return Err(Failure::new(ReasonCode::AuthRejected, safe_code(code, key)));
            }
            "_error" if command.transaction_id == 5.0 => {
                return Err(Failure::new(ReasonCode::AuthRejected, safe_code(code, key)));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_strings_are_cleaned_and_never_echo_the_key() {
        assert_eq!(
            safe_code("NetStream.Publish.BadName", "secretkey"),
            "NetStream.Publish.BadName"
        );
        assert_eq!(safe_code("bad key: secretkey!", "secretkey"), "[redacted]");
        assert_eq!(safe_code("a b\nc<script>", ""), "abcscript");
        assert_eq!(safe_code(&"x".repeat(500), "k").len(), 80);
    }

    #[test]
    fn failure_classes() {
        for code in [
            ReasonCode::AuthRejected,
            ReasonCode::ConnectRejected,
            ReasonCode::TlsCertificateInvalid,
            ReasonCode::InvalidConfig,
        ] {
            assert!(Failure::new(code, "").needs_attention());
        }
        for code in [
            ReasonCode::DnsFailed,
            ReasonCode::ConnectFailed,
            ReasonCode::ConnectTimeout,
            ReasonCode::WriteTimeout,
            ReasonCode::RemoteClosed,
            ReasonCode::QueueAgeExceeded,
        ] {
            assert!(!Failure::new(code, "").needs_attention());
        }
        assert!(ReasonCode::QueueBytesExceeded.is_overload());
        assert!(!ReasonCode::RemoteClosed.is_overload());
    }

    /// 誰も待っていないポート番号を1つ得る。
    fn closed_port() -> SocketAddr {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    }

    #[tokio::test]
    async fn a_dead_first_address_does_not_block_the_next_one() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let good = listener.local_addr().unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let stream = connect_tcp(vec![closed_port(), good], deadline)
            .await
            .unwrap();
        assert_eq!(stream.peer_addr().unwrap(), good);
    }

    #[tokio::test]
    async fn all_addresses_refused_is_reported_as_connect_failed() {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let failure = connect_tcp(vec![closed_port(), closed_port()], deadline)
            .await
            .unwrap_err();
        assert_eq!(failure.code, ReasonCode::ConnectFailed);
    }
}
