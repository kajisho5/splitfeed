//! 直近の出来事の記録（診断画面用）。
//!
//! 状態が変わったときにだけ書く。映像や音声を1つ送るたびには書かない。
//! キーや URL の中身は入れない。

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::model::InputId;

/// 覚えておく件数。
pub const CAPACITY: usize = 200;

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    /// 通し番号。
    pub seq: u64,
    /// 起きた時刻（1970年からのミリ秒）。
    pub at_unix_ms: u64,
    /// 機械が読む名前（例：`destination_overloaded`）。
    pub code: &'static str,
    pub input: Option<InputId>,
    pub destination: Option<String>,
    /// 人が読む補足。秘密情報は入れない。
    pub detail: String,
}

#[derive(Debug, Default)]
pub struct EventLog {
    inner: Mutex<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    next_seq: u64,
    events: VecDeque<Event>,
}

impl EventLog {
    pub fn record(
        &self,
        code: &'static str,
        input: Option<InputId>,
        destination: Option<&str>,
        detail: impl Into<String>,
    ) {
        let mut inner = self.inner.lock().expect("event log lock");
        inner.next_seq += 1;
        if inner.events.len() == CAPACITY {
            inner.events.pop_front();
        }
        let event = Event {
            seq: inner.next_seq,
            at_unix_ms: unix_ms(SystemTime::now()),
            code,
            input,
            destination: destination.map(str::to_owned),
            detail: detail.into(),
        };
        inner.events.push_back(event);
    }

    /// 古い順に並んだ写し。
    pub fn list(&self) -> Vec<Event> {
        self.inner
            .lock()
            .expect("event log lock")
            .events
            .iter()
            .cloned()
            .collect()
    }
}

pub(crate) fn unix_ms(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_only_the_latest() {
        let log = EventLog::default();
        for i in 0..(CAPACITY + 5) {
            log.record("test", None, None, i.to_string());
        }
        let events = log.list();
        assert_eq!(events.len(), CAPACITY);
        assert_eq!(events[0].detail, "5");
        assert_eq!(events.last().unwrap().seq, (CAPACITY + 5) as u64);
    }
}
