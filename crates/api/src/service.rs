//! 画面からの操作を、設定の保存と心臓部への命令に直す。
//!
//! 順番は必ず「保存してから、心臓部へ知らせる」。保存できなかった変更は心臓部に伝えない。
//! キーは受け取って保存するだけで、読み戻して返すことはない（入力キーを作り直したときの1回を除く）。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use splitfeed_config::model::{DestinationEntry, MAX_SETS};
use splitfeed_config::secrets::{self, SecretStore};
use splitfeed_config::server_url::{self, ServerUrl};
use splitfeed_config::{
    ConfigFile, CredentialMode, SecretError, SetEntry, SetError, StartMode, Store, StoreError,
};
use splitfeed_core::events::Event;
use splitfeed_core::{
    Command, CommandError, DestinationConfig, DestinationStart, InputConfig, InputId, Relay,
    RelayConfig, Secret, Snapshot, StartPolicy,
};
use splitfeed_observe::ProcessUsage;
use splitfeed_observe::alerts::{Alerter, Shape};
use splitfeed_observe::report::{ReportStore, Tracker};
use thiserror::Error;
use time::OffsetDateTime;
use tokio::sync::watch;

use crate::canary::{self, PcCheck};
use crate::checks::{self, InputCheck};
use crate::extras::{Notifier, SessionView};

/// ストリームキーの長さの上限。
const MAX_KEY_LEN: usize = 512;
/// Livecanary の結果を読み直す間隔。
const PC_CHECK_INTERVAL: Duration = Duration::from_secs(5);

/// 起動のときに画面へ知らせること。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Notice {
    /// 設定が壊れていたので、バックアップから戻した。
    RecoveredFromBackup,
    /// このOSではキーを保存できない。アプリを閉じると消える。
    SecretsNotPersistent,
    /// このPCから信頼できる認証局を1つも読めなかった。rtmps:// の配信先にはつながらない。
    NoTrustedRoots,
    /// 記録ファイルを用意できなかった。中継は動くが、記録は残らない。
    LogUnavailable,
}

#[derive(Debug, Error)]
pub enum BootError {
    #[error(transparent)]
    Store(#[from] StoreError),
    #[error(transparent)]
    Secrets(#[from] SecretError),
    #[error(transparent)]
    Config(#[from] splitfeed_core::ConfigError),
}

/// 起動に要るもの一式。
pub struct Boot {
    pub config: ConfigFile,
    pub relay_config: RelayConfig,
    /// キーがそろっている配信先。
    pub destinations: Vec<DestinationConfig>,
    /// キーが保存されていない配信先の ID。
    pub keyless: Vec<String>,
    pub notices: Vec<Notice>,
}

/// 設定とキーを読み、心臓部を起動できる形にする。初回は初期値の設定と入力キーを作って保存する。
pub fn boot(
    store: &Store,
    secrets: &dyn SecretStore,
    tls: Arc<rustls::ClientConfig>,
) -> Result<Boot, BootError> {
    let mut notices = Vec::new();
    let config = match store.load()? {
        Some(loaded) => {
            if loaded.recovered_from_backup {
                notices.push(Notice::RecoveredFromBackup);
            }
            loaded.config
        }
        None => {
            let config = ConfigFile::default();
            store.save(&config)?;
            config
        }
    };
    if !secrets.persistent() {
        notices.push(Notice::SecretsNotPersistent);
    }

    let mut inputs = Vec::new();
    for id in InputId::ALL {
        let name = secrets::input_key_name(id);
        let key = match secrets.get(&name)? {
            Some(key) if !key.is_empty() => key,
            _ => {
                let key = secrets::generate_key();
                secrets.set(&name, &key)?;
                key
            }
        };
        inputs.push(InputConfig { id, key });
    }

    let mut destinations = Vec::new();
    let mut keyless = Vec::new();
    for entry in &config.destinations {
        if entry.credential == CredentialMode::EachTime {
            // キーは保存していない。配信を始めるときに入れてもらう。
            destinations.push(to_core(&config, entry, Secret::new("")));
            continue;
        }
        match secrets.get(&secrets::destination_key_name(&entry.id))? {
            Some(key) if !key.is_empty() => destinations.push(to_core(&config, entry, key)),
            _ => keyless.push(entry.id.clone()),
        }
    }

    let relay_config = RelayConfig {
        ingest_addr: config.ingest.addr,
        app_name: config.ingest.app_name.clone(),
        inputs,
        limits: config.limits.to_limits(),
        tls,
        disk: Arc::new(splitfeed_observe::SystemDisk),
    };
    relay_config.validate()?;
    Ok(Boot {
        config,
        relay_config,
        destinations,
        keyless,
        notices,
    })
}

/// 入力が始まったら、すぐ送る配信先かどうか。
/// 「自動で開始」で、使う配信セットに入っているものだけがそう。ほかは開始を命じられるまで待つ。
fn start_policy(config: &ConfigFile, id: &str) -> StartPolicy {
    if config.start_mode == StartMode::Auto && config.in_active_set(id) {
        StartPolicy::WithInput
    } else {
        StartPolicy::OnCommand
    }
}

fn to_core(config: &ConfigFile, entry: &DestinationEntry, key: Secret) -> DestinationConfig {
    DestinationConfig {
        start: start_policy(config, &entry.id),
        key_per_session: entry.credential == CredentialMode::EachTime,
        id: entry.id.clone(),
        name: entry.name.clone(),
        enabled: entry.enabled,
        input: entry.input,
        scheme: entry.scheme,
        host: entry.host.clone(),
        port: entry.port,
        app: entry.app.clone(),
        stream_key: key,
    }
}

/// 画面へ返すエラー。`code` は画面が文に直す名前。秘密の値は入れない。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("{code}")]
pub struct ApiError {
    pub kind: ErrorKind,
    pub code: &'static str,
    /// どの入力欄の問題か。
    pub field: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// 入力がおかしい。
    Invalid,
    NotFound,
    /// 上限に達している、いま受け付けられない。
    Conflict,
    /// 保存できなかった、心臓部が止まっている。
    Internal,
}

impl ApiError {
    pub(crate) fn invalid(field: &'static str, code: &'static str) -> Self {
        Self {
            kind: ErrorKind::Invalid,
            code,
            field: Some(field),
        }
    }

    pub(crate) fn plain(kind: ErrorKind, code: &'static str) -> Self {
        Self {
            kind,
            code,
            field: None,
        }
    }
}

impl From<CommandError> for ApiError {
    fn from(error: CommandError) -> Self {
        match error {
            CommandError::Busy => ApiError::plain(ErrorKind::Conflict, "relay_busy"),
            CommandError::Closed => ApiError::plain(ErrorKind::Internal, "relay_closed"),
            CommandError::Invalid(_) => ApiError::plain(ErrorKind::Invalid, "invalid_destination"),
        }
    }
}

/// 画面から受け取る配信先の内容。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DestinationInput {
    pub name: String,
    pub enabled: bool,
    pub input: InputId,
    /// `rtmp://` か `rtmps://` で始まる接続先。キーは含めない。
    pub url: String,
    /// 空なら、保存済みのキーをそのまま使う（新しく作るときは必須）。
    /// キーの扱いが「配信のたびに入れる」のときは、空でなければならない。
    #[serde(default)]
    pub stream_key: String,
    #[serde(default)]
    pub credential: CredentialMode,
    /// ひな形の名前。
    #[serde(default)]
    pub service: Option<String>,
}

/// 画面から受け取る配信セットの内容。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetInput {
    pub name: String,
    pub destinations: Vec<String>,
}

/// 画面から受け取る、その配信先だけを始める合図。
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartInput {
    /// 配信のたびに変わるキー。保存も記録もしない。
    #[serde(default)]
    pub stream_key: String,
}

/// 画面から受け取る設定。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsInput {
    pub start_mode: StartMode,
}

/// 画面へ返す配信先の内容。キーは入らない。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DestinationInfo {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub input: InputId,
    pub url: String,
    /// キーが保存されているか。「配信のたびに入れる」配信先では、いつも `false`。
    pub has_key: bool,
    pub credential: CredentialMode,
    pub service: Option<String>,
    /// 接続先が、このPCや家の中のネットワークを指している。
    pub local_address: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct IngestInfo {
    /// OBS の「サーバー」欄に入れる文字列。
    pub server_url: String,
    pub inputs: Vec<InputId>,
}

/// 作り直した入力キー。この返事で1回だけ見せる。
#[derive(Serialize)]
pub struct NewInputKey {
    pub input: InputId,
    pub key: String,
}

/// 1秒ごとに画面へ流すもの。
#[derive(Debug, Clone, Serialize)]
pub struct StateView {
    #[serde(flatten)]
    pub snapshot: Arc<Snapshot>,
    /// キーが保存されていないので、心臓部に渡していない配信先。
    pub keyless: Vec<Keyless>,
    /// 配信先の並び順（設定に足した順）。画面はこの順に並べる。
    pub order: Vec<String>,
    pub pc_check: PcCheck,
    pub notices: Vec<Notice>,
    pub broadcast: BroadcastView,
    /// 配信前チェック。届いている入力のぶんだけ。
    pub checks: Vec<InputCheck>,
    /// いまの配信と、録画に付けた印。
    pub session: SessionView,
}

/// 配信の始め方と、配信セット。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BroadcastView {
    pub start_mode: StartMode,
    pub active_set: Option<String>,
    pub sets: Vec<SetEntry>,
    pub destinations: Vec<Plan>,
}

/// 配信先1件の、設定から決まること。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Plan {
    pub id: String,
    /// 「配信を開始」で送り始める対象か（有効で、使う配信セットに入っている）。
    pub target: bool,
    pub credential: CredentialMode,
    pub service: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Keyless {
    pub id: String,
    pub name: String,
    pub input: InputId,
}

#[derive(Serialize)]
pub struct Diagnostics {
    pub app_version: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub secrets_persistent: bool,
    /// このプロセスのメモリと CPU の使用量。まだ測っていない、または測れないOSでは `null`。
    pub process: Option<ProcessUsage>,
    pub events: Vec<Event>,
}

/// 診断ファイルの中身。キー・合い鍵・一回限りのコードは入らない。
#[derive(Serialize)]
pub struct DiagnosticsExport {
    pub exported_at_unix_ms: u64,
    #[serde(flatten)]
    pub diagnostics: Diagnostics,
    /// 設定ファイルと同じ内容（キーは設定ファイルに入っていない）。
    pub config: ConfigFile,
    pub state: Snapshot,
    pub pc_check: PcCheck,
}

pub struct Service {
    pub(crate) relay: Arc<Relay>,
    pub(crate) store: Store,
    secrets: Box<dyn SecretStore>,
    pub(crate) config: Mutex<ConfigFile>,
    /// キーが保存されていない配信先の ID。
    keyless: Mutex<Vec<String>>,
    notices: Vec<Notice>,
    pc_check: watch::Sender<PcCheck>,
    canary_path: Option<PathBuf>,
    process: watch::Receiver<Option<ProcessUsage>>,
    pub(crate) around: Around,
    /// 配信を見張って、レポートを作るもの。
    pub(crate) tracker: Mutex<Tracker>,
    pub(crate) alerter: Mutex<Alerter>,
    pub(crate) reports: ReportStore,
    /// 常駐アイコンの形。
    pub(crate) shape: watch::Sender<Shape>,
    /// 最後に回線を確かめた時刻。
    pub(crate) last_line_check: Mutex<Option<std::time::Instant>>,
    /// この起動のあいだに、最後に保存したレポートの名前。
    pub(crate) last_report: Mutex<Option<String>>,
}

/// 窓口が外から受け取るもの（このPCの様子と、本体が用意する道具）。
pub struct Around {
    /// rtmps:// の配信先の下見に使う設定。証明書の検証は必ず行う。
    pub tls: Arc<rustls::ClientConfig>,
    /// レポートを置くフォルダ。
    pub reports_dir: PathBuf,
    /// 録画の置き場所を決めていないときに使うフォルダ。
    pub default_recording_dir: PathBuf,
    /// このPCの時刻と世界標準時の差。録画のファイル名に使う。
    pub utc_offset: time::UtcOffset,
    /// PC の通知を出す道具。出せない環境では無い。
    pub notifier: Option<Arc<dyn Notifier>>,
    /// フォルダを開く道具。開けない環境では無い。
    pub opener: Option<Arc<dyn crate::extras::FolderOpener>>,
}

/// 起動のときに読んだもののうち、窓口が引き継ぐ分（[`Boot`] から作る）。
pub struct Loaded {
    pub config: ConfigFile,
    /// キーが保存されていない配信先の ID。
    pub keyless: Vec<String>,
    pub notices: Vec<Notice>,
}

impl Service {
    pub fn new(
        relay: Arc<Relay>,
        store: Store,
        secrets: Box<dyn SecretStore>,
        loaded: Loaded,
        canary_path: Option<PathBuf>,
        process: watch::Receiver<Option<ProcessUsage>>,
        around: Around,
    ) -> Self {
        let Loaded {
            config,
            keyless,
            notices,
        } = loaded;
        let (pc_check, _) = watch::channel(PcCheck::Absent);
        Self {
            relay,
            store,
            secrets,
            config: Mutex::new(config),
            keyless: Mutex::new(keyless),
            notices,
            pc_check,
            canary_path,
            process,
            tracker: Mutex::new(Tracker::default()),
            alerter: Mutex::new(Alerter::default()),
            reports: ReportStore::new(around.reports_dir.clone()),
            shape: watch::Sender::new(Shape::Normal),
            last_line_check: Mutex::new(None),
            last_report: Mutex::new(None),
            around,
        }
    }

    pub(crate) fn config(&self) -> std::sync::MutexGuard<'_, ConfigFile> {
        self.config.lock().expect("config lock")
    }

    /// Livecanary の結果を読み直し続ける。止める合図が来るまで戻らない。
    pub async fn watch_pc_check(self: Arc<Self>, cancel: tokio_util::sync::CancellationToken) {
        let Some(path) = self.canary_path.clone() else {
            return;
        };
        let mut ticker = tokio::time::interval(PC_CHECK_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = cancel.cancelled() => return,
                _ = ticker.tick() => {}
            }
            let path = path.clone();
            // ファイルを読むので、ほかの仕事を待たせない場所で行う。
            let result =
                tokio::task::spawn_blocking(move || canary::read(&path, OffsetDateTime::now_utc()))
                    .await;
            // 読む処理が落ちたら「分からない」にする。「問題なし」のまま残さない。
            let check = result.unwrap_or(PcCheck::Unknown {
                why: canary::Why::Unreadable,
            });
            self.pc_check.send_if_modified(|current| {
                let changed = *current != check;
                *current = check;
                changed
            });
        }
    }

    fn keyless(&self) -> Vec<Keyless> {
        let ids = self.keyless.lock().expect("keyless lock").clone();
        self.config()
            .destinations
            .iter()
            .filter(|entry| ids.contains(&entry.id))
            .map(|entry| Keyless {
                id: entry.id.clone(),
                name: entry.name.clone(),
                input: entry.input,
            })
            .collect()
    }

    fn forget_keyless(&self, id: &str) {
        self.keyless
            .lock()
            .expect("keyless lock")
            .retain(|other| other != id);
    }

    fn view(&self, snapshot: Arc<Snapshot>) -> StateView {
        let keyless = self.keyless();
        let config = self.config();
        StateView {
            keyless,
            order: config
                .destinations
                .iter()
                .map(|entry| entry.id.clone())
                .collect(),
            broadcast: BroadcastView {
                start_mode: config.start_mode,
                active_set: config.active_set.clone(),
                sets: config.sets.clone(),
                destinations: config
                    .destinations
                    .iter()
                    .map(|entry| Plan {
                        id: entry.id.clone(),
                        target: entry.enabled && config.in_active_set(&entry.id),
                        credential: entry.credential,
                        service: entry.service.clone(),
                    })
                    .collect(),
            },
            checks: checks::evaluate(&config, &snapshot.inputs),
            session: self.session(&snapshot),
            snapshot,
            pc_check: self.pc_check.borrow().clone(),
            notices: self.notices.clone(),
        }
    }

    /// いまの状態。
    pub fn state(&self) -> StateView {
        self.view(Arc::new(self.relay.snapshot_now()))
    }

    /// 1秒ごとに更新される状態の受け口。
    pub fn snapshots(&self) -> watch::Receiver<Arc<Snapshot>> {
        self.relay.snapshot()
    }

    /// 1秒ごとの写しを、画面へ流す形にする。
    pub fn view_of(&self, snapshot: Arc<Snapshot>) -> StateView {
        self.view(snapshot)
    }

    /// いまの上限。画面が残り時間や件数を文にするのに使う。
    pub fn limits(&self) -> splitfeed_core::Limits {
        self.config().limits.to_limits()
    }

    pub fn secrets_persistent(&self) -> bool {
        self.secrets.persistent()
    }

    pub fn start_relay(&self) -> Result<(), ApiError> {
        Ok(self.relay.send(Command::StartRelay)?)
    }

    pub fn stop_relay(&self) -> Result<(), ApiError> {
        Ok(self.relay.send(Command::StopRelay)?)
    }

    pub fn ingest(&self) -> IngestInfo {
        let config = self.config();
        IngestInfo {
            server_url: format!("rtmp://{}/{}", config.ingest.addr, config.ingest.app_name),
            inputs: InputId::ALL.to_vec(),
        }
    }

    /// 入力キーを作り直す。いま送っている入力は切れない。
    pub fn regenerate_input_key(&self, input: InputId) -> Result<NewInputKey, ApiError> {
        // 設定の変更と順番が入れ違わないよう、同じ鍵をかけて行う。
        let _guard = self.config();
        let key = secrets::generate_key();
        self.secrets
            .set(&secrets::input_key_name(input), &key)
            .map_err(|_| ApiError::plain(ErrorKind::Internal, "secret_store_failed"))?;
        self.relay.send(Command::SetInputKey {
            input,
            key: key.clone(),
        })?;
        Ok(NewInputKey {
            input,
            key: key.expose().to_owned(),
        })
    }

    fn info(&self, entry: &DestinationEntry) -> DestinationInfo {
        let url = ServerUrl {
            scheme: entry.scheme,
            host: entry.host.clone(),
            port: entry.port,
            app: entry.app.clone(),
        };
        // 置き場を読めないときは「ない」と出す。画面はキーの入れ直しを求める。
        let has_key = entry.credential == CredentialMode::Saved
            && matches!(
                self.secrets.get(&secrets::destination_key_name(&entry.id)),
                Ok(Some(key)) if !key.is_empty()
            );
        DestinationInfo {
            id: entry.id.clone(),
            name: entry.name.clone(),
            enabled: entry.enabled,
            input: entry.input,
            local_address: url.is_local_address(),
            url: url.display(),
            has_key,
            credential: entry.credential,
            service: entry.service.clone(),
        }
    }

    pub fn destinations(&self) -> Vec<DestinationInfo> {
        let entries = self.config().destinations.clone();
        entries.iter().map(|entry| self.info(entry)).collect()
    }

    fn entry_from(id: String, input: &DestinationInput) -> Result<DestinationEntry, ApiError> {
        let url = server_url::parse(&input.url)
            .map_err(|error| ApiError::invalid("url", error.code()))?;
        let entry = DestinationEntry {
            id,
            name: input.name.trim().to_owned(),
            enabled: input.enabled,
            input: input.input,
            scheme: url.scheme,
            host: url.host,
            port: url.port,
            app: url.app,
            credential: input.credential,
            service: input.service.clone(),
        };
        entry.validate().map_err(|reason| {
            if reason.contains("name") {
                ApiError::invalid("name", "name_invalid")
            } else if reason.contains("service") {
                ApiError::invalid("service", "service_unknown")
            } else {
                ApiError::invalid("url", "url_malformed")
            }
        })?;
        Ok(entry)
    }

    fn check_key(key: &str) -> Result<(), ApiError> {
        if key.len() > MAX_KEY_LEN || key.chars().any(char::is_control) || key.trim() != key {
            return Err(ApiError::invalid("stream_key", "key_invalid"));
        }
        Ok(())
    }

    pub(crate) fn save(&self, config: &ConfigFile) -> Result<(), ApiError> {
        self.store
            .save(config)
            .map_err(|_| ApiError::plain(ErrorKind::Internal, "save_failed"))
    }

    fn secret_failed(_: SecretError) -> ApiError {
        ApiError::plain(ErrorKind::Internal, "secret_store_failed")
    }

    pub fn create_destination(
        &self,
        input: &DestinationInput,
    ) -> Result<DestinationInfo, ApiError> {
        Self::check_key(&input.stream_key)?;
        let each_time = input.credential == CredentialMode::EachTime;
        if each_time && !input.stream_key.is_empty() {
            // 保存しない決まりのキーを、黙って捨てたり保存したりしない。
            return Err(ApiError::invalid("stream_key", "key_not_saved"));
        }
        if !each_time && input.stream_key.is_empty() {
            return Err(ApiError::invalid("stream_key", "key_required"));
        }
        let mut config = self.config();
        if config.destinations.len() >= config.limits.max_destinations {
            return Err(ApiError::plain(
                ErrorKind::Conflict,
                "too_many_destinations",
            ));
        }
        let id = loop {
            let id = new_id("d-");
            if !config.destinations.iter().any(|entry| entry.id == id) {
                break id;
            }
        };
        let entry = Self::entry_from(id, input)?;
        let key = Secret::new(input.stream_key.clone());
        let key_name = secrets::destination_key_name(&entry.id);

        if !each_time {
            self.secrets
                .set(&key_name, &key)
                .map_err(Self::secret_failed)?;
        }
        let mut next = config.clone();
        next.destinations.push(entry.clone());
        if let Err(error) = self.save(&next) {
            // 保存できなかったので、置いたキーを片づける。片づけに失敗しても、
            // どの設定からも指されないキーが残るだけで、使われることはない。
            let _ = self.secrets.delete(&key_name);
            return Err(error);
        }
        if let Err(error) = self
            .relay
            .send(Command::UpsertDestination(to_core(&next, &entry, key)))
        {
            // 心臓部に伝えられなかった。保存した内容を元に戻して、画面に失敗を返す。
            let restored = self.save(&config);
            let _ = self.secrets.delete(&key_name);
            restored?;
            return Err(error.into());
        }
        *config = next;
        drop(config);
        Ok(self.info(&entry))
    }

    pub fn update_destination(
        &self,
        id: &str,
        input: &DestinationInput,
    ) -> Result<DestinationInfo, ApiError> {
        Self::check_key(&input.stream_key)?;
        let mut config = self.config();
        let Some(index) = config.destinations.iter().position(|entry| entry.id == id) else {
            return Err(ApiError::plain(
                ErrorKind::NotFound,
                "destination_not_found",
            ));
        };
        let entry = Self::entry_from(id.to_owned(), input)?;
        let key_name = secrets::destination_key_name(id);
        let previous_key = self.secrets.get(&key_name).map_err(Self::secret_failed)?;
        let each_time = input.credential == CredentialMode::EachTime;
        if each_time && !input.stream_key.is_empty() {
            return Err(ApiError::invalid("stream_key", "key_not_saved"));
        }
        // 保存しておくキー。「配信のたびに入れる」なら、保存しない（あったものは消す）。
        let stored = if each_time {
            None
        } else if input.stream_key.is_empty() {
            match &previous_key {
                Some(key) if !key.is_empty() => Some(key.clone()),
                _ => return Err(ApiError::invalid("stream_key", "key_required")),
            }
        } else {
            Some(Secret::new(input.stream_key.clone()))
        };
        let key_changed = previous_key != stored;
        let key = stored.clone().unwrap_or_else(|| Secret::new(""));

        if key_changed {
            match &stored {
                Some(new) => self.secrets.set(&key_name, new),
                None => self.secrets.delete(&key_name),
            }
            .map_err(Self::secret_failed)?;
        }
        // 元に戻すとき用。
        let undo_key = |service: &Self| {
            if key_changed {
                // 戻せなかった場合、次に保存されるまで新しいキーが残る。設定とは食い違わない
                // （設定にキーは入っていない）ので、失敗はそのまま画面へ返す元のエラーに任せる。
                let _ = match &previous_key {
                    Some(old) => service.secrets.set(&key_name, old),
                    None => service.secrets.delete(&key_name),
                };
            }
        };
        let mut next = config.clone();
        next.destinations[index] = entry.clone();
        if let Err(error) = self.save(&next) {
            undo_key(self);
            return Err(error);
        }
        if let Err(error) = self
            .relay
            .send(Command::UpsertDestination(to_core(&next, &entry, key)))
        {
            let restored = self.save(&config);
            undo_key(self);
            restored?;
            return Err(error.into());
        }
        *config = next;
        drop(config);
        self.forget_keyless(id);
        Ok(self.info(&entry))
    }

    pub fn delete_destination(&self, id: &str) -> Result<(), ApiError> {
        let mut config = self.config();
        let Some(index) = config.destinations.iter().position(|entry| entry.id == id) else {
            return Err(ApiError::plain(
                ErrorKind::NotFound,
                "destination_not_found",
            ));
        };
        if config
            .sets
            .iter()
            .any(|set| set.destinations.len() == 1 && set.destinations[0] == id)
        {
            // 空の配信セットは作らない。どうするかは人が決める。
            return Err(ApiError::plain(ErrorKind::Conflict, "last_in_set"));
        }
        let mut next = config.clone();
        next.destinations.remove(index);
        for set in &mut next.sets {
            set.destinations.retain(|member| member != id);
        }
        self.save(&next)?;
        if let Err(error) = self.relay.send(Command::RemoveDestination(id.to_owned())) {
            self.save(&config)?;
            return Err(error.into());
        }
        *config = next;
        drop(config);
        self.forget_keyless(id);
        // 設定から消えたあとでキーを消す。ここで失敗しても、指す設定のないキーが残るだけ。
        // ただし残したくないものなので、失敗は画面へ返す。
        self.secrets
            .delete(&secrets::destination_key_name(id))
            .map_err(Self::secret_failed)
    }

    /// 要確認になった配信先を、もう一度つなぎに行かせる。
    pub fn retry_destination(&self, id: &str) -> Result<(), ApiError> {
        if !self
            .config()
            .destinations
            .iter()
            .any(|entry| entry.id == id)
        {
            return Err(ApiError::plain(
                ErrorKind::NotFound,
                "destination_not_found",
            ));
        }
        Ok(self.relay.send(Command::RetryDestination(id.to_owned()))?)
    }

    fn not_found(code: &'static str) -> ApiError {
        ApiError::plain(ErrorKind::NotFound, code)
    }

    /// 「配信を開始」。有効で、使う配信セットに入っている配信先へ送り始める。
    /// 入力が来ていない配信先と、キー待ちの配信先は、そのまま待つ。
    pub fn start_broadcast(&self) -> Result<(), ApiError> {
        let starts: Vec<DestinationStart> = {
            let config = self.config();
            config
                .destinations
                .iter()
                .filter(|entry| entry.enabled && config.in_active_set(&entry.id))
                .map(|entry| DestinationStart {
                    id: entry.id.clone(),
                    key: None,
                })
                .collect()
        };
        if starts.is_empty() {
            return Err(ApiError::plain(ErrorKind::Conflict, "nothing_to_start"));
        }
        Ok(self.relay.send(Command::StartDestinations(starts))?)
    }

    /// 「配信を終了」。すべての配信先への送りを止めて、開始待ちに戻す。OBS からの入力は切らない。
    pub fn stop_broadcast(&self) -> Result<(), ApiError> {
        let ids = self
            .config()
            .destinations
            .iter()
            .map(|entry| entry.id.clone())
            .collect();
        Ok(self.relay.send(Command::StopDestinations(ids))?)
    }

    /// その配信先だけ始める。「配信のたびに入れる」配信先は、ここでキーを受け取る。
    /// キーは保存せず、心臓部がメモリの中にだけ持つ。
    pub fn start_destination(&self, id: &str, input: StartInput) -> Result<(), ApiError> {
        Self::check_key(&input.stream_key)?;
        let credential = self
            .config()
            .destinations
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.credential)
            .ok_or_else(|| Self::not_found("destination_not_found"))?;
        let key = match credential {
            CredentialMode::EachTime if input.stream_key.is_empty() => {
                return Err(ApiError::invalid("stream_key", "key_required"));
            }
            CredentialMode::EachTime => Some(Secret::new(input.stream_key)),
            CredentialMode::Saved if !input.stream_key.is_empty() => {
                return Err(ApiError::invalid("stream_key", "key_not_saved"));
            }
            CredentialMode::Saved => None,
        };
        Ok(self
            .relay
            .send(Command::StartDestinations(vec![DestinationStart {
                id: id.to_owned(),
                key,
            }]))?)
    }

    /// いま、どこかの配信先へ送っているか（つなぎに行っている途中も含む）。
    pub(crate) fn broadcasting(&self) -> bool {
        self.relay
            .snapshot_now()
            .destinations
            .iter()
            .any(|view| !matches!(view.state, "disabled" | "idle" | "held" | "needs_key"))
    }

    /// 配信の始め方に関わる設定（始め方、使う配信セット、セットの中身）を取り替える。
    ///
    /// 送っている最中は断る。取り替えると、始め方の変わる配信先をつなぎ直すことになり、
    /// 押し間違いで配信が切れるため。
    fn replace_plan(&self, config: &mut ConfigFile, next: ConfigFile) -> Result<(), ApiError> {
        next.validate()
            .map_err(|_| ApiError::invalid("set", "set_invalid"))?;
        let changed: Vec<&DestinationEntry> = next
            .destinations
            .iter()
            .filter(|entry| start_policy(config, &entry.id) != start_policy(&next, &entry.id))
            .collect();
        let mut upserts = Vec::with_capacity(changed.len());
        if !changed.is_empty() {
            if self.broadcasting() {
                return Err(ApiError::plain(ErrorKind::Conflict, "broadcast_active"));
            }
            for entry in changed {
                let key = match entry.credential {
                    CredentialMode::EachTime => Secret::new(""),
                    CredentialMode::Saved => {
                        match self
                            .secrets
                            .get(&secrets::destination_key_name(&entry.id))
                            .map_err(Self::secret_failed)?
                        {
                            Some(key) if !key.is_empty() => key,
                            // キーが無い配信先は、心臓部に渡していない。入れ直したときに今の決まりで渡る。
                            _ => continue,
                        }
                    }
                };
                upserts.push(to_core(&next, entry, key));
            }
        }
        self.save(&next)?;
        if !upserts.is_empty()
            && let Err(error) = self.relay.send(Command::UpsertDestinations(upserts))
        {
            self.save(config)?;
            return Err(error.into());
        }
        *config = next;
        Ok(())
    }

    pub fn update_settings(&self, input: &SettingsInput) -> Result<(), ApiError> {
        let mut config = self.config();
        let mut next = config.clone();
        next.start_mode = input.start_mode;
        self.replace_plan(&mut config, next)
    }

    fn set_from(id: String, input: &SetInput) -> SetEntry {
        SetEntry {
            id,
            name: input.name.trim().to_owned(),
            destinations: input.destinations.clone(),
        }
    }

    fn check_set(config: &ConfigFile, set: &SetEntry) -> Result<(), ApiError> {
        let known: Vec<&str> = config
            .destinations
            .iter()
            .map(|entry| entry.id.as_str())
            .collect();
        set.validate(&known).map_err(|reason| match reason {
            SetError::Name => ApiError::invalid("name", "name_invalid"),
            SetError::Empty => ApiError::invalid("destinations", "set_empty"),
            SetError::Id
            | SetError::UnknownDestination
            | SetError::DuplicateDestination
            | SetError::DuplicateId => ApiError::invalid("destinations", "set_invalid"),
        })
    }

    pub fn create_set(&self, input: &SetInput) -> Result<SetEntry, ApiError> {
        let mut config = self.config();
        if config.sets.len() >= MAX_SETS {
            return Err(ApiError::plain(ErrorKind::Conflict, "too_many_sets"));
        }
        let id = loop {
            let id = new_id("s-");
            if !config.sets.iter().any(|set| set.id == id) {
                break id;
            }
        };
        let set = Self::set_from(id, input);
        Self::check_set(&config, &set)?;
        let mut next = config.clone();
        next.sets.push(set.clone());
        self.replace_plan(&mut config, next)?;
        Ok(set)
    }

    pub fn update_set(&self, id: &str, input: &SetInput) -> Result<SetEntry, ApiError> {
        let mut config = self.config();
        let index = config
            .sets
            .iter()
            .position(|set| set.id == id)
            .ok_or_else(|| Self::not_found("set_not_found"))?;
        let set = Self::set_from(id.to_owned(), input);
        Self::check_set(&config, &set)?;
        let mut next = config.clone();
        next.sets[index] = set.clone();
        self.replace_plan(&mut config, next)?;
        Ok(set)
    }

    pub fn delete_set(&self, id: &str) -> Result<(), ApiError> {
        let mut config = self.config();
        let index = config
            .sets
            .iter()
            .position(|set| set.id == id)
            .ok_or_else(|| Self::not_found("set_not_found"))?;
        let mut next = config.clone();
        next.sets.remove(index);
        if next.active_set.as_deref() == Some(id) {
            // 使っていたセットを消したら、「有効な配信先すべて」に戻る。
            next.active_set = None;
        }
        self.replace_plan(&mut config, next)
    }

    /// 使う配信セットを選ぶ。`None` は「有効な配信先すべて」。
    pub fn activate_set(&self, id: Option<String>) -> Result<(), ApiError> {
        let mut config = self.config();
        if let Some(id) = &id
            && !config.sets.iter().any(|set| &set.id == id)
        {
            return Err(Self::not_found("set_not_found"));
        }
        let mut next = config.clone();
        next.active_set = id;
        self.replace_plan(&mut config, next)
    }

    pub fn services(&self) -> &'static [splitfeed_config::Service] {
        splitfeed_config::services::SERVICES
    }

    pub fn diagnostics(&self) -> Diagnostics {
        Diagnostics {
            app_version: env!("CARGO_PKG_VERSION"),
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
            secrets_persistent: self.secrets.persistent(),
            process: *self.process.borrow(),
            events: self.relay.events(),
        }
    }

    pub fn export_diagnostics(&self) -> DiagnosticsExport {
        let state = self.relay.snapshot_now();
        DiagnosticsExport {
            exported_at_unix_ms: state.at_unix_ms,
            diagnostics: self.diagnostics(),
            config: self.config().clone(),
            pc_check: self.pc_check.borrow().clone(),
            state,
        }
    }
}

/// 配信先や配信セットの ID を作る。頭の文字と、英小文字と数字8文字。
fn new_id(prefix: &str) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut raw = [0u8; 8];
    rand::fill(&mut raw[..]);
    let mut id = String::from(prefix);
    id.extend(
        raw.iter()
            .map(|byte| char::from(ALPHABET[usize::from(byte & 31)])),
    );
    id
}
