//! 心臓部が受け取る設定と、配信先の状態。
//!
//! 設定ファイルの読み書きや秘密情報の保存は config 部品の仕事。
//! ここにあるのは、動いている心臓部が使う形だけ。

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use thiserror::Error;

const MIB: u64 = 1024 * 1024;

/// 入力の区別。同時に受けるのは最大2本（横型と縦型）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputId {
    /// 横型。
    Landscape,
    /// 縦型。
    Portrait,
}

impl InputId {
    pub const ALL: [InputId; 2] = [InputId::Landscape, InputId::Portrait];

    pub fn index(self) -> usize {
        match self {
            InputId::Landscape => 0,
            InputId::Portrait => 1,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            InputId::Landscape => "landscape",
            InputId::Portrait => "portrait",
        }
    }
}

/// 秘密の文字列（入力キー、配信先のストリームキー）。
/// 表示やログに出しても中身は見えない。写しの出力（Serialize）もできない。
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// 中身を取り出す。通信に載せるときだけ使う。
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 比べるのにかかる時間から中身を推測されない比べ方。
    pub fn matches(&self, candidate: &str) -> bool {
        self.0.as_bytes().ct_eq(candidate.as_bytes()).into()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

#[derive(Debug, Clone)]
pub struct InputConfig {
    pub id: InputId,
    /// OBS が配信キーとして送ってくる文字列。
    pub key: Secret,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scheme {
    Rtmp,
    Rtmps,
}

impl Scheme {
    pub fn as_str(self) -> &'static str {
        match self {
            Scheme::Rtmp => "rtmp",
            Scheme::Rtmps => "rtmps",
        }
    }
}

/// 配信先へ送り始めるきっかけ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartPolicy {
    /// 入力が始まったら、すぐ送り始める。
    WithInput,
    /// 入力が始まっても送らずに待ち、[`crate::Command::StartDestinations`] で送り始める。
    OnCommand,
}

/// 配信先1件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationConfig {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// どの入力（横型・縦型）を送るか。
    pub input: InputId,
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    /// 配信先のアプリ名（URL のホスト名のあとの部分）。
    pub app: String,
    /// いつも同じキーを使う配信先のキー。`key_per_session` のときは使わない。
    pub stream_key: Secret,
    pub start: StartPolicy,
    /// 配信のたびにキーが変わる配信先。キーは [`crate::Command::StartDestinations`] で受け取り、
    /// 入力が終わるか、配信を止めたら忘れる。
    pub key_per_session: bool,
}

impl DestinationConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.id.is_empty() {
            return Err(ConfigError::Destination("id is empty"));
        }
        if self.host.is_empty() || self.host.contains(['/', '@', '?', '#', ' ']) {
            return Err(ConfigError::Destination(
                "host is empty or contains a forbidden character",
            ));
        }
        if self.port == 0 {
            return Err(ConfigError::Destination("port is 0"));
        }
        if self.app.is_empty() {
            return Err(ConfigError::Destination("app is empty"));
        }
        if !self.key_per_session && self.stream_key.is_empty() {
            return Err(ConfigError::Destination("stream key is empty"));
        }
        Ok(())
    }

    /// 接続先を表す URL（キーを含まない）。配信先へ `tcUrl` として知らせる。
    pub fn tc_url(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        format!(
            "{}://{}:{}/{}",
            self.scheme.as_str(),
            host,
            self.port,
            self.app
        )
    }
}

/// 初期値と上限。値の根拠は仕様書の「MVPの動作前提・初期値」。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// 配信先の最大数（1〜8）。
    pub max_destinations: usize,
    /// 配信先1件の待ち行列の上限（バイト）。
    pub queue_max_bytes: u64,
    /// 配信先1件の待ち行列で、いちばん古いメッセージが待ってよい時間。
    pub queue_max_age: Duration,
    /// 全配信先で共有するペイロードの上限（バイト）。
    pub global_budget_bytes: u64,
    /// 1メッセージの上限（バイト）。
    pub max_message_size: u32,
    /// 配信先への接続を待つ時間（1〜60秒）。
    pub connect_timeout: Duration,
    /// 配信先への1回の書き込みを待つ時間（1〜30秒）。
    pub write_timeout: Duration,
    /// 再接続の待ち時間の最初の値。
    pub backoff_base: Duration,
    /// 再接続の待ち時間の上限（1〜300秒）。
    pub backoff_max: Duration,
    /// 停止のとき、待ち行列に残った分を送り切るのを待つ時間（0〜30秒）。
    pub drain_timeout: Duration,
    /// 入力が切れてから、同じ入力の入り直しを待つ時間。
    pub input_reconnect_grace: Duration,
    /// 録画を置く場所の空きがこれを下回ったら、録画だけを止める（バイト）。
    pub recording_min_free_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_destinations: 8,
            queue_max_bytes: 32 * MIB,
            queue_max_age: Duration::from_millis(1500),
            global_budget_bytes: 256 * MIB,
            max_message_size: 16 * MIB as u32,
            connect_timeout: Duration::from_secs(10),
            write_timeout: Duration::from_secs(5),
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(30),
            drain_timeout: Duration::from_secs(5),
            input_reconnect_grace: Duration::from_secs(10),
            recording_min_free_bytes: 5 * 1024 * MIB,
        }
    }
}

impl Limits {
    pub fn validate(&self) -> Result<(), ConfigError> {
        let secs = |d: Duration| d.as_secs_f64();
        if !(1..=8).contains(&self.max_destinations) {
            return Err(ConfigError::Limits("max_destinations must be 1 to 8"));
        }
        if self.queue_max_bytes == 0 || self.queue_max_age.is_zero() {
            return Err(ConfigError::Limits("queue limits must be greater than 0"));
        }
        if self.global_budget_bytes == 0 {
            return Err(ConfigError::Limits("global budget must be greater than 0"));
        }
        if self.queue_max_bytes > self.global_budget_bytes {
            return Err(ConfigError::Limits("queue limit exceeds the global budget"));
        }
        if self.max_message_size == 0 || u64::from(self.max_message_size) > self.queue_max_bytes {
            return Err(ConfigError::Limits(
                "max message size must be greater than 0 and fit in one queue",
            ));
        }
        if !(1.0..=60.0).contains(&secs(self.connect_timeout)) {
            return Err(ConfigError::Limits(
                "connect timeout must be 1 to 60 seconds",
            ));
        }
        if !(1.0..=30.0).contains(&secs(self.write_timeout)) {
            return Err(ConfigError::Limits("write timeout must be 1 to 30 seconds"));
        }
        if !(1.0..=300.0).contains(&secs(self.backoff_max)) {
            return Err(ConfigError::Limits("backoff max must be 1 to 300 seconds"));
        }
        if self.backoff_base.is_zero() || self.backoff_base > self.backoff_max {
            return Err(ConfigError::Limits(
                "backoff base must be greater than 0 and at most the max",
            ));
        }
        if secs(self.drain_timeout) > 30.0 {
            return Err(ConfigError::Limits("drain timeout must be 0 to 30 seconds"));
        }
        Ok(())
    }
}

/// 心臓部を起動するための設定。
#[derive(Clone)]
pub struct RelayConfig {
    /// OBS からの入力を受ける場所。同じPCの中（ループバック）だけ。
    pub ingest_addr: SocketAddr,
    /// 入力のアプリ名（初期値 `live`）。
    pub app_name: String,
    pub inputs: Vec<InputConfig>,
    pub limits: Limits,
    /// RTMPS 出力用の設定。証明書の検証は必ず行う（[`crate::tls`] で作る）。
    pub tls: Arc<rustls::ClientConfig>,
    /// 録画を置く場所の空きを調べる道具。
    pub disk: Arc<dyn crate::record::DiskSpace>,
}

impl RelayConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if !self.ingest_addr.ip().is_loopback() {
            return Err(ConfigError::IngestNotLoopback);
        }
        if self.app_name.is_empty()
            || !self
                .app_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(ConfigError::AppName);
        }
        if self.inputs.is_empty() || self.inputs.len() > InputId::ALL.len() {
            return Err(ConfigError::Inputs("there must be 1 or 2 inputs"));
        }
        for (i, input) in self.inputs.iter().enumerate() {
            if input.key.is_empty() {
                return Err(ConfigError::Inputs("input key is empty"));
            }
            for other in &self.inputs[..i] {
                if other.id == input.id {
                    return Err(ConfigError::Inputs("the same input is listed twice"));
                }
                if other.key == input.key {
                    return Err(ConfigError::Inputs("two inputs share the same key"));
                }
            }
        }
        self.limits.validate()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigError {
    #[error("the ingest address must be a loopback address")]
    IngestNotLoopback,
    #[error("the app name must be non-empty and use only letters, digits, '_' and '-'")]
    AppName,
    #[error("invalid inputs: {0}")]
    Inputs(&'static str),
    #[error("invalid limits: {0}")]
    Limits(&'static str),
    #[error("invalid destination: {0}")]
    Destination(&'static str),
}

/// 状態が変わった理由、または直近のエラーの種類。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReasonCode {
    // 人が直すまで自動では再試行しないもの
    /// 配信先にキーを拒否された。
    AuthRejected,
    /// 配信先に接続（アプリ名など）を拒否された。
    ConnectRejected,
    /// 配信先の証明書を検証できなかった。
    TlsCertificateInvalid,
    /// 設定が正しくない。
    InvalidConfig,
    // 入力の次の開始まで再開できないもの
    /// キーフレームの見分けを確認できていない映像方式なので、途中から入り直せない。
    CodecUnverified,
    /// 入り直しに要る設定（シーケンスヘッダー）を受け取っていない。
    MissingInitData,
    // 自動で再試行するもの
    DnsFailed,
    ConnectFailed,
    ConnectTimeout,
    TlsHandshakeFailed,
    /// 接続後のやりとり（挨拶・配信開始）が時間内に終わらなかった。
    SetupTimeout,
    WriteTimeout,
    /// 配信先から接続を閉じられた。
    RemoteClosed,
    /// 配信先から配信の終了やエラーを知らされた。
    RemoteError,
    Io,
    /// 配信先の返事が RTMP として正しくない。
    Protocol,
    /// 待ち行列がバイト数の上限に達した（過負荷）。
    QueueBytesExceeded,
    /// 待ち行列の滞留時間が上限に達した（過負荷）。
    QueueAgeExceeded,
    /// 全体のメモリ予算を空けるために切った（過負荷）。
    GlobalMemoryBudget,
    // 録画だけに起きるもの
    /// 録画を置く場所の空きが足りない。
    DiskLow,
    /// 録画のファイルを作れなかった。
    FileCreateFailed,
    /// 録画のファイルに書けなかった。
    FileWriteFailed,
}

impl ReasonCode {
    /// 過負荷で切ったものかどうか（通信障害や認証エラーと区別する）。
    pub fn is_overload(self) -> bool {
        matches!(
            self,
            ReasonCode::QueueBytesExceeded
                | ReasonCode::QueueAgeExceeded
                | ReasonCode::GlobalMemoryBudget
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            ReasonCode::AuthRejected => "auth_rejected",
            ReasonCode::ConnectRejected => "connect_rejected",
            ReasonCode::TlsCertificateInvalid => "tls_certificate_invalid",
            ReasonCode::InvalidConfig => "invalid_config",
            ReasonCode::CodecUnverified => "codec_unverified",
            ReasonCode::MissingInitData => "missing_init_data",
            ReasonCode::DnsFailed => "dns_failed",
            ReasonCode::ConnectFailed => "connect_failed",
            ReasonCode::ConnectTimeout => "connect_timeout",
            ReasonCode::TlsHandshakeFailed => "tls_handshake_failed",
            ReasonCode::SetupTimeout => "setup_timeout",
            ReasonCode::WriteTimeout => "write_timeout",
            ReasonCode::RemoteClosed => "remote_closed",
            ReasonCode::RemoteError => "remote_error",
            ReasonCode::Io => "io",
            ReasonCode::Protocol => "protocol",
            ReasonCode::QueueBytesExceeded => "queue_bytes_exceeded",
            ReasonCode::QueueAgeExceeded => "queue_age_exceeded",
            ReasonCode::GlobalMemoryBudget => "global_memory_budget",
            ReasonCode::DiskLow => "disk_low",
            ReasonCode::FileCreateFailed => "file_create_failed",
            ReasonCode::FileWriteFailed => "file_write_failed",
        }
    }
}

/// 配信先の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DestinationState {
    /// 無効。
    Disabled,
    /// 待機中（入力が来るのを待っている）。
    Idle,
    /// 接続中。
    Connecting,
    /// 開始待ち（入力はあるが、まだ送っていない）。
    Held,
    /// キー待ち（配信のたびに変わるキーが、まだ入っていない）。
    NeedsKey,
    /// 配信中。
    Live,
    /// 再接続待ち。
    Backoff { until: Instant, attempt: u32 },
    /// 要確認。認証拒否・証明書・不正設定。自動再試行しない。
    NeedsAttention { reason: ReasonCode },
    /// 要再同期。入力の次の開始まで再開しない。
    NeedsResync { reason: ReasonCode },
    /// 停止中。
    Stopping,
}

impl DestinationState {
    pub fn name(&self) -> &'static str {
        match self {
            DestinationState::Disabled => "disabled",
            DestinationState::Idle => "idle",
            DestinationState::Connecting => "connecting",
            DestinationState::Held => "held",
            DestinationState::NeedsKey => "needs_key",
            DestinationState::Live => "live",
            DestinationState::Backoff { .. } => "backoff",
            DestinationState::NeedsAttention { .. } => "needs_attention",
            DestinationState::NeedsResync { .. } => "needs_resync",
            DestinationState::Stopping => "stopping",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> RelayConfig {
        RelayConfig {
            ingest_addr: "127.0.0.1:1935".parse().unwrap(),
            app_name: "live".into(),
            inputs: vec![InputConfig {
                id: InputId::Landscape,
                key: Secret::new("abc"),
            }],
            limits: Limits::default(),
            tls: crate::tls::client_config(rustls::RootCertStore::empty()),
            disk: Arc::new(crate::record::UnknownDisk),
        }
    }

    #[test]
    fn defaults_are_valid() {
        assert_eq!(config().validate(), Ok(()));
    }

    #[test]
    fn rejects_non_loopback_and_bad_names() {
        let mut c = config();
        c.ingest_addr = "0.0.0.0:1935".parse().unwrap();
        assert_eq!(c.validate(), Err(ConfigError::IngestNotLoopback));
        let mut c = config();
        c.ingest_addr = "192.168.1.5:1935".parse().unwrap();
        assert_eq!(c.validate(), Err(ConfigError::IngestNotLoopback));
        let mut c = config();
        c.ingest_addr = "[::1]:1935".parse().unwrap();
        assert_eq!(c.validate(), Ok(()));
        for bad in ["", "live/x", "ラ"] {
            let mut c = config();
            c.app_name = bad.into();
            assert_eq!(c.validate(), Err(ConfigError::AppName));
        }
    }

    #[test]
    fn rejects_duplicate_inputs_and_keys() {
        let mut c = config();
        c.inputs.push(InputConfig {
            id: InputId::Portrait,
            key: Secret::new("abc"),
        });
        assert!(matches!(c.validate(), Err(ConfigError::Inputs(_))));
        c.inputs[1].key = Secret::new("xyz");
        assert_eq!(c.validate(), Ok(()));
        c.inputs[1].id = InputId::Landscape;
        assert!(matches!(c.validate(), Err(ConfigError::Inputs(_))));
        c.inputs.clear();
        assert!(matches!(c.validate(), Err(ConfigError::Inputs(_))));
    }

    #[test]
    fn rejects_limits_that_contradict_the_budget() {
        let cases: [fn(&mut Limits); 9] = [
            |l| l.max_destinations = 9,
            |l| l.max_destinations = 0,
            |l| l.queue_max_bytes = 0,
            |l| l.queue_max_bytes = l.global_budget_bytes + 1,
            |l| l.max_message_size = (l.queue_max_bytes + 1) as u32,
            |l| l.connect_timeout = Duration::from_secs(61),
            |l| l.write_timeout = Duration::from_millis(500),
            |l| l.backoff_max = Duration::from_secs(301),
            |l| l.drain_timeout = Duration::from_secs(31),
        ];
        for change in cases {
            let mut limits = Limits::default();
            change(&mut limits);
            assert!(limits.validate().is_err(), "{limits:?}");
        }
    }

    #[test]
    fn secrets_do_not_leak_through_debug() {
        let secret = Secret::new("live_1234_abcd");
        assert_eq!(format!("{secret:?}"), "Secret(***)");
        assert!(secret.matches("live_1234_abcd"));
        assert!(!secret.matches("live_1234_abce"));
        assert!(!secret.matches("live"));
        let dest = DestinationConfig {
            id: "a".into(),
            name: "あおぞら動画".into(),
            enabled: true,
            input: InputId::Landscape,
            scheme: Scheme::Rtmps,
            host: "ingest.example.invalid".into(),
            port: 443,
            app: "live2".into(),
            stream_key: secret,
            start: StartPolicy::WithInput,
            key_per_session: false,
        };
        assert!(!format!("{dest:?}").contains("1234"));
        assert_eq!(dest.tc_url(), "rtmps://ingest.example.invalid:443/live2");
        assert_eq!(dest.validate(), Ok(()));
    }
}
