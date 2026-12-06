//! テスト用の、作り物の状態の写しと出来事。

use splitfeed_core::InputId;
use splitfeed_core::events::Event;
use splitfeed_core::snapshot::{DestinationView, MemoryView, RecordingView, RelayView, Snapshot};

pub fn destination(id: &str, name: &str, state: &'static str) -> DestinationView {
    DestinationView {
        id: id.to_owned(),
        name: name.to_owned(),
        input: InputId::Landscape,
        state,
        reason: None,
        retry_in_ms: None,
        attempt: None,
        since_unix_ms: 0,
        last_connected_unix_ms: None,
        sent_bytes: 0,
        send_rate_bps: 0,
        queue_bytes: 0,
        queue_age_ms: 0,
        reconnects: 0,
        overflow_count: 0,
        last_error: None,
    }
}

pub fn recording(input: InputId, file_name: &str, state: &'static str) -> RecordingView {
    RecordingView {
        input,
        state,
        reason: None,
        dir: String::new(),
        file_name: file_name.to_owned(),
        started_unix_ms: 0,
        written_bytes: 0,
        position_ms: 0,
        queue_bytes: 0,
        queue_age_ms: 0,
    }
}

pub fn snapshot(
    at_unix_ms: u64,
    destinations: &[&DestinationView],
    recordings: &[&RecordingView],
) -> Snapshot {
    Snapshot {
        at_unix_ms,
        uptime_ms: 0,
        relay: RelayView {
            accepting: true,
            listen_error: None,
        },
        memory: MemoryView {
            payload_bytes: 0,
            budget_bytes: 0,
        },
        inputs: Vec::new(),
        destinations: destinations.iter().map(|view| (*view).clone()).collect(),
        recordings: recordings.iter().map(|view| (*view).clone()).collect(),
    }
}

pub fn event(
    seq: u64,
    at_unix_ms: u64,
    code: &'static str,
    destination: Option<&str>,
    detail: &str,
) -> Event {
    Event {
        seq,
        at_unix_ms,
        code,
        input: Some(InputId::Landscape),
        destination: destination.map(str::to_owned),
        detail: detail.to_owned(),
    }
}
