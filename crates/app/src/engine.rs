//! 中継の心臓部と管理画面の窓口を起動し、止める。
//!
//! 2つは別々の実行環境で動かす。管理画面が重くなっても、映像と音声の送受信は待たされない。

use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use splitfeed_api::auth::BOOTSTRAP_TTL;
use splitfeed_api::{
    AppState, Around, Auth, BootError, Loaded, Notice, Notifier, Service, boot, canary,
};
use splitfeed_config::secrets::{SecretStore, platform_store};
use splitfeed_config::{MemorySecrets, SecretError, Store, StoreError};
use splitfeed_core::{Command, CommandError, ConfigError, Relay};
use splitfeed_observe::alerts::Shape;
use splitfeed_observe::{LogConfig, LogWriter, recorder};
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::runtime::{Builder, Runtime};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::assets::Embedded;
use crate::handoff;

/// 窓口を止めるときに、開いている接続を待つ時間。
const API_STOP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Error)]
pub enum StartError {
    #[error("the data folder could not be prepared: {0}")]
    DataDir(#[source] StoreError),
    #[error("the key store could not be opened: {0}")]
    Secrets(#[source] SecretError),
    #[error("the settings could not be loaded: {0}")]
    Boot(#[source] BootError),
    #[error("the runtime could not be started: {0}")]
    Runtime(#[source] io::Error),
    #[error("the relay could not be started: {0}")]
    Relay(#[source] ConfigError),
    #[error("the relay did not accept the start command: {0}")]
    Command(#[source] CommandError),
    #[error("the dashboard port {addr} could not be opened: {source}")]
    AdminPort {
        addr: SocketAddr,
        #[source]
        source: io::Error,
    },
}

impl StartError {
    /// 利用者に見せる説明（日本語と英語）。キーやアドレスの中身は入らない。
    pub fn explain(&self) -> (String, String) {
        match self {
            StartError::AdminPort { addr, .. } => (
                format!(
                    "管理画面のポート {} を開けませんでした。SPLITFEED がすでに起動しているか、ほかのアプリがこのポートを使っています。",
                    addr.port()
                ),
                format!(
                    "The dashboard port {} could not be opened. SPLITFEED may already be running, or another app is using the port.",
                    addr.port()
                ),
            ),
            StartError::Boot(BootError::Store(_)) => (
                "設定ファイルを読めませんでした。設定ファイルとバックアップの両方が壊れています。上書きはしていません。".to_owned(),
                "The settings file could not be read. Both the file and its backup are damaged. Nothing was overwritten.".to_owned(),
            ),
            StartError::Secrets(_) | StartError::Boot(BootError::Secrets(_)) => (
                "キーの保存場所を開けませんでした。".to_owned(),
                "The key store could not be opened.".to_owned(),
            ),
            StartError::DataDir(_) => (
                "データの置き場を用意できませんでした。".to_owned(),
                "The data folder could not be prepared.".to_owned(),
            ),
            StartError::Boot(BootError::Config(_)) | StartError::Relay(_) => (
                "設定の内容が正しくないため、起動できませんでした。".to_owned(),
                "The settings are not valid, so the app could not start.".to_owned(),
            ),
            StartError::Runtime(_) | StartError::Command(_) => (
                "起動の途中で失敗しました。".to_owned(),
                "The app failed while starting.".to_owned(),
            ),
        }
    }
}

/// このPCが信頼する認証局を読む。読めた数も返す。
fn trusted_roots() -> (rustls::RootCertStore, usize) {
    let loaded = rustls_native_certs::load_native_certs();
    let mut roots = rustls::RootCertStore::empty();
    let (added, _ignored) = roots.add_parsable_certificates(loaded.certs);
    (roots, added)
}

/// 起動のときに、外から決めること。
pub struct Options {
    /// このPCの時刻と世界標準時の差（録画のファイル名に使う）。
    pub utc_offset: time::UtcOffset,
    /// PC の通知を出す道具。出せない環境では無い。
    pub notifier: Option<Arc<dyn Notifier>>,
    /// フォルダを開く道具。開けない環境では無い。
    pub opener: Option<Arc<dyn splitfeed_api::FolderOpener>>,
}

pub struct Engine {
    core: Runtime,
    api: Runtime,
    relay: Arc<Relay>,
    auth: Arc<Auth>,
    cancel: CancellationToken,
    server: JoinHandle<io::Result<()>>,
    /// 記録を書く仕事。記録ファイルを用意できなかったときは無い。
    recording: Option<JoinHandle<()>>,
    /// 配信を見張る仕事（レポート、知らせ、常駐アイコンの形）。
    watching: JoinHandle<()>,
    /// 常駐アイコンの形。常駐アイコンを出さないOSでは、だれも読まない。
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    shape: tokio::sync::watch::Receiver<Shape>,
    admin: SocketAddr,
    ingest: SocketAddr,
    data_dir: PathBuf,
}

impl Engine {
    /// 設定を読み、中継の受付を始め、管理画面を出す。
    pub fn start(data_dir: &Path, options: Options) -> Result<Engine, StartError> {
        let store = Store::open(data_dir).map_err(StartError::DataDir)?;
        // 前回の受け渡しファイルが残っていたら消す（コードはもう無効だが、置いておく理由がない）。
        // 消せなくても起動は続ける。次に開くときに、同じ失敗がはっきり出る。
        let _ = handoff::remove(data_dir);

        let secrets: Box<dyn SecretStore> = match platform_store(data_dir) {
            Ok(Some(store)) => store,
            Ok(None) => Box::new(MemorySecrets::default()),
            Err(error) => return Err(StartError::Secrets(error)),
        };

        let (roots, trusted) = trusted_roots();
        let tls = splitfeed_core::tls::client_config(roots);
        let mut started =
            boot(&store, secrets.as_ref(), Arc::clone(&tls)).map_err(StartError::Boot)?;
        if trusted == 0 {
            started.notices.push(Notice::NoTrustedRoots);
        }
        // 記録ファイル。用意できなくても中継は始める（画面に知らせる）。
        let log = match LogWriter::open(LogConfig::new(data_dir.join("logs"))) {
            Ok(writer) => Some(writer),
            Err(error) => {
                eprintln!("splitfeed: the log folder could not be prepared: {error}");
                started.notices.push(Notice::LogUnavailable);
                None
            }
        };
        let admin = started.config.admin_addr;
        let ingest = started.relay_config.ingest_addr;

        let core = Builder::new_multi_thread()
            .thread_name("splitfeed-relay")
            .enable_all()
            .build()
            .map_err(StartError::Runtime)?;
        let api = Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("splitfeed-dashboard")
            .enable_all()
            .build()
            .map_err(StartError::Runtime)?;

        // 管理画面のポートを先に開く。開けないなら、中継を始める前にやめる。
        let listener =
            api.block_on(TcpListener::bind(admin))
                .map_err(|source| StartError::AdminPort {
                    addr: admin,
                    source,
                })?;

        let relay = {
            let _inside = core.enter();
            Relay::start(started.relay_config, started.destinations).map_err(StartError::Relay)?
        };
        relay
            .send(Command::StartRelay)
            .map_err(StartError::Command)?;
        let relay = Arc::new(relay);

        let (usage, process) = tokio::sync::watch::channel(None);
        let service = Arc::new(Service::new(
            Arc::clone(&relay),
            store,
            secrets,
            Loaded {
                config: started.config,
                keyless: started.keyless,
                notices: started.notices,
            },
            canary::default_path(),
            process,
            Around {
                tls,
                reports_dir: data_dir.join("reports"),
                default_recording_dir: crate::paths::default_recording_dir(data_dir),
                utc_offset: options.utc_offset,
                notifier: options.notifier,
                opener: options.opener,
            },
        ));
        let shape = service.shape();
        let auth = Arc::new(Auth::default());
        let cancel = CancellationToken::new();
        let used_dir = data_dir.to_owned();
        let state = AppState {
            service: Arc::clone(&service),
            auth: Arc::clone(&auth),
            assets: Arc::new(Embedded),
            port: admin.port(),
            shutdown: cancel.clone(),
            on_session_opened: Arc::new(move || {
                // コードは使われて無効になった。ファイルを消せなくても、害はない。
                let _ = handoff::remove(&used_dir);
            }),
        };
        api.spawn(Arc::clone(&service).watch_pc_check(cancel.clone()));
        let watching = api.spawn(service.watch_broadcast(cancel.clone()));
        let recording = log.map(|writer| {
            api.spawn(recorder::run(
                Arc::clone(&relay),
                writer,
                env!("CARGO_PKG_VERSION"),
                usage,
                cancel.clone(),
            ))
        });
        let server = api.spawn(splitfeed_api::serve(listener, state, cancel.clone()));

        Ok(Engine {
            core,
            api,
            relay,
            auth,
            cancel,
            server,
            recording,
            watching,
            shape,
            admin,
            ingest,
            data_dir: data_dir.to_owned(),
        })
    }

    pub fn admin(&self) -> SocketAddr {
        self.admin
    }

    pub fn ingest(&self) -> SocketAddr {
        self.ingest
    }

    /// 常駐アイコンの形が変わるたびに `on_change` を呼ぶ。止めるまで続く。
    #[cfg(any(windows, target_os = "macos"))]
    pub fn follow_shape(&self, on_change: impl Fn(Shape) + Send + 'static) {
        let mut shape = self.shape.clone();
        let cancel = self.cancel.clone();
        self.api.spawn(async move {
            loop {
                on_change(*shape.borrow_and_update());
                tokio::select! {
                    () = cancel.cancelled() => return,
                    changed = shape.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                }
            }
        });
    }

    /// 管理画面を開くためのファイルを書き、その場所を返す。
    /// 使われなかったときは、コードの期限が来たら消す。
    pub fn prepare_dashboard(&self) -> io::Result<PathBuf> {
        let code = self.auth.issue_bootstrap();
        let path = handoff::write(&self.data_dir, self.admin, &code)?;
        let dir = self.data_dir.clone();
        let cancel = self.cancel.clone();
        let written = std::fs::metadata(&path)?.modified()?;
        self.api.spawn(async move {
            tokio::select! {
                () = tokio::time::sleep(BOOTSTRAP_TTL) => {}
                () = cancel.cancelled() => {}
            }
            // その後に開き直されていたら、新しいファイルには触らない。
            let same = std::fs::metadata(handoff::path_in(&dir))
                .and_then(|meta| meta.modified())
                .is_ok_and(|modified| modified == written);
            if same {
                let _ = handoff::remove(&dir);
            }
        });
        Ok(path)
    }

    /// 止める。管理画面を閉じてから、中継の残りを送り切って閉じる。
    pub fn shutdown(self) {
        self.cancel.cancel();
        // 窓口が止まるのを待つ。失敗していたら知らせる（中継を止める手順は続ける）。
        match self.api.block_on(self.server) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => eprintln!("splitfeed: the dashboard server failed: {error}"),
            Err(error) => eprintln!("splitfeed: the dashboard server stopped abnormally: {error}"),
        }
        // 配信中だったら、そこまでのレポートを書き終えるのを待つ。
        if let Err(error) = self.api.block_on(self.watching) {
            eprintln!("splitfeed: the broadcast watcher stopped abnormally: {error}");
        }
        // 記録の最後の行（止まったこと）を書き終えるのを待つ。
        if let Some(recording) = self.recording
            && let Err(error) = self.api.block_on(recording)
        {
            eprintln!("splitfeed: the log writer stopped abnormally: {error}");
        }
        self.api.shutdown_timeout(API_STOP_TIMEOUT);
        let _ = handoff::remove(&self.data_dir);

        // 窓口が持っていた分はもう手放されている。残っていたら、手順の誤り。
        match Arc::try_unwrap(self.relay) {
            Ok(relay) => self.core.block_on(relay.shutdown()),
            Err(_) => {
                eprintln!("splitfeed: the relay is still in use; closing without draining");
            }
        }
    }
}
