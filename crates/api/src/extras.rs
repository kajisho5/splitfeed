//! 録画、「ここ切り抜き」の印、配信レポート、回線チェック、通知。
//!
//! 心臓部の送受信には触らない。心臓部が1秒ごとに出す「状態の写し」と出来事を読み、
//! 録画の開始と停止だけを命令として送る。

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use splitfeed_config::{NotifySettings, StartMode};
use splitfeed_core::probe::{Probe, probe};
use splitfeed_core::record::DiskSpace;
use splitfeed_core::{Command, InputId, Scheme, Snapshot};
use splitfeed_observe::alerts::{self, Alert, AlertKind, Shape, Toggles};
use splitfeed_observe::disk::SystemDisk;
use splitfeed_observe::report::{self, MarkError, Marker, Report, ReportSummary};
use time::OffsetDateTime;
use time::macros::format_description;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::service::{ApiError, ErrorKind, Service};

/// 回線チェックで、配信先1件にかけてよい時間。
pub const LINE_CHECK_LIMIT: Duration = Duration::from_secs(10);
/// 回線チェックを押し直せるまでの間。
pub const LINE_CHECK_EVERY: Duration = Duration::from_secs(10);

/// PC の通知を出す道具。本体が用意する。
pub trait Notifier: Send + Sync {
    /// 通知を出す。出せなかったら、理由（秘密を含まない短い文）を返す。
    fn notify(&self, alert: &Alert) -> Result<(), String>;
}

/// フォルダを、このPCのファイルの一覧（エクスプローラー、Finder）で開く道具。本体が用意する。
pub trait FolderOpener: Send + Sync {
    /// 開く。開けなかったら、理由（秘密を含まない短い文）を返す。
    fn open(&self, dir: &Path) -> Result<(), String>;
}

/// いまの配信と、付けた印。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionView {
    /// 配信中なら、最初の配信先へ送り始めた時刻。
    pub started_unix_ms: Option<u64>,
    /// いまの配信に付けた印の数。
    pub markers: usize,
    /// 録画ごとの、付けた印の数。
    pub recording_markers: Vec<RecordingMarkers>,
    /// この起動のあいだに、最後に保存したレポートの名前。画面が、新しいレポートに気づくのに使う。
    pub last_report: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecordingMarkers {
    pub input: InputId,
    pub markers: usize,
}

/// 画面へ返す設定。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SettingsView {
    pub start_mode: StartMode,
    pub recording: RecordingView,
    pub notify: NotifySettings,
    /// このPC・この起動の仕方で、PC の通知を出せるか。
    pub notify_available: bool,
    /// 録画のフォルダを、このPCのファイルの一覧で開けるか。
    pub can_open_folder: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecordingView {
    /// いま使う置き場所。
    pub dir: String,
    /// 置き場所を決めていない（初めの場所を使っている）。
    pub dir_is_default: bool,
    pub with_broadcast: bool,
    /// 置き場所の空き。分からないときは無い。
    pub free_bytes: Option<u64>,
    /// 空きがこれを切ったら、録画を止める。
    pub min_free_bytes: u64,
}

/// 画面から受け取る録画の設定。
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordingInput {
    /// 置くフォルダ。空なら、初めの場所に戻す。
    pub dir: String,
    pub with_broadcast: bool,
}

/// 回線チェックの、配信先1件ぶんの結果。接続先のアドレスは入らない。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LineResult {
    pub id: String,
    #[serde(flatten)]
    pub probe: Probe,
}

fn sending(state: &str) -> bool {
    !matches!(state, "disabled" | "idle" | "held" | "needs_key")
}

/// そのフォルダに書けるかを、小さなファイルを作って確かめる。
fn writable(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(format!(".splitfeed-write-test-{}", std::process::id()));
    std::fs::write(&probe, b"")?;
    std::fs::remove_file(&probe)
}

impl Service {
    pub(crate) fn session(&self, snapshot: &Snapshot) -> SessionView {
        let tracker = self.tracker.lock().expect("tracker lock");
        SessionView {
            started_unix_ms: tracker.started_unix_ms(),
            markers: tracker.markers(),
            recording_markers: snapshot
                .recordings
                .iter()
                .map(|view| RecordingMarkers {
                    input: view.input,
                    markers: tracker.file_markers(&view.file_name),
                })
                .collect(),
            last_report: self.last_report.lock().expect("report lock").clone(),
        }
    }

    /// 常駐アイコンの形の受け口。
    pub fn shape(&self) -> watch::Receiver<Shape> {
        self.shape.subscribe()
    }

    /// いま録画を置くフォルダ。
    fn recording_dir(&self) -> PathBuf {
        let config = self.config();
        if config.recording.dir.is_empty() {
            self.around.default_recording_dir.clone()
        } else {
            PathBuf::from(&config.recording.dir)
        }
    }

    fn start_recording_of(&self, input: InputId, dir: &Path) -> Result<(), ApiError> {
        let format = format_description!("[year][month][day]-[hour][minute][second]");
        let stamp = OffsetDateTime::now_utc()
            .to_offset(self.around.utc_offset)
            .format(format)
            .map_err(|_| ApiError::plain(ErrorKind::Internal, "internal"))?;
        Ok(self.relay.send(Command::StartRecording {
            input,
            dir: dir.to_owned(),
            file_name: format!("splitfeed-{stamp}-{}.flv", input.as_str()),
        })?)
    }

    /// 録画を始める。届いている入力のうち、まだ録っていないものすべて。
    pub fn start_recording(&self) -> Result<(), ApiError> {
        let snapshot = self.relay.snapshot_now();
        let inputs: Vec<InputId> = snapshot
            .inputs
            .iter()
            .filter(|input| input.state != "idle")
            .map(|input| input.id)
            .filter(|id| {
                !snapshot
                    .recordings
                    .iter()
                    .any(|view| view.input == *id && view.state != "failed")
            })
            .collect();
        if inputs.is_empty() {
            return Err(ApiError::plain(ErrorKind::Conflict, "nothing_to_record"));
        }
        let dir = self.recording_dir();
        for input in inputs {
            self.start_recording_of(input, &dir)?;
        }
        Ok(())
    }

    /// 録画を止める。失敗して止まっていた録画の知らせも片づける。
    pub fn stop_recording(&self) -> Result<(), ApiError> {
        for input in InputId::ALL {
            self.relay.send(Command::StopRecording(input))?;
        }
        Ok(())
    }

    /// 入力1つぶんの録画を止める（止まった録画の知らせを片づけるのにも使う）。
    pub fn stop_recording_of(&self, input: InputId) -> Result<(), ApiError> {
        Ok(self.relay.send(Command::StopRecording(input))?)
    }

    /// 「ここ切り抜き」。いまの時刻を控える。録画中なら、録画の先頭からの時間もファイルに書く。
    pub fn mark(&self) -> Result<Marker, ApiError> {
        let snapshot = self.relay.snapshot_now();
        let marker = self
            .tracker
            .lock()
            .expect("tracker lock")
            .mark(&snapshot)
            .map_err(|error| match error {
                MarkError::NothingToMark => ApiError::plain(ErrorKind::Conflict, "nothing_to_mark"),
                MarkError::TooMany => ApiError::plain(ErrorKind::Conflict, "too_many_markers"),
            })?;
        for position in &marker.recordings {
            let Some(view) = snapshot
                .recordings
                .iter()
                .find(|view| view.file_name == position.file_name)
            else {
                continue;
            };
            if let Err(error) = report::append_marker(
                Path::new(&view.dir),
                &position.file_name,
                position.position_ms,
            ) {
                // 印はレポートには残っている。ファイルに書けなかったことを、画面と診断に知らせる。
                self.relay
                    .note("marker_file_failed", error.kind().to_string());
                return Err(ApiError::plain(ErrorKind::Internal, "marker_file_failed"));
            }
        }
        Ok(marker)
    }

    pub fn reports(&self) -> Result<Vec<ReportSummary>, ApiError> {
        self.reports
            .list()
            .map_err(|_| ApiError::plain(ErrorKind::Internal, "report_unreadable"))
    }

    pub fn report(&self, id: &str) -> Result<Report, ApiError> {
        self.reports
            .get(id)
            .map_err(|_| ApiError::plain(ErrorKind::Internal, "report_unreadable"))?
            .ok_or_else(|| ApiError::plain(ErrorKind::NotFound, "report_not_found"))
    }

    pub fn settings(&self) -> SettingsView {
        let dir = self.recording_dir();
        let config = self.config();
        SettingsView {
            start_mode: config.start_mode,
            recording: RecordingView {
                dir: dir.display().to_string(),
                dir_is_default: config.recording.dir.is_empty(),
                with_broadcast: config.recording.with_broadcast,
                free_bytes: SystemDisk.free_bytes(&dir),
                min_free_bytes: config.limits.to_limits().recording_min_free_bytes,
            },
            notify: config.notify,
            notify_available: self.around.notifier.is_some(),
            can_open_folder: self.around.opener.is_some(),
        }
    }

    /// 録画の設定を変える。置き場所は、その場で書けるかを確かめてから保存する。
    pub fn update_recording(&self, input: &RecordingInput) -> Result<SettingsView, ApiError> {
        let dir = input.dir.trim();
        let mut next = self.config().clone();
        // 初めの場所と同じなら、「決めていない」に戻す（アプリの置き場が変わっても付いていく）。
        next.recording.dir = if Path::new(dir) == self.around.default_recording_dir {
            String::new()
        } else {
            dir.to_owned()
        };
        next.recording.with_broadcast = input.with_broadcast;
        next.recording
            .validate()
            .map_err(|_| ApiError::invalid("dir", "dir_not_absolute"))?;
        let target = if next.recording.dir.is_empty() {
            self.around.default_recording_dir.clone()
        } else {
            PathBuf::from(&next.recording.dir)
        };
        writable(&target).map_err(|_| ApiError::invalid("dir", "dir_not_writable"))?;
        let mut config = self.config();
        // 確かめているあいだに変わったほかの設定を、古い内容で上書きしない。
        let mut merged = config.clone();
        merged.recording = next.recording;
        self.save(&merged)?;
        *config = merged;
        drop(config);
        Ok(self.settings())
    }

    pub fn update_notify(&self, input: NotifySettings) -> Result<SettingsView, ApiError> {
        let mut config = self.config();
        let mut next = config.clone();
        next.notify = input;
        self.save(&next)?;
        *config = next;
        drop(config);
        Ok(self.settings())
    }

    /// 録画のフォルダを、このPCのファイルの一覧で開く。
    pub fn open_recording_folder(&self) -> Result<(), ApiError> {
        let Some(opener) = &self.around.opener else {
            return Err(ApiError::plain(ErrorKind::Conflict, "open_unavailable"));
        };
        let dir = self.recording_dir();
        // まだ1度も録っていなければ、フォルダが無い。開けるように作っておく。
        std::fs::create_dir_all(&dir)
            .map_err(|_| ApiError::plain(ErrorKind::Internal, "open_failed"))?;
        opener.open(&dir).map_err(|reason| {
            self.relay.note("open_failed", reason);
            ApiError::plain(ErrorKind::Internal, "open_failed")
        })
    }

    /// ためしの通知を出す。
    pub fn test_notification(&self) -> Result<(), ApiError> {
        let Some(notifier) = &self.around.notifier else {
            return Err(ApiError::plain(ErrorKind::Conflict, "notify_unavailable"));
        };
        notifier
            .notify(&Alert {
                kind: AlertKind::Test,
                name: String::new(),
                input: None,
            })
            .map_err(|reason| {
                self.relay.note("notify_failed", reason);
                ApiError::plain(ErrorKind::Internal, "notify_failed")
            })
    }

    /// 回線チェック。送る対象の配信先へ、挨拶までつないで切る。キーは送らない。
    pub async fn line_check(&self) -> Result<Vec<LineResult>, ApiError> {
        let targets: Vec<(String, Scheme, String, u16)> = {
            let config = self.config();
            config
                .destinations
                .iter()
                .filter(|entry| entry.enabled && config.in_active_set(&entry.id))
                .map(|entry| {
                    (
                        entry.id.clone(),
                        entry.scheme,
                        entry.host.clone(),
                        entry.port,
                    )
                })
                .collect()
        };
        if targets.is_empty() {
            return Err(ApiError::plain(ErrorKind::Conflict, "nothing_to_check"));
        }
        if self.broadcasting() {
            // 配信中に、同じ配信先へもう1本つなぎに行かない。
            return Err(ApiError::plain(ErrorKind::Conflict, "broadcast_active"));
        }
        {
            let mut last = self.last_line_check.lock().expect("line check lock");
            if last.is_some_and(|at| at.elapsed() < LINE_CHECK_EVERY) {
                return Err(ApiError::plain(ErrorKind::Conflict, "line_check_too_soon"));
            }
            *last = Some(Instant::now());
        }
        let probes = targets.into_iter().map(|(id, scheme, host, port)| {
            let tls = Arc::clone(&self.around.tls);
            tokio::spawn(async move {
                LineResult {
                    id,
                    probe: probe(&tls, scheme, &host, port, LINE_CHECK_LIMIT).await,
                }
            })
        });
        let mut results = Vec::new();
        for task in probes.collect::<Vec<_>>() {
            results.push(
                task.await
                    .map_err(|_| ApiError::plain(ErrorKind::Internal, "internal"))?,
            );
        }
        Ok(results)
    }

    /// 配信を見張り続ける：レポートを作って保存し、知らせを出し、常駐アイコンの形を決め、
    /// 「配信を始めたら、録画も始める」を行う。止める合図が来るまで戻らない。
    pub async fn watch_broadcast(self: Arc<Self>, cancel: CancellationToken) {
        let mut snapshots = self.relay.snapshot();
        // 入力ごとに、前に見たとき配信先へ送っていたか。
        let mut was_sending = [false; 2];
        loop {
            let snapshot = Arc::clone(&snapshots.borrow_and_update());
            self.observe(&snapshot, &mut was_sending).await;
            tokio::select! {
                () = cancel.cancelled() => break,
                changed = snapshots.changed() => {
                    if changed.is_err() {
                        break;
                    }
                }
            }
        }
        // アプリを閉じるときに配信中だったら、そこまでをレポートにする。
        let snapshot = self.relay.snapshot_now();
        let closing = self
            .tracker
            .lock()
            .expect("tracker lock")
            .close(snapshot.at_unix_ms);
        if let Some(report) = closing {
            self.keep(report).await;
        }
    }

    async fn keep(self: &Arc<Self>, report: Report) {
        let service = Arc::clone(self);
        let id = report.id.clone();
        let saved = tokio::task::spawn_blocking(move || {
            service.reports.save(&report).map_err(|e| e.kind())
        })
        .await;
        match saved {
            Ok(Ok(())) => *self.last_report.lock().expect("report lock") = Some(id),
            Ok(Err(kind)) => self.relay.note("report_save_failed", kind.to_string()),
            Err(error) => self.relay.note("report_save_failed", error.to_string()),
        }
    }

    async fn observe(self: &Arc<Self>, snapshot: &Snapshot, was_sending: &mut [bool; 2]) {
        let events = self.relay.events();
        let finished = self
            .tracker
            .lock()
            .expect("tracker lock")
            .observe(snapshot, &events);
        if let Some(report) = finished {
            self.keep(report).await;
        }

        let (notify, with_broadcast) = {
            let config = self.config();
            (config.notify, config.recording.with_broadcast)
        };
        let alerts = self.alerter.lock().expect("alerter lock").observe(
            snapshot,
            &events,
            Toggles {
                destination: notify.destination,
                input: notify.input,
                recording: notify.recording,
            },
        );
        if let Some(notifier) = &self.around.notifier {
            for alert in alerts {
                let notifier = Arc::clone(notifier);
                // OS に頼むので、ほかの仕事を待たせない場所で行う。
                let shown = tokio::task::spawn_blocking(move || notifier.notify(&alert)).await;
                match shown {
                    Ok(Ok(())) => {}
                    // 出せなかったことは、診断の一覧と記録に残す。常駐アイコンの形は変わる。
                    Ok(Err(reason)) => self.relay.note("notify_failed", reason),
                    Err(error) => self.relay.note("notify_failed", error.to_string()),
                }
            }
        }
        let shape = alerts::shape(snapshot);
        self.shape.send_if_modified(|current| {
            let changed = *current != shape;
            *current = shape;
            changed
        });

        // 配信を始めたら、録画も始める。送り始めた入力だけ。
        for input in InputId::ALL {
            let now = snapshot
                .destinations
                .iter()
                .any(|view| view.input == input && sending(view.state));
            let began = now && !was_sending[input.index()];
            was_sending[input.index()] = now;
            let recording = snapshot.recordings.iter().any(|view| view.input == input);
            if began && with_broadcast && !recording {
                let dir = self.recording_dir();
                if let Err(error) = self.start_recording_of(input, &dir) {
                    self.relay.note("recording_start_failed", error.code);
                }
            }
        }
    }
}
