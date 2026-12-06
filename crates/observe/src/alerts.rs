//! 落ちたときに何を知らせるかの判断。
//!
//! 心臓部の出来事と状態の写しを読んで、知らせるべきことを選ぶだけ。実際に通知を出すのは本体。
//! 知らせの中身は、配信先の表示名と起きたことだけ。キーとアドレスは入らない。

use std::collections::HashMap;

use serde::Serialize;
use splitfeed_core::InputId;
use splitfeed_core::events::Event;
use splitfeed_core::snapshot::Snapshot;

/// 同じ知らせを繰り返さない間隔。
pub const REPEAT_AFTER_MS: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    /// 配信先が切れた（入り直しを待っている）。
    DestinationDropped,
    /// 配信先が要確認になった（人が直すまで止まっている）。
    DestinationAttention,
    /// OBS からの入力が切れた。
    InputLost,
    /// 録画が止まった。
    RecordingStopped,
    /// ためしの通知。
    Test,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Alert {
    pub kind: AlertKind,
    /// 配信先の表示名。配信先の知らせでなければ空。
    pub name: String,
    pub input: Option<InputId>,
}

/// 何を知らせるかの入・切。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Toggles {
    pub destination: bool,
    pub input: bool,
    pub recording: bool,
}

/// 常駐アイコンの形。色だけに頼らず、形で分かるようにする。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Shape {
    /// いつもの形。
    #[default]
    Normal,
    /// 輪。どこかの配信先が、入り直しを待っている。
    Retrying,
    /// 四角。人が見る必要がある（要確認の配信先がある、録画が止まった）。
    Attention,
}

fn sending(state: &str) -> bool {
    !matches!(state, "disabled" | "idle" | "held" | "needs_key")
}

/// 配信中か、録画中（止まった知らせが残っているあいだも含む）か。
pub fn busy(snapshot: &Snapshot) -> bool {
    snapshot.destinations.iter().any(|view| sending(view.state)) || !snapshot.recordings.is_empty()
}

pub fn shape(snapshot: &Snapshot) -> Shape {
    let attention = snapshot
        .destinations
        .iter()
        .any(|view| matches!(view.state, "needs_attention" | "needs_resync"))
        || snapshot
            .recordings
            .iter()
            .any(|view| view.state == "failed");
    if attention {
        Shape::Attention
    } else if snapshot
        .destinations
        .iter()
        .any(|view| view.state == "backoff")
    {
        Shape::Retrying
    } else {
        Shape::Normal
    }
}

#[derive(Default)]
pub struct Alerter {
    last_seq: u64,
    /// 前に見たとき、配信中か録画中だったか。
    was_busy: bool,
    /// 最後に知らせた時刻。（種類、相手）ごと。
    sent: HashMap<(AlertKind, String), u64>,
}

impl Alerter {
    /// 新しい出来事を読んで、知らせることを返す。`events` は古い順。
    pub fn observe(&mut self, snapshot: &Snapshot, events: &[Event], on: Toggles) -> Vec<Alert> {
        let busy_now = busy(snapshot);
        // 準備中のことは知らせない。直前まで配信していたなら、その終わりぎわのことは知らせる。
        let active = busy_now || self.was_busy;
        self.was_busy = busy_now;
        let mut alerts = Vec::new();
        for event in events.iter().filter(|event| event.seq > self.last_seq) {
            let Some((kind, key, enabled)) = classify(event, on) else {
                continue;
            };
            if !active || !enabled {
                continue;
            }
            let slot = self.sent.entry((kind, key)).or_insert(0);
            if *slot != 0 && event.at_unix_ms.saturating_sub(*slot) < REPEAT_AFTER_MS {
                continue;
            }
            *slot = event.at_unix_ms.max(1);
            let name = event
                .destination
                .as_ref()
                .and_then(|id| snapshot.destinations.iter().find(|view| &view.id == id))
                .map(|view| view.name.clone())
                .unwrap_or_default();
            alerts.push(Alert {
                kind,
                name,
                input: event.input,
            });
        }
        if let Some(last) = events.last() {
            self.last_seq = self.last_seq.max(last.seq);
        }
        alerts
    }
}

/// 出来事を、知らせの種類・繰り返しを数える相手・入切に直す。知らせないものは `None`。
fn classify(event: &Event, on: Toggles) -> Option<(AlertKind, String, bool)> {
    let input = || event.input.map(InputId::as_str).unwrap_or("").to_owned();
    match event.code {
        "destination_state" => {
            let id = event.destination.clone()?;
            let state = event.detail.split(' ').next().unwrap_or("");
            match state {
                "backoff" => Some((AlertKind::DestinationDropped, id, on.destination)),
                "needs_attention" | "needs_resync" => {
                    Some((AlertKind::DestinationAttention, id, on.destination))
                }
                _ => None,
            }
        }
        "input_lost" => {
            // 自分で受付を止めたときは、知らせない。
            if event.detail == "relay_stopped" {
                None
            } else {
                Some((AlertKind::InputLost, input(), on.input))
            }
        }
        "recording_failed" => Some((AlertKind::RecordingStopped, input(), on.recording)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{destination, event, recording, snapshot};

    const T0: u64 = 1_800_000_000_000;
    const ALL: Toggles = Toggles {
        destination: true,
        input: true,
        recording: true,
    };

    #[test]
    fn nothing_is_sent_while_preparing() {
        let mut alerter = Alerter::default();
        let held = destination("d-a", "あおぞら動画", "held");
        let events = [event(1, T0, "input_lost", None, "connection_closed")];
        assert!(
            alerter
                .observe(&snapshot(T0, &[&held], &[]), &events, ALL)
                .is_empty()
        );
    }

    #[test]
    fn drops_are_announced_once_a_minute_per_destination() {
        let mut alerter = Alerter::default();
        let a = destination("d-a", "あおぞら動画", "backoff");
        let b = destination("d-b", "みなと配信", "live");
        let state = snapshot(T0, &[&a, &b], &[]);
        let mut events = vec![event(1, T0, "destination_state", Some("d-a"), "backoff")];
        let alerts = alerter.observe(&state, &events, ALL);
        assert_eq!(
            alerts,
            vec![Alert {
                kind: AlertKind::DestinationDropped,
                name: "あおぞら動画".to_owned(),
                input: Some(InputId::Landscape),
            }]
        );
        // 同じ出来事を渡し直しても、もう知らせない。
        assert!(alerter.observe(&state, &events, ALL).is_empty());

        // 入り直しを繰り返しても、60秒は鳴らさない。別の配信先は別に数える。
        events.push(event(
            2,
            T0 + 20_000,
            "destination_state",
            Some("d-a"),
            "backoff",
        ));
        events.push(event(
            3,
            T0 + 21_000,
            "destination_state",
            Some("d-b"),
            "backoff",
        ));
        let alerts = alerter.observe(&state, &events, ALL);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].name, "みなと配信");

        events.push(event(
            4,
            T0 + 60_000,
            "destination_state",
            Some("d-a"),
            "backoff",
        ));
        assert_eq!(alerter.observe(&state, &events, ALL).len(), 1);

        // 要確認は、切れたのとは別の知らせ。
        events.push(event(
            5,
            T0 + 61_000,
            "destination_state",
            Some("d-a"),
            "needs_attention (auth_rejected)",
        ));
        let alerts = alerter.observe(&state, &events, ALL);
        assert_eq!(alerts[0].kind, AlertKind::DestinationAttention);
    }

    #[test]
    fn each_kind_can_be_turned_off() {
        let mut alerter = Alerter::default();
        let live = destination("d-a", "あおぞら動画", "live");
        let failed = recording(InputId::Landscape, "a.flv", "failed");
        let state = snapshot(T0, &[&live], &[&failed]);
        let events = [
            event(1, T0, "destination_state", Some("d-a"), "backoff"),
            event(2, T0, "input_lost", None, "connection_closed"),
            event(3, T0, "recording_failed", None, "disk_low"),
        ];
        let only_recording = Toggles {
            destination: false,
            input: false,
            recording: true,
        };
        let alerts = alerter.observe(&state, &events, only_recording);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, AlertKind::RecordingStopped);

        let mut alerter = Alerter::default();
        let kinds: Vec<AlertKind> = alerter
            .observe(&state, &events, ALL)
            .into_iter()
            .map(|alert| alert.kind)
            .collect();
        assert_eq!(
            kinds,
            vec![
                AlertKind::DestinationDropped,
                AlertKind::InputLost,
                AlertKind::RecordingStopped
            ]
        );
    }

    #[test]
    fn stopping_the_relay_yourself_is_not_announced() {
        let mut alerter = Alerter::default();
        let live = destination("d-a", "あおぞら動画", "live");
        let events = [event(1, T0, "input_lost", None, "relay_stopped")];
        assert!(
            alerter
                .observe(&snapshot(T0, &[&live], &[]), &events, ALL)
                .is_empty()
        );
    }

    #[test]
    fn the_icon_shape_follows_the_worst_state() {
        let live = destination("d-a", "あおぞら動画", "live");
        let waiting = destination("d-b", "みなと配信", "backoff");
        let mut stuck = destination("d-c", "ひかりライブ", "needs_attention");
        assert_eq!(shape(&snapshot(T0, &[&live], &[])), Shape::Normal);
        assert_eq!(
            shape(&snapshot(T0, &[&live, &waiting], &[])),
            Shape::Retrying
        );
        assert_eq!(
            shape(&snapshot(T0, &[&live, &waiting, &stuck], &[])),
            Shape::Attention
        );
        stuck.state = "needs_resync";
        assert_eq!(shape(&snapshot(T0, &[&stuck], &[])), Shape::Attention);
        let failed = recording(InputId::Landscape, "a.flv", "failed");
        assert_eq!(shape(&snapshot(T0, &[&live], &[&failed])), Shape::Attention);
    }
}
