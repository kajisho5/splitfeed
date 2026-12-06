//! 設定ファイルの読み書き。
//!
//! - 書くとき：別名で書き切ってから置き換える。途中で落ちても、読める設定が必ず残る
//! - 直前の正常な設定を `config.json.bak` に1つ残す
//! - 読むとき：壊れていたらバックアップから戻す。両方だめなら、何も上書きせずにエラーを返す

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::model::{ConfigFile, ValidationError};

const FILE: &str = "config.json";
const BACKUP: &str = "config.json.bak";
const TEMP: &str = "config.json.tmp";
const BACKUP_TEMP: &str = "config.json.bak.tmp";
/// 壊れていた設定を、調べられるように残しておく名前。
const BROKEN: &str = "config.json.broken";
/// 形の番号を上げる前の設定を、そのまま残しておく名前。
const BEFORE_MIGRATION: &str = "config.json.before-migration";

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("could not use the data folder {path}: {source}")]
    Folder { path: PathBuf, source: io::Error },
    #[error("could not read or write {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    /// 設定もバックアップも読めない。ファイルはそのまま残してある。
    #[error(
        "the settings file is damaged and the backup could not be used ({file}; backup: {backup})"
    )]
    Damaged { file: String, backup: String },
    #[error("the settings are not valid: {0}")]
    Invalid(#[from] ValidationError),
}

/// 読み込んだ結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    pub config: ConfigFile,
    /// 設定が壊れていて、バックアップから戻した。
    pub recovered_from_backup: bool,
}

pub struct Store {
    dir: PathBuf,
}

impl Store {
    /// 保存先のフォルダを決める。なければ作る（自分だけが読める権限で）。
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let dir = dir.into();
        create_private_dir(&dir).map_err(|source| StoreError::Folder {
            path: dir.clone(),
            source,
        })?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    /// 読む。設定がまだなければ `None`（初回起動）。
    pub fn load(&self) -> Result<Option<Loaded>, StoreError> {
        let main = read_valid(&self.path(FILE));
        match main {
            Ok(Some((config, migrated))) => {
                if migrated {
                    self.keep_before_migration()?;
                    self.write_replacing(FILE, TEMP, &config)?;
                }
                Ok(Some(Loaded {
                    config,
                    recovered_from_backup: false,
                }))
            }
            Ok(None) => match read_valid(&self.path(BACKUP)) {
                // 設定だけ消えてバックアップが残っている場合も、バックアップから戻す。
                Ok(Some((config, _))) => {
                    self.restore(&config, false)?;
                    Ok(Some(Loaded {
                        config,
                        recovered_from_backup: true,
                    }))
                }
                Ok(None) => Ok(None),
                Err(backup) => Err(StoreError::Damaged {
                    file: "missing".to_owned(),
                    backup,
                }),
            },
            Err(file) => match read_valid(&self.path(BACKUP)) {
                Ok(Some((config, _))) => {
                    self.restore(&config, true)?;
                    Ok(Some(Loaded {
                        config,
                        recovered_from_backup: true,
                    }))
                }
                Ok(None) => Err(StoreError::Damaged {
                    file,
                    backup: "missing".to_owned(),
                }),
                Err(backup) => Err(StoreError::Damaged { file, backup }),
            },
        }
    }

    /// 形の番号を上げる前の設定ファイルを、中身を変えずに別名で残す。
    fn keep_before_migration(&self) -> Result<(), StoreError> {
        let from = self.path(FILE);
        let to = self.path(BEFORE_MIGRATION);
        fs::copy(&from, &to)
            .map(|_| ())
            .map_err(|source| StoreError::Io { path: to, source })
    }

    /// バックアップの内容を設定として置き直す。壊れていた設定は別名で残す。
    fn restore(&self, config: &ConfigFile, keep_broken: bool) -> Result<(), StoreError> {
        if keep_broken {
            let from = self.path(FILE);
            let to = self.path(BROKEN);
            fs::rename(&from, &to).map_err(|source| StoreError::Io { path: from, source })?;
        }
        self.write_replacing(FILE, TEMP, config)
    }

    /// 保存する。検査に通らない設定は書かない。
    pub fn save(&self, config: &ConfigFile) -> Result<(), StoreError> {
        config.validate()?;
        // いまの設定が読めるものなら、バックアップへ写してから置き換える。
        let current = self.path(FILE);
        if let Ok(Some((previous, _))) = read_valid(&current) {
            self.write_replacing(BACKUP, BACKUP_TEMP, &previous)?;
        }
        self.write_replacing(FILE, TEMP, config)
    }

    fn write_replacing(
        &self,
        name: &str,
        temp_name: &str,
        config: &ConfigFile,
    ) -> Result<(), StoreError> {
        let temp = self.path(temp_name);
        let target = self.path(name);
        let io_error = |path: &Path| {
            let path = path.to_owned();
            move |source| StoreError::Io { path, source }
        };
        let mut text = serde_json::to_string_pretty(config).expect("settings serialize");
        text.push('\n');
        let mut file = create_private_file(&temp).map_err(io_error(&temp))?;
        file.write_all(text.as_bytes()).map_err(io_error(&temp))?;
        // 電源が落ちても中身が残るよう、置き換える前に書き切る。
        file.sync_all().map_err(io_error(&temp))?;
        drop(file);
        fs::rename(&temp, &target).map_err(io_error(&target))?;
        sync_dir(&self.dir);
        Ok(())
    }
}

/// 読んで検査する。ファイルがなければ `Ok(None)`。読めない・壊れている・検査に通らないときは理由。
/// 読んで検査する。古い形だったら、いまの形にして `true` を添える。
fn read_valid(path: &Path) -> Result<Option<(ConfigFile, bool)>, String> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.to_string()),
    };
    let mut config: ConfigFile = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let migrated = config.migrate();
    config.validate().map_err(|error| error.to_string())?;
    Ok(Some((config, migrated)))
}

#[cfg(unix)]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    // すでにあったフォルダも、自分だけが読めるようにする。
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}

/// Windows では `%LOCALAPPDATA%` の下に置く。そこは初めから本人だけが読める。
#[cfg(not(unix))]
fn create_private_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
pub(crate) fn create_private_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
pub(crate) fn create_private_file(path: &Path) -> io::Result<File> {
    File::create(path)
}

/// フォルダの中身の変更（名前の付け替え）を書き切る。できない仕組みのOSでは何もしない。
#[cfg(unix)]
fn sync_dir(dir: &Path) {
    // 失敗しても設定の中身は書き切ってあり、置き換えも済んでいる。
    // 残るのは「電源断のとき、置き換え前の設定に戻ることがある」だけなので、続ける。
    if let Ok(handle) = File::open(dir) {
        let _ = handle.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// 初期値の設定。テストで一部を書き換えて使う。
    fn base() -> ConfigFile {
        ConfigFile::default()
    }
    use crate::model::DestinationEntry;
    use splitfeed_core::{InputId, Scheme};

    fn with_destination(name: &str) -> ConfigFile {
        let mut config = base();
        config.destinations.push(DestinationEntry {
            id: "d1".to_owned(),
            name: name.to_owned(),
            enabled: true,
            input: InputId::Landscape,
            scheme: Scheme::Rtmp,
            host: "live.example.com".to_owned(),
            port: 1935,
            app: "app".to_owned(),
            credential: crate::model::CredentialMode::Saved,
            service: None,
        });
        config
    }

    #[test]
    fn first_run_has_no_settings() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("SplitFeed")).unwrap();
        assert_eq!(store.load().unwrap(), None);
    }

    #[test]
    fn saves_and_keeps_one_backup() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let first = with_destination("あおぞら動画");
        let second = with_destination("みなと配信");
        store.save(&first).unwrap();
        assert!(!store.path(BACKUP).exists());
        store.save(&second).unwrap();

        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.config, second);
        assert!(!loaded.recovered_from_backup);
        assert_eq!(
            read_valid(&store.path(BACKUP)).unwrap().unwrap(),
            (first, false)
        );
        assert!(!store.path(TEMP).exists());
        assert!(!store.path(BACKUP_TEMP).exists());
    }

    #[test]
    fn a_damaged_file_is_recovered_from_the_backup_and_kept_for_inspection() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let first = with_destination("あおぞら動画");
        store.save(&first).unwrap();
        store.save(&with_destination("みなと配信")).unwrap();
        fs::write(store.path(FILE), "{ this is not json").unwrap();

        let loaded = store.load().unwrap().unwrap();
        assert!(loaded.recovered_from_backup);
        assert_eq!(loaded.config, first);
        assert_eq!(
            fs::read_to_string(store.path(BROKEN)).unwrap(),
            "{ this is not json"
        );
        // 次に読んだときは、ふつうに読める。
        assert!(!store.load().unwrap().unwrap().recovered_from_backup);
    }

    #[test]
    fn a_version_1_file_is_upgraded_and_the_original_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut old = serde_json::to_value(with_destination("あおぞら動画")).unwrap();
        old["version"] = 1.into();
        for added in ["start_mode", "sets"] {
            old.as_object_mut().unwrap().remove(added);
        }
        old["destinations"][0]
            .as_object_mut()
            .unwrap()
            .remove("credential");
        let original = serde_json::to_string_pretty(&old).unwrap();
        fs::write(store.path(FILE), &original).unwrap();

        let loaded = store.load().unwrap().unwrap();
        assert!(!loaded.recovered_from_backup);
        assert_eq!(loaded.config.version, crate::model::CURRENT_VERSION);
        assert_eq!(loaded.config.start_mode, crate::model::StartMode::Auto);
        assert_eq!(loaded.config.destinations[0].name, "あおぞら動画");
        // 元のファイルは、中身を変えずに残す。
        assert_eq!(
            fs::read_to_string(store.path(BEFORE_MIGRATION)).unwrap(),
            original
        );
        // 置き直したファイルは、もう新しい形。
        assert_eq!(
            read_valid(&store.path(FILE)).unwrap().unwrap(),
            (loaded.config, false)
        );
    }

    #[test]
    fn a_version_2_file_is_upgraded_and_the_original_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut old = serde_json::to_value(with_destination("みなと配信")).unwrap();
        old["version"] = 2.into();
        for added in ["recording", "notify"] {
            old.as_object_mut().unwrap().remove(added);
        }
        let original = serde_json::to_string_pretty(&old).unwrap();
        fs::write(store.path(FILE), &original).unwrap();

        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.config.version, crate::model::CURRENT_VERSION);
        assert_eq!(loaded.config.destinations[0].name, "みなと配信");
        assert!(loaded.config.notify.destination);
        assert_eq!(loaded.config.recording.dir, "");
        assert_eq!(
            fs::read_to_string(store.path(BEFORE_MIGRATION)).unwrap(),
            original
        );
        assert_eq!(
            read_valid(&store.path(FILE)).unwrap().unwrap(),
            (loaded.config, false)
        );
    }

    #[test]
    fn when_both_are_damaged_nothing_is_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        fs::write(store.path(FILE), "broken").unwrap();
        fs::write(store.path(BACKUP), "also broken").unwrap();
        assert!(matches!(store.load(), Err(StoreError::Damaged { .. })));
        assert_eq!(fs::read_to_string(store.path(FILE)).unwrap(), "broken");
        assert_eq!(
            fs::read_to_string(store.path(BACKUP)).unwrap(),
            "also broken"
        );

        // バックアップがない場合も同じ。
        fs::remove_file(store.path(BACKUP)).unwrap();
        assert!(matches!(store.load(), Err(StoreError::Damaged { .. })));
        assert_eq!(fs::read_to_string(store.path(FILE)).unwrap(), "broken");
    }

    #[test]
    fn a_file_from_a_newer_version_is_not_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut newer = serde_json::to_value(ConfigFile::default()).unwrap();
        newer["version"] = 99.into();
        let text = serde_json::to_string(&newer).unwrap();
        fs::write(store.path(FILE), &text).unwrap();
        let error = store.load().unwrap_err();
        assert!(error.to_string().contains("newer version"), "{error}");
        assert_eq!(fs::read_to_string(store.path(FILE)).unwrap(), text);
    }

    #[test]
    fn invalid_settings_are_not_saved() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let mut config = base();
        config.admin_addr = "0.0.0.0:8765".parse().unwrap();
        assert!(matches!(store.save(&config), Err(StoreError::Invalid(_))));
        assert!(!store.path(FILE).exists());
    }

    #[test]
    fn a_leftover_temp_file_does_not_matter() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path()).unwrap();
        let config = with_destination("あおぞら動画");
        store.save(&config).unwrap();
        // 書いている途中で落ちた、という状況。
        fs::write(store.path(TEMP), "{ half written").unwrap();
        assert_eq!(store.load().unwrap().unwrap().config, config);
        store.save(&config).unwrap();
        assert_eq!(store.load().unwrap().unwrap().config, config);
    }

    #[cfg(unix)]
    #[test]
    fn files_are_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("data")).unwrap();
        store.save(&ConfigFile::default()).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(store.dir()), 0o700);
        assert_eq!(mode(&store.path(FILE)), 0o600);
    }
}
