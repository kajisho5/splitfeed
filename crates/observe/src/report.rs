//! 配信レポート。
//!
//! 「1回の配信」は、最初の配信先へ送り始めてから、すべての配信先が止まるまで。
//! 心臓部が1秒ごとに出す「状態の写し」と出来事を読んで集計する（映像と音声を運ぶ処理には触らない）。
//! そのため、時間と量は1秒きざみ。入れるのは、配信先の表示名・数・時刻・起きたこと・印・録画の名前だけ。
//! キー、接続先のアドレス、コメントは入れない。

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use splitfeed_core::InputId;
use splitfeed_core::events::Event;
use splitfeed_core::snapshot::Snapshot;

/// 残しておくレポートの数。
pub const KEEP_REPORTS: usize = 30;
/// 1回の配信（と、録画1本）に付けられる印の数。
pub const MAX_MARKERS: usize = 500;
/// 1回の配信で控える「起きたこと」の数。超えた分は数だけ数える。
pub const MAX_HAPPENINGS: usize = 1000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// 始めた時刻から作る名前（数字だけ）。
    pub id: String,
    pub started_unix_ms: u64,
    pub ended_unix_ms: u64,
    pub destinations: Vec<DestinationReport>,
    pub happenings: Vec<Happening>,
    /// 多すぎて控えなかった「起きたこと」の数。
    pub happenings_dropped: u64,
    pub markers: Vec<Marker>,
    pub recordings: Vec<RecordingReport>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DestinationReport {
    pub name: String,
    pub input: InputId,
    /// 配信中だった時間の合計。
    pub live_ms: u64,
    pub sent_bytes: u64,
    /// 配信中だったあいだの平均（ビット毎秒）。
    pub average_bps: u64,
    /// 入り直した回数。
    pub reconnects: u64,
    /// 待ち行列を捨てた回数。
    pub overflows: u64,
    /// 終わったときの様子：`live`（最後まで送った）、`backoff`、`needs_attention` など。
    pub last_state: String,
    pub last_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HappeningKind {
    /// 送り始めた。
    Started,
    /// 切れた（このあと、自動で入り直す）。
    Dropped,
    /// 入り直した。
    Reconnected,
    /// 要確認になった（人が直すまで止まる）。
    Attention,
    /// 止めた。
    Stopped,
    InputLost,
    InputBack,
    InputEnded,
    RecordingStarted,
    RecordingStopped,
    RecordingFailed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Happening {
    pub at_unix_ms: u64,
    pub kind: HappeningKind,
    /// 配信先の表示名。
    pub destination: Option<String>,
    pub input: Option<InputId>,
    /// 理由の名前（`remote_closed` など）。
    pub reason: Option<String>,
}

/// 「ここ切り抜き」の印。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub at_unix_ms: u64,
    /// そのとき録っていた録画の、先頭からの時間。
    pub recordings: Vec<MarkerPosition>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MarkerPosition {
    pub input: InputId,
    pub file_name: String,
    pub position_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordingReport {
    pub input: InputId,
    pub file_name: String,
    pub bytes: u64,
    pub duration_ms: u64,
    /// 失敗して止まったときの理由。
    pub failure: Option<String>,
}

/// 一覧に出す分。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReportSummary {
    pub id: String,
    pub started_unix_ms: u64,
    pub ended_unix_ms: u64,
    pub destinations: usize,
    pub markers: usize,
    /// 切れた・要確認になった・録画が止まった、のどれかがあった。
    pub trouble: bool,
}

impl Report {
    pub fn summary(&self) -> ReportSummary {
        ReportSummary {
            id: self.id.clone(),
            started_unix_ms: self.started_unix_ms,
            ended_unix_ms: self.ended_unix_ms,
            destinations: self.destinations.len(),
            markers: self.markers.len(),
            trouble: self.happenings.iter().any(|happening| {
                matches!(
                    happening.kind,
                    HappeningKind::Dropped
                        | HappeningKind::Attention
                        | HappeningKind::RecordingFailed
                )
            }),
        }
    }
}

fn sending(state: &str) -> bool {
    !matches!(state, "disabled" | "idle" | "held" | "needs_key")
}

/// 数え続ける値の、前に見たときの控え。
#[derive(Default, Clone, Copy)]
struct Seen {
    sent_bytes: u64,
    reconnects: u64,
    overflows: u64,
}

struct Tally {
    report: DestinationReport,
    was_live: bool,
}

struct Live {
    started_unix_ms: u64,
    /// 配信先の ID ごと。並びは、初めて見た順。
    order: Vec<String>,
    tallies: HashMap<String, Tally>,
    happenings: Vec<Happening>,
    happenings_dropped: u64,
    markers: Vec<Marker>,
    recordings: Vec<RecordingReport>,
}

/// 印を付けられなかった理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkError {
    /// 配信もしていないし、録画もしていない。
    NothingToMark,
    TooMany,
}

/// 配信を見張って、終わったらレポートを作る。
#[derive(Default)]
pub struct Tracker {
    live: Option<Live>,
    last_seq: u64,
    last_at_unix_ms: u64,
    seen: HashMap<String, Seen>,
    names: HashMap<String, String>,
    /// 録画ごとの印の数。
    file_markers: HashMap<String, usize>,
}

impl Tracker {
    /// いま配信中なら、始めた時刻。
    pub fn started_unix_ms(&self) -> Option<u64> {
        self.live.as_ref().map(|live| live.started_unix_ms)
    }

    /// いまの配信に付けた印の数。
    pub fn markers(&self) -> usize {
        self.live.as_ref().map_or(0, |live| live.markers.len())
    }

    /// その録画に付けた印の数。
    pub fn file_markers(&self, file_name: &str) -> usize {
        self.file_markers.get(file_name).copied().unwrap_or(0)
    }

    /// 印を付ける。配信中なら配信に、録画中ならその録画にも付く。
    pub fn mark(&mut self, snapshot: &Snapshot) -> Result<Marker, MarkError> {
        let recordings: Vec<MarkerPosition> = snapshot
            .recordings
            .iter()
            .filter(|view| view.state == "recording")
            .map(|view| MarkerPosition {
                input: view.input,
                file_name: view.file_name.clone(),
                position_ms: view.position_ms,
            })
            .collect();
        if self.live.is_none() && recordings.is_empty() {
            return Err(MarkError::NothingToMark);
        }
        let full = self
            .live
            .as_ref()
            .is_some_and(|live| live.markers.len() >= MAX_MARKERS)
            || recordings
                .iter()
                .any(|position| self.file_markers(&position.file_name) >= MAX_MARKERS);
        if full {
            return Err(MarkError::TooMany);
        }
        let marker = Marker {
            at_unix_ms: snapshot.at_unix_ms,
            recordings,
        };
        for position in &marker.recordings {
            *self
                .file_markers
                .entry(position.file_name.clone())
                .or_insert(0) += 1;
        }
        if let Some(live) = &mut self.live {
            live.markers.push(marker.clone());
        }
        Ok(marker)
    }

    /// 見張りをやめる。配信中だったら、そこまでのレポートを返す。
    pub fn close(&mut self, at_unix_ms: u64) -> Option<Report> {
        self.live.take().map(|live| live.finish(at_unix_ms))
    }

    /// 新しい状態の写しと出来事を読む。`events` は古い順。配信が終わったら、そのレポートを返す。
    pub fn observe(&mut self, snapshot: &Snapshot, events: &[Event]) -> Option<Report> {
        let fresh: Vec<&Event> = events
            .iter()
            .filter(|event| event.seq > self.last_seq)
            .collect();
        if let Some(last) = events.last() {
            self.last_seq = self.last_seq.max(last.seq);
        }
        for view in &snapshot.destinations {
            self.names.insert(view.id.clone(), view.name.clone());
        }
        // 終わった録画の印の数は、もう要らない。
        self.file_markers.retain(|file, _| {
            snapshot
                .recordings
                .iter()
                .any(|view| &view.file_name == file)
        });

        let now_sending = snapshot.destinations.iter().any(|view| sending(view.state));
        if self.live.is_none() && now_sending {
            // この1秒のあいだに、つなぎ始めた時刻が出来事に残っていれば、それを始まりにする。
            let started = fresh
                .iter()
                .find(|event| event.code == "destination_state" && event.detail == "connecting")
                .map_or(snapshot.at_unix_ms, |event| event.at_unix_ms);
            self.live = Some(Live {
                started_unix_ms: started,
                order: Vec::new(),
                tallies: HashMap::new(),
                happenings: Vec::new(),
                happenings_dropped: 0,
                markers: Vec::new(),
                recordings: Vec::new(),
            });
        }

        // 初めて見るときは、前の時刻が無いので 0。
        let elapsed = if self.last_at_unix_ms == 0 {
            0
        } else {
            snapshot.at_unix_ms.saturating_sub(self.last_at_unix_ms)
        };
        if let Some(live) = &mut self.live {
            for event in &fresh {
                live.happen(event, &self.names);
            }
            for view in &snapshot.destinations {
                let before = self.seen.get(&view.id).copied().unwrap_or_default();
                // 配信先を置き換えると、数は 0 から数え直しになる。そのときは、いまの値をそのまま足す。
                let grown = |now: u64, before: u64| {
                    if now >= before { now - before } else { now }
                };
                let known = live.tallies.contains_key(&view.id);
                if !known && !sending(view.state) {
                    continue;
                }
                if !known {
                    live.order.push(view.id.clone());
                }
                let tally = live
                    .tallies
                    .entry(view.id.clone())
                    .or_insert_with(|| Tally {
                        report: DestinationReport {
                            name: view.name.clone(),
                            input: view.input,
                            live_ms: 0,
                            sent_bytes: 0,
                            average_bps: 0,
                            reconnects: 0,
                            overflows: 0,
                            last_state: view.state.to_owned(),
                            last_reason: None,
                        },
                        was_live: false,
                    });
                tally.report.name.clone_from(&view.name);
                tally.report.sent_bytes += grown(view.sent_bytes, before.sent_bytes);
                tally.report.reconnects += grown(view.reconnects, before.reconnects);
                tally.report.overflows += grown(view.overflow_count, before.overflows);
                if view.state == "live" {
                    tally.was_live = true;
                    tally.report.live_ms += elapsed;
                }
                if sending(view.state) && view.state != "stopping" {
                    view.state.clone_into(&mut tally.report.last_state);
                    tally.report.last_reason = view.reason.map(|reason| reason.as_str().to_owned());
                }
            }
            for view in &snapshot.recordings {
                let entry = RecordingReport {
                    input: view.input,
                    file_name: view.file_name.clone(),
                    bytes: view.written_bytes,
                    duration_ms: view.position_ms,
                    failure: view.reason.map(|reason| reason.as_str().to_owned()),
                };
                match live
                    .recordings
                    .iter_mut()
                    .find(|known| known.file_name == entry.file_name)
                {
                    Some(known) => *known = entry,
                    None => live.recordings.push(entry),
                }
            }
        }

        for view in &snapshot.destinations {
            self.seen.insert(
                view.id.clone(),
                Seen {
                    sent_bytes: view.sent_bytes,
                    reconnects: view.reconnects,
                    overflows: view.overflow_count,
                },
            );
        }
        self.seen
            .retain(|id, _| snapshot.destinations.iter().any(|view| &view.id == id));
        self.last_at_unix_ms = snapshot.at_unix_ms;

        if now_sending {
            return None;
        }
        let live = self.live.take()?;
        Some(live.finish(snapshot.at_unix_ms))
    }
}

impl Live {
    fn push(&mut self, happening: Happening) {
        if self.happenings.len() >= MAX_HAPPENINGS {
            self.happenings_dropped += 1;
        } else {
            self.happenings.push(happening);
        }
    }

    fn happen(&mut self, event: &Event, names: &HashMap<String, String>) {
        // 理由は、名前の部分だけを控える（細かい説明には、相手が返した文字が混じることがある）。
        let code = |detail: &str| {
            let name: String = detail
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || *c == '_')
                .collect();
            (!name.is_empty()).then_some(name)
        };
        let (kind, reason) = match event.code {
            "destination_state" => {
                let state = event.detail.split(' ').next().unwrap_or("");
                let reason = event
                    .detail
                    .split_once('(')
                    .and_then(|(_, rest)| code(rest));
                let tally = event
                    .destination
                    .as_ref()
                    .and_then(|id| self.tallies.get_mut(id));
                let again = tally.as_ref().is_some_and(|tally| tally.was_live);
                // 1秒ごとの写しのあいだに起きて消えた様子も、終わったときの様子として控える。
                if let Some(tally) = tally
                    && sending(state)
                    && state != "stopping"
                {
                    state.clone_into(&mut tally.report.last_state);
                    tally.report.last_reason.clone_from(&reason);
                }
                match state {
                    "live" if again => (HappeningKind::Reconnected, None),
                    "live" => (HappeningKind::Started, None),
                    "needs_attention" | "needs_resync" => (HappeningKind::Attention, reason),
                    "stopping" => (HappeningKind::Stopped, None),
                    _ => return,
                }
            }
            "destination_failed" | "destination_overloaded" => {
                (HappeningKind::Dropped, code(&event.detail))
            }
            "input_lost" => (HappeningKind::InputLost, code(&event.detail)),
            "input_started" => (HappeningKind::InputBack, None),
            "input_ended" => (HappeningKind::InputEnded, None),
            "recording_started" => (HappeningKind::RecordingStarted, None),
            "recording_stopped" => (HappeningKind::RecordingStopped, None),
            "recording_failed" => (HappeningKind::RecordingFailed, code(&event.detail)),
            _ => return,
        };
        if kind == HappeningKind::Started
            && let Some(tally) = event
                .destination
                .as_ref()
                .and_then(|id| self.tallies.get_mut(id))
        {
            // 次に配信中になったら「入り直した」と数える。
            tally.was_live = true;
        }
        self.push(Happening {
            at_unix_ms: event.at_unix_ms,
            kind,
            destination: event
                .destination
                .as_ref()
                .map(|id| names.get(id).cloned().unwrap_or_default()),
            input: event.input,
            reason,
        });
    }

    fn finish(mut self, ended_unix_ms: u64) -> Report {
        let destinations = self
            .order
            .iter()
            .filter_map(|id| self.tallies.remove(id))
            .map(|tally| {
                let mut report = tally.report;
                report.average_bps = if report.live_ms == 0 {
                    0
                } else {
                    (u128::from(report.sent_bytes) * 8000 / u128::from(report.live_ms)) as u64
                };
                report
            })
            .collect();
        Report {
            id: self.started_unix_ms.to_string(),
            started_unix_ms: self.started_unix_ms,
            ended_unix_ms: ended_unix_ms.max(self.started_unix_ms),
            destinations,
            happenings: self.happenings,
            happenings_dropped: self.happenings_dropped,
            markers: self.markers,
            recordings: self.recordings,
        }
    }
}

/// 録画の先頭からの時間を `時:分:秒` にする。
pub fn clock(position_ms: u64) -> String {
    let seconds = position_ms / 1000;
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

/// 録画と同じ名前の `.markers.txt` に、印を1行足す。
pub fn append_marker(dir: &Path, file_name: &str, position_ms: u64) -> io::Result<()> {
    let stem = file_name.strip_suffix(".flv").unwrap_or(file_name);
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(format!("{stem}.markers.txt")))?;
    writeln!(file, "{}", clock(position_ms))
}

/// レポートの置き場。1件1ファイルの JSON。
pub struct ReportStore {
    dir: PathBuf,
}

impl ReportStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// 置いてあるレポートの名前。新しい順。
    fn ids(&self) -> io::Result<Vec<String>> {
        let entries = match fs::read_dir(&self.dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut ids: Vec<(u64, String)> = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
                continue;
            };
            if let Ok(number) = id.parse::<u64>() {
                ids.push((number, id.to_owned()));
            }
        }
        ids.sort_unstable_by_key(|entry| std::cmp::Reverse(entry.0));
        Ok(ids.into_iter().map(|(_, id)| id).collect())
    }

    /// 保存して、古いものを消す。
    pub fn save(&self, report: &Report) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        let text = serde_json::to_string_pretty(report).map_err(io::Error::other)?;
        let temp = self.dir.join("report.tmp");
        fs::write(&temp, text)?;
        fs::rename(&temp, self.path(&report.id))?;
        for old in self.ids()?.into_iter().skip(KEEP_REPORTS) {
            fs::remove_file(self.path(&old))?;
        }
        Ok(())
    }

    /// 一覧。新しい順。読めないファイルは飛ばさず、失敗として返す。
    pub fn list(&self) -> io::Result<Vec<ReportSummary>> {
        let mut summaries = Vec::new();
        for id in self.ids()? {
            if let Some(report) = self.get(&id)? {
                summaries.push(report.summary());
            }
        }
        Ok(summaries)
    }

    /// 1件。無ければ `None`。名前が数字だけでなければ、探さない。
    pub fn get(&self, id: &str) -> io::Result<Option<Report>> {
        if id.is_empty() || id.len() > 20 || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Ok(None);
        }
        let text = match fs::read_to_string(self.path(id)) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        serde_json::from_str(&text)
            .map(Some)
            .map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{destination, event, recording, snapshot};
    use splitfeed_core::ReasonCode;

    const T0: u64 = 1_800_000_000_000;

    #[test]
    fn a_broadcast_becomes_one_report_with_counts_and_times() {
        let mut tracker = Tracker::default();
        // 準備中。入力は来ているが、送っていない。
        let mut a = destination("d-a", "あおぞら動画", "held");
        let mut b = destination("d-b", "みなと配信", "held");
        assert_eq!(tracker.observe(&snapshot(T0, &[&a, &b], &[]), &[]), None);
        assert_eq!(tracker.started_unix_ms(), None);

        // 始めた。
        a.state = "connecting";
        b.state = "connecting";
        let mut events = vec![
            event(1, T0 + 400, "destination_state", Some("d-a"), "connecting"),
            event(2, T0 + 400, "destination_state", Some("d-b"), "connecting"),
        ];
        assert_eq!(
            tracker.observe(&snapshot(T0 + 1000, &[&a, &b], &[]), &events),
            None
        );
        assert_eq!(tracker.started_unix_ms(), Some(T0 + 400));

        a.state = "live";
        b.state = "live";
        events.push(event(
            3,
            T0 + 1500,
            "destination_state",
            Some("d-a"),
            "live",
        ));
        events.push(event(
            4,
            T0 + 1600,
            "destination_state",
            Some("d-b"),
            "live",
        ));
        tracker.observe(&snapshot(T0 + 2000, &[&a, &b], &[]), &events);

        // 10秒送る。みなと配信は途中で切れて、入り直す。
        for second in 3..=12u64 {
            a.sent_bytes += 500_000;
            if second == 6 {
                b.state = "backoff";
                b.reconnects = 1;
                events.push(event(
                    5,
                    T0 + 5200,
                    "destination_failed",
                    Some("d-b"),
                    "remote_closed: the destination closed the connection",
                ));
                events.push(event(
                    6,
                    T0 + 5200,
                    "destination_state",
                    Some("d-b"),
                    "backoff",
                ));
            } else if second == 8 {
                b.state = "live";
                events.push(event(
                    7,
                    T0 + 7300,
                    "destination_state",
                    Some("d-b"),
                    "live",
                ));
            } else if b.state == "live" {
                b.sent_bytes += 250_000;
            }
            assert_eq!(
                tracker.observe(&snapshot(T0 + second * 1000, &[&a, &b], &[]), &events),
                None
            );
        }

        // 終えた。
        a.state = "held";
        b.state = "held";
        events.push(event(
            8,
            T0 + 12_300,
            "destination_state",
            Some("d-a"),
            "stopping",
        ));
        events.push(event(
            9,
            T0 + 12_300,
            "destination_state",
            Some("d-b"),
            "stopping",
        ));
        events.push(event(
            10,
            T0 + 12_400,
            "destination_state",
            Some("d-a"),
            "held",
        ));
        let report = tracker
            .observe(&snapshot(T0 + 13_000, &[&a, &b], &[]), &events)
            .expect("the broadcast ended");
        assert_eq!(tracker.started_unix_ms(), None);

        assert_eq!(report.id, (T0 + 400).to_string());
        assert_eq!(report.started_unix_ms, T0 + 400);
        assert_eq!(report.ended_unix_ms, T0 + 13_000);
        let [first, second] = &report.destinations[..] else {
            panic!("two destinations: {report:?}");
        };
        assert_eq!(first.name, "あおぞら動画");
        assert_eq!(first.live_ms, 11_000);
        assert_eq!(first.sent_bytes, 5_000_000);
        assert_eq!(first.average_bps, 5_000_000 * 8 * 1000 / 11_000);
        assert_eq!((first.reconnects, first.overflows), (0, 0));
        assert_eq!(first.last_state, "live");
        assert_eq!(second.name, "みなと配信");
        assert_eq!(second.live_ms, 9_000);
        assert_eq!(second.reconnects, 1);
        assert_eq!(second.sent_bytes, 250_000 * 7);

        let kinds: Vec<(HappeningKind, &str, u64)> = report
            .happenings
            .iter()
            .map(|h| {
                (
                    h.kind,
                    h.destination.as_deref().unwrap_or(""),
                    h.at_unix_ms - T0,
                )
            })
            .collect();
        assert_eq!(
            kinds,
            vec![
                (HappeningKind::Started, "あおぞら動画", 1500),
                (HappeningKind::Started, "みなと配信", 1600),
                (HappeningKind::Dropped, "みなと配信", 5200),
                (HappeningKind::Reconnected, "みなと配信", 7300),
                (HappeningKind::Stopped, "あおぞら動画", 12_300),
                (HappeningKind::Stopped, "みなと配信", 12_300),
            ]
        );
        assert_eq!(
            report.happenings[2].reason.as_deref(),
            Some("remote_closed")
        );
        assert!(report.summary().trouble);

        // 同じ出来事をもう一度渡しても、次の配信には混ざらない。
        assert_eq!(
            tracker.observe(&snapshot(T0 + 14_000, &[&a, &b], &[]), &events),
            None
        );
    }

    #[test]
    fn a_destination_left_in_trouble_is_reported_as_it_ended() {
        let mut tracker = Tracker::default();
        let mut a = destination("d-a", "ひかりライブ", "connecting");
        tracker.observe(&snapshot(T0, &[&a], &[]), &[]);
        a.state = "needs_attention";
        a.reason = Some(ReasonCode::AuthRejected);
        let events = [event(
            1,
            T0 + 500,
            "destination_state",
            Some("d-a"),
            "needs_attention (auth_rejected)",
        )];
        tracker.observe(&snapshot(T0 + 1000, &[&a], &[]), &events);
        a.state = "held";
        a.reason = None;
        let report = tracker
            .observe(&snapshot(T0 + 2000, &[&a], &[]), &events)
            .unwrap();
        assert_eq!(report.destinations[0].last_state, "needs_attention");
        assert_eq!(
            report.destinations[0].last_reason.as_deref(),
            Some("auth_rejected")
        );
        assert_eq!(report.destinations[0].live_ms, 0);
        assert_eq!(report.destinations[0].average_bps, 0);
        assert_eq!(report.happenings[0].kind, HappeningKind::Attention);
        assert_eq!(
            report.happenings[0].reason.as_deref(),
            Some("auth_rejected")
        );
    }

    /// 1秒ごとの写しのあいだに入り直して、すぐ止めた。終わったときの様子は「配信中」。
    #[test]
    fn a_reconnect_between_two_snapshots_still_counts() {
        let mut tracker = Tracker::default();
        let mut a = destination("d-a", "みなと配信", "live");
        tracker.observe(&snapshot(T0, &[&a], &[]), &[]);
        a.state = "backoff";
        let mut events = vec![event(
            1,
            T0 + 500,
            "destination_state",
            Some("d-a"),
            "backoff",
        )];
        tracker.observe(&snapshot(T0 + 1000, &[&a], &[]), &events);
        a.state = "held";
        events.push(event(
            2,
            T0 + 1200,
            "destination_state",
            Some("d-a"),
            "live",
        ));
        events.push(event(
            3,
            T0 + 1700,
            "destination_state",
            Some("d-a"),
            "stopping",
        ));
        events.push(event(
            4,
            T0 + 1800,
            "destination_state",
            Some("d-a"),
            "held",
        ));
        let report = tracker
            .observe(&snapshot(T0 + 2000, &[&a], &[]), &events)
            .unwrap();
        assert_eq!(report.destinations[0].last_state, "live");
        assert_eq!(report.destinations[0].last_reason, None);
    }

    #[test]
    fn markers_go_to_the_broadcast_and_to_the_recording() {
        let mut tracker = Tracker::default();
        let idle = destination("d-a", "あおぞら動画", "held");
        // 配信も録画もしていなければ、印は付かない。
        let quiet = snapshot(T0, &[&idle], &[]);
        tracker.observe(&quiet, &[]);
        assert_eq!(tracker.mark(&quiet), Err(MarkError::NothingToMark));

        // 録画だけ。
        let mut rec = recording(InputId::Landscape, "splitfeed-a.flv", "recording");
        rec.position_ms = 65_000;
        let only_recording = snapshot(T0 + 1000, &[&idle], &[&rec]);
        tracker.observe(&only_recording, &[]);
        let marker = tracker.mark(&only_recording).unwrap();
        assert_eq!(marker.recordings[0].position_ms, 65_000);
        assert_eq!(tracker.file_markers("splitfeed-a.flv"), 1);
        assert_eq!(tracker.markers(), 0);

        // 配信中で、録画もしている。
        let live = destination("d-a", "あおぞら動画", "live");
        rec.position_ms = 70_000;
        rec.written_bytes = 9_000_000;
        let both = snapshot(T0 + 2000, &[&live], &[&rec]);
        tracker.observe(&both, &[]);
        tracker.mark(&both).unwrap();
        assert_eq!(tracker.markers(), 1);
        assert_eq!(tracker.file_markers("splitfeed-a.flv"), 2);

        // 上限まで付けたら、その先は断る（この録画には、配信の前にも1つ付けてある）。
        for _ in 2..MAX_MARKERS {
            tracker.mark(&both).unwrap();
        }
        assert_eq!(tracker.mark(&both), Err(MarkError::TooMany));

        let report = tracker
            .observe(&snapshot(T0 + 3000, &[&idle], &[]), &[])
            .unwrap();
        assert_eq!(report.markers.len(), MAX_MARKERS - 1);
        assert_eq!(report.markers[0].recordings[0].file_name, "splitfeed-a.flv");
        assert_eq!(
            report.recordings,
            vec![RecordingReport {
                input: InputId::Landscape,
                file_name: "splitfeed-a.flv".to_owned(),
                bytes: 9_000_000,
                duration_ms: 70_000,
                failure: None,
            }]
        );
        // 録画が終わったら、その録画の印の数は忘れる。
        assert_eq!(tracker.file_markers("splitfeed-a.flv"), 0);
    }

    #[test]
    fn the_marker_file_sits_next_to_the_recording() {
        let dir = tempfile::tempdir().unwrap();
        append_marker(
            dir.path(),
            "splitfeed-20260102-030405-landscape.flv",
            65_900,
        )
        .unwrap();
        append_marker(
            dir.path(),
            "splitfeed-20260102-030405-landscape.flv",
            3_723_000,
        )
        .unwrap();
        let text = fs::read_to_string(
            dir.path()
                .join("splitfeed-20260102-030405-landscape.markers.txt"),
        )
        .unwrap();
        assert_eq!(text, "00:01:05\n01:02:03\n");
    }

    fn report(started: u64) -> Report {
        Report {
            id: started.to_string(),
            started_unix_ms: started,
            ended_unix_ms: started + 60_000,
            destinations: Vec::new(),
            happenings: Vec::new(),
            happenings_dropped: 0,
            markers: Vec::new(),
            recordings: Vec::new(),
        }
    }

    #[test]
    fn the_store_keeps_the_latest_thirty() {
        let dir = tempfile::tempdir().unwrap();
        let store = ReportStore::new(dir.path().join("reports"));
        assert!(store.list().unwrap().is_empty());
        for index in 0..KEEP_REPORTS as u64 {
            store.save(&report(T0 + index * 100_000)).unwrap();
        }
        assert_eq!(store.list().unwrap().len(), KEEP_REPORTS);
        assert!(store.get(&T0.to_string()).unwrap().is_some());

        // 31件目で、いちばん古いものが消える。
        store.save(&report(T0 + 9_900_000)).unwrap();
        let list = store.list().unwrap();
        assert_eq!(list.len(), KEEP_REPORTS);
        assert_eq!(list[0].started_unix_ms, T0 + 9_900_000, "newest first");
        assert_eq!(store.get(&T0.to_string()).unwrap(), None);
        assert_eq!(
            store.get(&(T0 + 100_000).to_string()).unwrap(),
            Some(report(T0 + 100_000))
        );

        // 名前が数字でなければ、探しに行かない。
        assert_eq!(store.get("../config").unwrap(), None);
        assert_eq!(store.get("").unwrap(), None);
    }

    #[test]
    fn a_report_never_carries_secrets_or_addresses() {
        let mut tracker = Tracker::default();
        let mut a = destination("d-a", "こもれびショート", "connecting");
        tracker.observe(&snapshot(T0, &[&a], &[]), &[]);
        // 相手が返した説明に、アドレスやキーらしい文字が混じっていたとする。
        let events = [event(
            1,
            T0 + 100,
            "destination_failed",
            Some("d-a"),
            "connect_failed: 203.0.113.9:1935 refused live_abc123",
        )];
        a.state = "backoff";
        tracker.observe(&snapshot(T0 + 1000, &[&a], &[]), &events);
        a.state = "held";
        let report = tracker
            .observe(&snapshot(T0 + 2000, &[&a], &[]), &events)
            .unwrap();
        let text = serde_json::to_string(&report).unwrap();
        assert!(!text.contains("203.0.113.9"), "{text}");
        assert!(!text.contains("live_abc123"), "{text}");
        assert!(text.contains("connect_failed"));
    }
}
