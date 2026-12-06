//! 設定ファイルの形。キーはここに入らない（[`crate::secrets`] に別に保存する）。

use std::net::SocketAddr;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use splitfeed_core::{InputId, Limits, Scheme};
use thiserror::Error;

/// いまの設定ファイルの形の番号。
pub const CURRENT_VERSION: u32 = 3;

/// 配信セットの最大数。
pub const MAX_SETS: usize = 8;

const MAX_NAME_CHARS: usize = 60;
const MAX_ID_LEN: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigFile {
    pub version: u32,
    pub ingest: IngestSettings,
    /// 管理画面を出す場所。同じPCの中だけ。
    pub admin_addr: SocketAddr,
    pub limits: LimitSettings,
    /// 配信先へ送り始めるきっかけ。番号1のファイルには無く、そのときは「自動」（それまでの動き）。
    #[serde(default)]
    pub start_mode: StartMode,
    /// 配信セット（配信先の組み合わせに名前を付けたもの）。
    #[serde(default)]
    pub sets: Vec<SetEntry>,
    /// 使う配信セット。無ければ、有効な配信先すべて。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_set: Option<String>,
    pub destinations: Vec<DestinationEntry>,
    /// 録画。番号2までのファイルには無く、そのときは初めの値。
    #[serde(default)]
    pub recording: RecordingSettings,
    /// 落ちたときの通知。番号2までのファイルには無く、そのときはすべて入。
    #[serde(default)]
    pub notify: NotifySettings,
}

/// 録画の設定。
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordingSettings {
    /// 置くフォルダ。空なら、初めの場所（Windows は「ビデオ」、Mac は「ムービー」の下の `SPLITFEED`）。
    pub dir: String,
    /// 配信を始めたら、録画も始める。
    pub with_broadcast: bool,
}

/// 何を通知するか。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotifySettings {
    /// 配信先が切れた、要確認になった。
    pub destination: bool,
    /// OBS からの入力が切れた。
    pub input: bool,
    /// 録画が止まった。
    pub recording: bool,
}

impl Default for NotifySettings {
    fn default() -> Self {
        Self {
            destination: true,
            input: true,
            recording: true,
        }
    }
}

/// 録画を置くフォルダの文字数の上限。
pub const MAX_DIR_CHARS: usize = 1024;

impl RecordingSettings {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.dir.is_empty() {
            return Ok(());
        }
        if self.dir.chars().count() > MAX_DIR_CHARS || self.dir.chars().any(char::is_control) {
            return Err("the folder is too long or contains a control character");
        }
        if !std::path::Path::new(&self.dir).is_absolute() {
            return Err("the folder must be a full path");
        }
        Ok(())
    }
}

/// 配信先へ送り始めるきっかけ。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartMode {
    /// OBS が送り始めたら、すぐ配信先へ送る。
    #[default]
    Auto,
    /// OBS から受けても送らずに待ち、画面で「配信を開始」を押したら送る。
    Manual,
}

/// 配信先のキーの扱い。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialMode {
    /// いつも同じキーを使う。キーの保存先にしまう。
    #[default]
    Saved,
    /// 配信のたびにキーが変わる。どこにも保存せず、始めるときに入れてもらう。
    EachTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetEntry {
    pub id: String,
    pub name: String,
    /// 配信先の ID。
    pub destinations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IngestSettings {
    /// OBS からの入力を受ける場所。同じPCの中だけ。
    pub addr: SocketAddr,
    pub app_name: String,
}

/// 上限と初期値。単位はバイトとミリ秒。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitSettings {
    pub max_destinations: usize,
    pub queue_max_bytes: u64,
    pub queue_max_age_ms: u64,
    pub global_budget_bytes: u64,
    pub max_message_size: u32,
    pub connect_timeout_ms: u64,
    pub write_timeout_ms: u64,
    pub backoff_max_ms: u64,
    pub drain_timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DestinationEntry {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub input: InputId,
    pub scheme: Scheme,
    pub host: String,
    pub port: u16,
    pub app: String,
    #[serde(default)]
    pub credential: CredentialMode,
    /// ひな形の名前（[`crate::services`]）。配信前チェックの目安に使う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service: Option<String>,
}

/// 配信セットが正しくない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SetError {
    #[error("the id must be 1 to 32 lowercase letters, digits or '-'")]
    Id,
    #[error("the name must be 1 to 60 characters without control characters")]
    Name,
    #[error("the set has no destination")]
    Empty,
    #[error("the set names a destination that does not exist")]
    UnknownDestination,
    #[error("the set lists the same destination twice")]
    DuplicateDestination,
    #[error("the same id is listed twice")]
    DuplicateId,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidationError {
    #[error(
        "this file was written by a newer version (file version {found}, supported up to {supported})"
    )]
    NewerVersion { found: u32, supported: u32 },
    #[error("unknown file version {0}")]
    UnknownVersion(u32),
    #[error("the admin address must be a loopback address")]
    AdminNotLoopback,
    #[error("the admin address and the ingest address must use different ports")]
    SamePort,
    #[error("destination {index}: {reason}")]
    Destination { index: usize, reason: &'static str },
    #[error("there are more destinations than the limit")]
    TooManyDestinations,
    #[error("set {index}: {reason}")]
    Set { index: usize, reason: SetError },
    #[error("there are more sets than the limit")]
    TooManySets,
    #[error("the active set does not exist")]
    ActiveSetMissing,
    #[error("recording: {0}")]
    Recording(&'static str),
    #[error(transparent)]
    Core(#[from] splitfeed_core::ConfigError),
}

impl Default for ConfigFile {
    fn default() -> Self {
        Self {
            version: CURRENT_VERSION,
            ingest: IngestSettings {
                addr: SocketAddr::from(([127, 0, 0, 1], 1935)),
                app_name: "live".to_owned(),
            },
            admin_addr: SocketAddr::from(([127, 0, 0, 1], 8765)),
            limits: LimitSettings::from(&Limits::default()),
            // 新しく使い始める人は、押すまで送らない。
            start_mode: StartMode::Manual,
            sets: Vec::new(),
            active_set: None,
            destinations: Vec::new(),
            recording: RecordingSettings::default(),
            notify: NotifySettings::default(),
        }
    }
}

impl From<&Limits> for LimitSettings {
    fn from(limits: &Limits) -> Self {
        let ms = |d: Duration| u64::try_from(d.as_millis()).unwrap_or(u64::MAX);
        Self {
            max_destinations: limits.max_destinations,
            queue_max_bytes: limits.queue_max_bytes,
            queue_max_age_ms: ms(limits.queue_max_age),
            global_budget_bytes: limits.global_budget_bytes,
            max_message_size: limits.max_message_size,
            connect_timeout_ms: ms(limits.connect_timeout),
            write_timeout_ms: ms(limits.write_timeout),
            backoff_max_ms: ms(limits.backoff_max),
            drain_timeout_ms: ms(limits.drain_timeout),
        }
    }
}

impl LimitSettings {
    /// 心臓部が使う形にする。設定ファイルにない項目は心臓部の初期値のまま。
    pub fn to_limits(&self) -> Limits {
        Limits {
            max_destinations: self.max_destinations,
            queue_max_bytes: self.queue_max_bytes,
            queue_max_age: Duration::from_millis(self.queue_max_age_ms),
            global_budget_bytes: self.global_budget_bytes,
            max_message_size: self.max_message_size,
            connect_timeout: Duration::from_millis(self.connect_timeout_ms),
            write_timeout: Duration::from_millis(self.write_timeout_ms),
            backoff_max: Duration::from_millis(self.backoff_max_ms),
            drain_timeout: Duration::from_millis(self.drain_timeout_ms),
            ..Limits::default()
        }
    }
}

fn validate_id(id: &str) -> Result<(), &'static str> {
    if id.is_empty()
        || id.len() > MAX_ID_LEN
        || !id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return Err("the id must be 1 to 32 lowercase letters, digits or '-'");
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<(), &'static str> {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_NAME_CHARS {
        return Err("the name must be 1 to 60 characters");
    }
    if name.chars().any(char::is_control) {
        return Err("the name contains a control character");
    }
    Ok(())
}

impl SetEntry {
    /// `known` は、いまある配信先の ID。
    pub fn validate(&self, known: &[&str]) -> Result<(), SetError> {
        validate_id(&self.id).map_err(|_| SetError::Id)?;
        validate_name(&self.name).map_err(|_| SetError::Name)?;
        if self.destinations.is_empty() {
            return Err(SetError::Empty);
        }
        for (index, id) in self.destinations.iter().enumerate() {
            if !known.contains(&id.as_str()) {
                return Err(SetError::UnknownDestination);
            }
            if self.destinations[..index].contains(id) {
                return Err(SetError::DuplicateDestination);
            }
        }
        Ok(())
    }
}

impl DestinationEntry {
    pub fn validate(&self) -> Result<(), &'static str> {
        validate_id(&self.id)?;
        validate_name(&self.name)?;
        if let Some(service) = &self.service
            && crate::services::find(service).is_none()
        {
            return Err("the service is not known");
        }
        if self.host.is_empty()
            || self.host.len() > 253
            || self.host.contains(['/', '@', '?', '#', ' ', '\\'])
            || self.host.chars().any(char::is_control)
        {
            return Err("the host is empty or contains a forbidden character");
        }
        if self.port == 0 {
            return Err("the port is 0");
        }
        if self.app.is_empty()
            || self.app.len() > 256
            || self.app.contains(['?', '#', '@', ' ', '\\'])
            || self.app.chars().any(char::is_control)
            || self.app.starts_with('/')
            || self.app.ends_with('/')
        {
            return Err("the app name is empty or contains a forbidden character");
        }
        Ok(())
    }
}

impl ConfigFile {
    pub fn validate(&self) -> Result<(), ValidationError> {
        if self.version > CURRENT_VERSION {
            return Err(ValidationError::NewerVersion {
                found: self.version,
                supported: CURRENT_VERSION,
            });
        }
        if self.version != CURRENT_VERSION {
            return Err(ValidationError::UnknownVersion(self.version));
        }
        if !self.ingest.addr.ip().is_loopback() {
            return Err(splitfeed_core::ConfigError::IngestNotLoopback.into());
        }
        if !self.admin_addr.ip().is_loopback() {
            return Err(ValidationError::AdminNotLoopback);
        }
        if self.admin_addr.port() == self.ingest.addr.port() {
            return Err(ValidationError::SamePort);
        }
        if self.ingest.app_name.is_empty()
            || !self
                .ingest
                .app_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return Err(splitfeed_core::ConfigError::AppName.into());
        }
        let limits = self.limits.to_limits();
        limits.validate()?;
        if self.destinations.len() > limits.max_destinations {
            return Err(ValidationError::TooManyDestinations);
        }
        for (index, destination) in self.destinations.iter().enumerate() {
            destination
                .validate()
                .map_err(|reason| ValidationError::Destination { index, reason })?;
            if self.destinations[..index]
                .iter()
                .any(|other| other.id == destination.id)
            {
                return Err(ValidationError::Destination {
                    index,
                    reason: "the same id is listed twice",
                });
            }
        }
        if self.sets.len() > MAX_SETS {
            return Err(ValidationError::TooManySets);
        }
        let known: Vec<&str> = self.destinations.iter().map(|d| d.id.as_str()).collect();
        for (index, set) in self.sets.iter().enumerate() {
            set.validate(&known)
                .map_err(|reason| ValidationError::Set { index, reason })?;
            if self.sets[..index].iter().any(|other| other.id == set.id) {
                return Err(ValidationError::Set {
                    index,
                    reason: SetError::DuplicateId,
                });
            }
        }
        if let Some(active) = &self.active_set
            && !self.sets.iter().any(|set| &set.id == active)
        {
            return Err(ValidationError::ActiveSetMissing);
        }
        self.recording
            .validate()
            .map_err(ValidationError::Recording)?;
        Ok(())
    }

    /// 番号1と2のファイルを、いまの形にする。足りない項目は読むときに初期値が入っているので、
    /// 番号だけを上げる。上げたら `true`。
    pub fn migrate(&mut self) -> bool {
        if matches!(self.version, 1 | 2) {
            self.version = CURRENT_VERSION;
            true
        } else {
            false
        }
    }

    /// いま送る対象の配信先かどうか（使うセットが無ければ、すべてが対象）。
    pub fn in_active_set(&self, destination: &str) -> bool {
        match &self.active_set {
            None => true,
            Some(active) => self
                .sets
                .iter()
                .find(|set| &set.id == active)
                .is_some_and(|set| set.destinations.iter().any(|id| id == destination)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 初期値の設定。テストで一部を書き換えて使う。
    fn base() -> ConfigFile {
        ConfigFile::default()
    }

    fn destination(id: &str) -> DestinationEntry {
        DestinationEntry {
            id: id.to_owned(),
            name: "あおぞら動画 メイン".to_owned(),
            enabled: true,
            input: InputId::Landscape,
            scheme: Scheme::Rtmps,
            host: "live.example.com".to_owned(),
            port: 443,
            app: "app".to_owned(),
            credential: CredentialMode::Saved,
            service: None,
        }
    }

    #[test]
    fn the_default_is_valid_and_round_trips() {
        let mut config = base();
        config.destinations.push(destination("d1"));
        config.validate().unwrap();
        let text = serde_json::to_string_pretty(&config).unwrap();
        assert!(!text.to_lowercase().contains("key"), "no key field: {text}");
        let back: ConfigFile = serde_json::from_str(&text).unwrap();
        assert_eq!(back, config);
        assert_eq!(back.limits.to_limits(), Limits::default());
    }

    #[test]
    fn refuses_addresses_outside_this_pc() {
        let mut config = base();
        config.admin_addr = "0.0.0.0:8765".parse().unwrap();
        assert_eq!(config.validate(), Err(ValidationError::AdminNotLoopback));

        let mut config = base();
        config.ingest.addr = "192.168.1.5:1935".parse().unwrap();
        assert!(matches!(config.validate(), Err(ValidationError::Core(_))));

        let mut config = base();
        config.admin_addr = "127.0.0.1:1935".parse().unwrap();
        assert_eq!(config.validate(), Err(ValidationError::SamePort));
    }

    #[test]
    fn refuses_bad_values() {
        let mut config = base();
        config.limits.queue_max_bytes = 0;
        assert!(config.validate().is_err());

        let mut config = base();
        config.limits.connect_timeout_ms = 61_000;
        assert!(config.validate().is_err());

        let mut config = base();
        config.version = CURRENT_VERSION + 1;
        assert!(matches!(
            config.validate(),
            Err(ValidationError::NewerVersion { found: 4, .. })
        ));
        config.version = 0;
        assert_eq!(config.validate(), Err(ValidationError::UnknownVersion(0)));

        let mut config = base();
        config.destinations = (0..9).map(|i| destination(&format!("d{i}"))).collect();
        assert_eq!(config.validate(), Err(ValidationError::TooManyDestinations));

        let mut config = base();
        config.destinations = vec![destination("d1"), destination("d1")];
        assert!(matches!(
            config.validate(),
            Err(ValidationError::Destination { index: 1, .. })
        ));

        for (field, value) in [
            ("host", "exa mple.com"),
            ("host", "user@example.com"),
            ("app", "app?key=1"),
            ("id", "Bad_ID"),
            ("name", "  "),
        ] {
            let mut entry = destination("d1");
            match field {
                "host" => entry.host = value.to_owned(),
                "app" => entry.app = value.to_owned(),
                "id" => entry.id = value.to_owned(),
                _ => entry.name = value.to_owned(),
            }
            assert!(entry.validate().is_err(), "{field}={value}");
        }
    }

    #[test]
    fn version_1_files_keep_their_behaviour() {
        let old = r#"{
            "version": 1,
            "ingest": { "addr": "127.0.0.1:1935", "app_name": "live" },
            "admin_addr": "127.0.0.1:8765",
            "limits": { "max_destinations": 8, "queue_max_bytes": 33554432,
                "queue_max_age_ms": 1500, "global_budget_bytes": 268435456,
                "max_message_size": 16777216, "connect_timeout_ms": 10000,
                "write_timeout_ms": 5000, "backoff_max_ms": 30000, "drain_timeout_ms": 5000 },
            "destinations": [ { "id": "d1", "name": "あおぞら動画 メイン", "enabled": true,
                "input": "landscape", "scheme": "rtmps", "host": "live.example.com",
                "port": 443, "app": "app" } ]
        }"#;
        let mut config: ConfigFile = serde_json::from_str(old).unwrap();
        assert!(config.validate().is_err(), "not valid until migrated");
        assert!(config.migrate());
        config.validate().unwrap();
        assert_eq!(config.version, CURRENT_VERSION);
        assert_eq!(config.start_mode, StartMode::Auto, "the old behaviour");
        assert!(config.sets.is_empty());
        assert_eq!(config.destinations[0].credential, CredentialMode::Saved);
        assert!(!config.migrate(), "only once");
        // 新しく始める人は、押すまで送らない。
        assert_eq!(ConfigFile::default().start_mode, StartMode::Manual);
    }

    #[test]
    fn version_2_files_get_the_recording_and_notify_defaults() {
        let mut old = serde_json::to_value(base()).unwrap();
        old["version"] = 2.into();
        old["start_mode"] = "manual".into();
        for added in ["recording", "notify"] {
            old.as_object_mut().unwrap().remove(added);
        }
        let mut config: ConfigFile = serde_json::from_value(old).unwrap();
        assert!(config.validate().is_err(), "not valid until migrated");
        assert!(config.migrate());
        config.validate().unwrap();
        assert_eq!(config.version, CURRENT_VERSION);
        assert_eq!(config.start_mode, StartMode::Manual, "kept as it was");
        assert_eq!(config.recording, RecordingSettings::default());
        assert!(!config.recording.with_broadcast);
        assert_eq!(
            config.notify,
            NotifySettings {
                destination: true,
                input: true,
                recording: true
            }
        );
    }

    #[test]
    fn the_recording_folder_must_be_a_full_path() {
        let mut config = base();
        config.recording.dir = "videos/here".to_owned();
        assert!(matches!(
            config.validate(),
            Err(ValidationError::Recording(_))
        ));
        config.recording.dir = std::env::temp_dir().display().to_string();
        config.validate().unwrap();
        config.recording.dir.push('\u{7}');
        assert!(config.validate().is_err());
    }

    #[test]
    fn sets_are_checked() {
        let mut config = base();
        config.destinations = vec![destination("d1"), destination("d2")];
        let set = |id: &str, destinations: &[&str]| SetEntry {
            id: id.to_owned(),
            name: "ふだんの2か所".to_owned(),
            destinations: destinations.iter().map(|d| (*d).to_owned()).collect(),
        };
        config.sets = vec![set("s1", &["d1", "d2"]), set("s2", &["d2"])];
        config.active_set = Some("s2".to_owned());
        config.validate().unwrap();
        assert!(!config.in_active_set("d1"));
        assert!(config.in_active_set("d2"));
        let text = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<ConfigFile>(&text).unwrap(), config);

        config.active_set = None;
        assert!(config.in_active_set("d1"));

        for broken in [
            vec![set("s1", &[])],
            vec![set("s1", &["nope"])],
            vec![set("s1", &["d1", "d1"])],
            vec![set("s1", &["d1"]), set("s1", &["d2"])],
            vec![set("Bad", &["d1"])],
        ] {
            let mut config = config.clone();
            config.sets = broken;
            assert!(
                matches!(config.validate(), Err(ValidationError::Set { .. })),
                "{:?}",
                config.sets
            );
        }
        let mut many = config.clone();
        many.sets = (0..=MAX_SETS)
            .map(|i| set(&format!("s{i}"), &["d1"]))
            .collect();
        assert_eq!(many.validate(), Err(ValidationError::TooManySets));
        let mut missing = config.clone();
        missing.active_set = Some("gone".to_owned());
        assert_eq!(missing.validate(), Err(ValidationError::ActiveSetMissing));

        let mut unknown = config.clone();
        unknown.destinations[0].service = Some("no-such-service".to_owned());
        assert!(unknown.validate().is_err());
        unknown.destinations[0].service = Some("twitch".to_owned());
        unknown.validate().unwrap();
    }

    #[test]
    fn unknown_fields_are_an_error() {
        let mut value = serde_json::to_value(ConfigFile::default()).unwrap();
        value["stream_key"] = "oops".into();
        assert!(serde_json::from_value::<ConfigFile>(value).is_err());
    }
}
