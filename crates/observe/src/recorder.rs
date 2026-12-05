//! 心臓部の出来事と、1分ごとのまとめを記録に書き続ける。

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde::Serialize;
use splitfeed_core::Relay;
use splitfeed_core::events::Event;
use splitfeed_core::snapshot::Snapshot;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::log::LogWriter;
use crate::metrics::{ProcessSampler, ProcessUsage};

/// 出来事を見に行く間隔。
const POLL: Duration = Duration::from_secs(1);
/// プロセスの使用量を測る間隔。
const SAMPLE_EVERY: u32 = 5;
/// まとめを書く間隔。
const SUMMARY_EVERY: u32 = 60;

fn timestamp(time: SystemTime) -> String {
    OffsetDateTime::from(time)
        .format(&Rfc3339)
        .unwrap_or_default()
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Record<'a> {
    /// アプリが動き始めた。
    Started {
        at: String,
        app_version: &'a str,
        os: &'a str,
        arch: &'a str,
    },
    /// 心臓部の出来事。
    Event {
        at: String,
        #[serde(flatten)]
        event: &'a Event,
    },
    /// 出来事が多すぎて、記録に書けなかった分がある。
    EventsMissed {
        at: String,
        count: u64,
    },
    /// 1分ごとのまとめ（状態の写しと、プロセスの使用量）。
    Summary {
        at: String,
        process: Option<ProcessUsage>,
        #[serde(flatten)]
        snapshot: &'a Snapshot,
    },
    Stopped {
        at: String,
    },
}

struct Recorder {
    writer: LogWriter,
    /// 書き込みに失敗しているあいだは真。同じ知らせを繰り返さないため。
    failing: bool,
}

impl Recorder {
    fn write(&mut self, record: &Record<'_>) {
        match self.writer.write(record) {
            Ok(()) => {
                if self.failing {
                    eprintln!("splitfeed: the log can be written again");
                    self.failing = false;
                }
            }
            Err(error) => {
                // 記録を書けなくても、中継は続ける。理由は1回だけ知らせる。
                if !self.failing {
                    eprintln!("splitfeed: the log could not be written: {error}");
                    self.failing = true;
                }
            }
        }
    }
}

/// 止める合図が来るまで、記録を書き続ける。プロセスの使用量は `usage` にも流す。
pub async fn run(
    relay: Arc<Relay>,
    writer: LogWriter,
    app_version: &'static str,
    usage: watch::Sender<Option<ProcessUsage>>,
    cancel: CancellationToken,
) {
    let mut recorder = Recorder {
        writer,
        failing: false,
    };
    recorder.write(&Record::Started {
        at: timestamp(SystemTime::now()),
        app_version,
        os: std::env::consts::OS,
        arch: std::env::consts::ARCH,
    });

    let mut sampler = ProcessSampler::new();
    let mut last_seq = 0u64;
    let mut tick = 0u32;
    let mut timer = tokio::time::interval(POLL);
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            _ = timer.tick() => {}
        }
        write_events(&relay, &mut recorder, &mut last_seq);
        if tick.is_multiple_of(SAMPLE_EVERY)
            && let Some(sampler) = &mut sampler
        {
            usage.send_replace(sampler.sample());
        }
        tick = tick.wrapping_add(1);
        if tick.is_multiple_of(SUMMARY_EVERY) {
            let snapshot = relay.snapshot_now();
            recorder.write(&Record::Summary {
                at: timestamp(SystemTime::now()),
                process: *usage.borrow(),
                snapshot: &snapshot,
            });
        }
    }
    // 止まる直前の出来事も書く。
    write_events(&relay, &mut recorder, &mut last_seq);
    recorder.write(&Record::Stopped {
        at: timestamp(SystemTime::now()),
    });
}

fn write_events(relay: &Relay, recorder: &mut Recorder, last_seq: &mut u64) {
    let events = relay.events();
    // 心臓部が覚えているのは直近の200件。前回から200件を超えて起きていたら、間が抜ける。
    if let Some(first) = events.first()
        && first.seq > *last_seq + 1
    {
        recorder.write(&Record::EventsMissed {
            at: timestamp(SystemTime::now()),
            count: first.seq - *last_seq - 1,
        });
    }
    for event in events.iter().filter(|event| event.seq > *last_seq) {
        let at = SystemTime::UNIX_EPOCH + Duration::from_millis(event.at_unix_ms);
        recorder.write(&Record::Event {
            at: timestamp(at),
            event,
        });
    }
    if let Some(last) = events.last() {
        *last_seq = (*last_seq).max(last.seq);
    }
}
