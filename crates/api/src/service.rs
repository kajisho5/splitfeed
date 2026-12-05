//! 画面からの操作を、設定の保存と心臓部への命令に直す。
//!
//! 順番は必ず「保存してから、心臓部へ知らせる」。保存できなかった変更は心臓部に伝えない。
//! キーは受け取って保存するだけで、読み戻して返すことはない（入力キーを作り直したときの1回を除く）。

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use splitfeed_config::model::DestinationEntry;
use splitfeed_config::secrets::{self, SecretStore};
use splitfeed_config::server_url::{self, ServerUrl};
use splitfeed_config::{ConfigFile, SecretError, Store, StoreError};
use splitfeed_core::events::Event;
use splitfeed_core::{
    Command, CommandError, DestinationConfig, InputConfig, InputId, Relay, RelayConfig, Secret,
    Snapshot,
};
use splitfeed_observe::ProcessUsage;
use thiserror::Error;
use time::OffsetDateTime;
use tokio::sync::watch;

use crate::canary::{self, PcCheck};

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
        match secrets.get(&secrets::destination_key_name(&entry.id))? {
            Some(key) if !key.is_empty() => destinations.push(to_core(entry, key)),
            _ => keyless.push(entry.id.clone()),
        }
    }

    let relay_config = RelayConfig {
        ingest_addr: config.ingest.addr,
        app_name: config.ingest.app_name.clone(),
        inputs,
        limits: config.limits.to_limits(),
        tls,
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

fn to_core(entry: &DestinationEntry, key: Secret) -> DestinationConfig {
    DestinationConfig {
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
    fn invalid(field: &'static str, code: &'static str) -> Self {
        Self {
            kind: ErrorKind::Invalid,
            code,
            field: Some(field),
        }
    }

    fn plain(kind: ErrorKind, code: &'static str) -> Self {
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
    #[serde(default)]
    pub stream_key: String,
}

/// 画面へ返す配信先の内容。キーは入らない。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DestinationInfo {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub input: InputId,
    pub url: String,
    /// キーが保存されているか。
    pub has_key: bool,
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
    relay: Arc<Relay>,
    store: Store,
    secrets: Box<dyn SecretStore>,
    config: Mutex<ConfigFile>,
    /// キーが保存されていない配信先の ID。
    keyless: Mutex<Vec<String>>,
    notices: Vec<Notice>,
    pc_check: watch::Sender<PcCheck>,
    canary_path: Option<PathBuf>,
    process: watch::Receiver<Option<ProcessUsage>>,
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
        }
    }

    fn config(&self) -> std::sync::MutexGuard<'_, ConfigFile> {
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
        StateView {
            keyless: self.keyless(),
            order: self
                .config()
                .destinations
                .iter()
                .map(|entry| entry.id.clone())
                .collect(),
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
        let has_key = matches!(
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
        };
        entry.validate().map_err(|reason| {
            if reason.contains("name") {
                ApiError::invalid("name", "name_invalid")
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

    fn save(&self, config: &ConfigFile) -> Result<(), ApiError> {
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
        if input.stream_key.is_empty() {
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
            let id = new_id();
            if !config.destinations.iter().any(|entry| entry.id == id) {
                break id;
            }
        };
        let entry = Self::entry_from(id, input)?;
        let key = Secret::new(input.stream_key.clone());
        let key_name = secrets::destination_key_name(&entry.id);

        self.secrets
            .set(&key_name, &key)
            .map_err(Self::secret_failed)?;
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
            .send(Command::UpsertDestination(to_core(&entry, key)))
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
        let key = if input.stream_key.is_empty() {
            match &previous_key {
                Some(key) if !key.is_empty() => key.clone(),
                _ => return Err(ApiError::invalid("stream_key", "key_required")),
            }
        } else {
            Secret::new(input.stream_key.clone())
        };
        let key_changed = previous_key.as_ref() != Some(&key);

        if key_changed {
            self.secrets
                .set(&key_name, &key)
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
            .send(Command::UpsertDestination(to_core(&entry, key)))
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
        let mut next = config.clone();
        next.destinations.remove(index);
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

/// 配信先の ID を作る。`d-` と、英小文字と数字8文字。
fn new_id() -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut raw = [0u8; 8];
    rand::fill(&mut raw[..]);
    let mut id = String::from("d-");
    id.extend(
        raw.iter()
            .map(|byte| char::from(ALPHABET[usize::from(byte & 31)])),
    );
    id
}
