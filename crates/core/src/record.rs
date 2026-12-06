//! 作り直さない録画。
//!
//! 録画は「もう1つの行き先」。配信先と同じく専用の待ち行列を持ち、届いたものを
//! 中身も時刻も変えずに FLV のファイルへ書く。ディスクが遅くても詰まっても、
//! あふれるのは録画の待ち行列だけで、中継とほかの配信先は待たされない。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use tokio::fs::{self, File, OpenOptions};
use tokio::io::{AsyncWrite, AsyncWriteExt, BufWriter};
use tokio::time::{Duration, MissedTickBehavior, timeout};
use tokio_util::sync::CancellationToken;

use crate::fanout::{AttachError, Slot};
use crate::media::{MediaMessage, MessageKind};
use crate::model::{InputId, ReasonCode};
use crate::queue::DestQueue;
use crate::relay::Ctx;
use crate::worker::wait_over;

/// 分配の中で、録画を表す名前。配信先の ID（英小文字・数字・`-`）とは決して重ならない。
pub(crate) const MEMBER: &str = "(recording)";
/// 空きを確かめ、ファイルへ書き出す間隔。
const HOUSEKEEPING: Duration = Duration::from_secs(1);
/// 空きを確かめるのは、この回数に1回。
const SPACE_CHECK_EVERY: u32 = 5;
/// ファイルへまとめて渡す大きさ。
const WRITE_BUFFER: usize = 256 * 1024;

/// 録画を置く場所の空きを調べる道具。心臓部はOSごとの調べ方を知らない。
pub trait DiskSpace: Send + Sync {
    /// そのフォルダに書ける残りのバイト数。分からなければ `None`。
    fn free_bytes(&self, dir: &Path) -> Option<u64>;
}

/// 空きが分からない場所。テストと、調べる道具がないときに使う。
pub struct UnknownDisk;

impl DiskSpace for UnknownDisk {
    fn free_bytes(&self, _dir: &Path) -> Option<u64> {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RecState {
    Starting,
    Recording,
    Failed(ReasonCode),
}

/// 書き込み係と、状態の写しを作る側とで共有するもの。
pub(crate) struct RecShared {
    pub input: InputId,
    pub dir: PathBuf,
    pub file_name: String,
    pub queue: Arc<DestQueue>,
    pub started: SystemTime,
    pub written_bytes: AtomicU64,
    pub position_ms: AtomicU64,
    state: Mutex<RecState>,
}

impl RecShared {
    pub fn new(input: InputId, dir: PathBuf, file_name: String, queue: Arc<DestQueue>) -> Self {
        Self {
            input,
            dir,
            file_name,
            queue,
            started: SystemTime::now(),
            written_bytes: AtomicU64::new(0),
            position_ms: AtomicU64::new(0),
            state: Mutex::new(RecState::Starting),
        }
    }

    pub fn state(&self) -> RecState {
        *self.state.lock().expect("recording state lock")
    }

    fn set(&self, state: RecState) {
        *self.state.lock().expect("recording state lock") = state;
    }
}

/// FLV の先頭。音声と映像の両方がある、と名乗る（どちらが来るかは、始める時点では分からない）。
const FLV_HEADER: [u8; 13] = [b'F', b'L', b'V', 1, 0x05, 0, 0, 0, 9, 0, 0, 0, 0];

/// 1件ぶんの札の頭（11バイト）。時刻は届いたまま。
fn tag_header(message: &MediaMessage) -> [u8; 11] {
    let size = (message.payload.len() as u32).to_be_bytes();
    let time = message.timestamp_ms.to_be_bytes();
    [
        message.kind.type_id(),
        size[1],
        size[2],
        size[3],
        time[1],
        time[2],
        time[3],
        time[0],
        0,
        0,
        0,
    ]
}

/// 書いているあいだの控え。
struct Progress<'a> {
    shared: &'a RecShared,
    /// 最初に書いた映像・音声の時刻（設定だけのメッセージは除く）。
    first_ts: Option<u32>,
}

impl Progress<'_> {
    async fn write<W: AsyncWrite + Unpin>(
        &mut self,
        out: &mut W,
        message: &MediaMessage,
    ) -> std::io::Result<()> {
        let len = message.payload.len();
        out.write_all(&tag_header(message)).await?;
        out.write_all(&message.payload).await?;
        out.write_all(&(len as u32 + 11).to_be_bytes()).await?;
        self.shared
            .written_bytes
            .fetch_add(len as u64 + 15, Ordering::Relaxed);
        if message.kind != MessageKind::Metadata && !message.is_sequence_header {
            let first = *self.first_ts.get_or_insert(message.timestamp_ms);
            self.shared.position_ms.store(
                u64::from(message.timestamp_ms.wrapping_sub(first)),
                Ordering::Relaxed,
            );
        }
        Ok(())
    }
}

/// 止まった理由。
enum End {
    /// 止めるよう言われた。
    Stopped,
    /// 入力が終わった。
    InputEnded,
    Failed(ReasonCode, String),
}

/// 待ち行列から取り出して書き続ける。書き込みが進まないあいだに待ち行列があふれたら、
/// 待たずにやめる（録画だけが止まる）。
async fn pump<W: AsyncWrite + Unpin>(
    ctx: &Ctx,
    shared: &RecShared,
    out: &mut W,
    slot: &Slot,
    generation: u64,
    cancel: &CancellationToken,
) -> End {
    let mut phase = slot.phase();
    let mut progress = Progress {
        shared,
        first_ts: None,
    };
    let mut housekeeping = tokio::time::interval(HOUSEKEEPING);
    housekeeping.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut ticks = 0u32;
    let write_failed =
        |error: std::io::Error| End::Failed(ReasonCode::FileWriteFailed, error.kind().to_string());
    let end = loop {
        tokio::select! {
            _ = cancel.cancelled() => break End::Stopped,
            _ = wait_over(&mut phase, Some(generation)) => break End::InputEnded,
            popped = shared.queue.pop() => {
                let message = match popped {
                    Ok(message) => message,
                    Err(overflow) => return End::Failed(overflow.reason(), String::new()),
                };
                let written = tokio::select! {
                    written = progress.write(out, &message) => written,
                    overflow = shared.queue.overflowed() => {
                        return End::Failed(overflow.reason(), String::new());
                    }
                };
                if let Err(error) = written {
                    return write_failed(error);
                }
            }
            _ = housekeeping.tick() => {
                // 落ちても、ここまでに書いた分は読めるようにしておく。
                let flushed = tokio::select! {
                    flushed = out.flush() => flushed,
                    overflow = shared.queue.overflowed() => {
                        return End::Failed(overflow.reason(), String::new());
                    }
                };
                if let Err(error) = flushed {
                    return write_failed(error);
                }
                ticks += 1;
                if ticks.is_multiple_of(SPACE_CHECK_EVERY)
                    && let Some(free) = free_bytes(ctx, &shared.dir).await
                    && free < ctx.config.limits.recording_min_free_bytes
                {
                    return End::Failed(ReasonCode::DiskLow, String::new());
                }
            }
        }
    };

    // 残りを、決められた時間だけ書く。
    shared.queue.close();
    let deadline = Instant::now() + ctx.config.limits.drain_timeout;
    while let Some(Ok(message)) = shared.queue.try_pop() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match timeout(remaining, progress.write(out, &message)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return write_failed(error),
            Err(_) => {
                return End::Failed(
                    ReasonCode::WriteTimeout,
                    "the rest could not be written in time".to_owned(),
                );
            }
        }
    }
    match timeout(ctx.config.limits.drain_timeout, out.flush()).await {
        Ok(Ok(())) => end,
        Ok(Err(error)) => write_failed(error),
        Err(_) => End::Failed(
            ReasonCode::WriteTimeout,
            "the rest could not be written in time".to_owned(),
        ),
    }
}

/// 空きを調べる。OS に聞くので、ほかの仕事を待たせない場所で行う。
async fn free_bytes(ctx: &Ctx, dir: &Path) -> Option<u64> {
    let disk = Arc::clone(&ctx.config.disk);
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || disk.free_bytes(&dir))
        .await
        .ok()
        .flatten()
}

async fn open(ctx: &Ctx, shared: &RecShared) -> Result<File, (ReasonCode, String)> {
    let create_failed =
        |error: std::io::Error| (ReasonCode::FileCreateFailed, error.kind().to_string());
    fs::create_dir_all(&shared.dir)
        .await
        .map_err(create_failed)?;
    match free_bytes(ctx, &shared.dir).await {
        Some(free) if free < ctx.config.limits.recording_min_free_bytes => {
            return Err((ReasonCode::DiskLow, String::new()));
        }
        Some(_) => {}
        None => ctx.events.record(
            "recording_space_unknown",
            Some(shared.input),
            None,
            "the free space of the folder could not be read; recording without the check",
        ),
    }
    // 同じ名前のファイルがあったら、上書きしない。
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(shared.dir.join(&shared.file_name))
        .await
        .map_err(create_failed)?;
    file.write_all(&FLV_HEADER)
        .await
        .map_err(|error| (ReasonCode::FileWriteFailed, error.kind().to_string()))?;
    shared
        .written_bytes
        .store(FLV_HEADER.len() as u64, Ordering::Relaxed);
    Ok(file)
}

/// 録画1本ぶんの仕事。ファイルを作り、入力に加わり、止まるまで書く。
pub(crate) async fn run(ctx: Arc<Ctx>, shared: Arc<RecShared>, cancel: CancellationToken) {
    let slot = ctx.fanout.slot(shared.input);
    let end = match open(&ctx, &shared).await {
        Err((code, detail)) => End::Failed(code, detail),
        Ok(file) => match slot.attach(MEMBER, Arc::clone(&shared.queue), Instant::now()) {
            Err(AttachError::NoInput) => End::InputEnded,
            Err(AttachError::Resync(cause)) => End::Failed(cause.reason(), String::new()),
            Ok(generation) => {
                shared.set(RecState::Recording);
                ctx.events.record(
                    "recording_started",
                    Some(shared.input),
                    None,
                    shared.file_name.clone(),
                );
                let mut out = BufWriter::with_capacity(WRITE_BUFFER, file);
                let end = pump(&ctx, &shared, &mut out, slot, generation, &cancel).await;
                slot.detach(MEMBER);
                end
            }
        },
    };
    match end {
        End::Stopped | End::InputEnded => {
            let detail = if matches!(end, End::Stopped) {
                "stopped"
            } else {
                "the input ended"
            };
            ctx.events
                .record("recording_stopped", Some(shared.input), None, detail);
            ctx.forget_recording(&shared);
        }
        End::Failed(code, detail) => {
            // 知らせは残す。画面で片づけるか、録り直すまで見える。
            shared.set(RecState::Failed(code));
            let detail = if detail.is_empty() {
                code.as_str().to_owned()
            } else {
                format!("{}: {detail}", code.as_str())
            };
            ctx.events
                .record("recording_failed", Some(shared.input), None, detail);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::Budget;
    use crate::media::Detail;
    use crate::model::{InputConfig, Limits, RelayConfig, Secret};
    use bytes::Bytes;
    use splitfeed_rtmp::message::{VideoCodec, VideoInfo};

    fn ctx(limits: Limits) -> Arc<Ctx> {
        Arc::new(Ctx::new(RelayConfig {
            ingest_addr: "127.0.0.1:1935".parse().unwrap(),
            app_name: "live".into(),
            inputs: vec![InputConfig {
                id: InputId::Landscape,
                key: Secret::new("k"),
            }],
            limits,
            tls: crate::tls::client_config(rustls::RootCertStore::empty()),
            disk: Arc::new(UnknownDisk),
        }))
    }

    fn video(
        budget: &Arc<Budget>,
        seq: u64,
        ts: u32,
        keyframe: bool,
        len: usize,
    ) -> Arc<MediaMessage> {
        Arc::new(MediaMessage {
            kind: MessageKind::Video,
            seq,
            timestamp_ms: ts,
            arrived_at: Instant::now(),
            is_keyframe: keyframe,
            is_sequence_header: false,
            payload: budget.try_charge(Bytes::from(vec![7u8; len])).unwrap(),
        })
    }

    fn detail(keyframe: bool) -> Detail {
        Detail::Video(VideoInfo {
            codec: VideoCodec::H264,
            is_keyframe: keyframe,
            is_sequence_header: false,
        })
    }

    #[test]
    fn the_tag_header_keeps_the_timestamp_as_it_arrived() {
        let budget = Budget::new(1024);
        let message = video(&budget, 0, 0x0123_4567, true, 3);
        assert_eq!(
            tag_header(&message),
            [9, 0, 0, 3, 0x23, 0x45, 0x67, 0x01, 0, 0, 0]
        );
    }

    /// 書き込み先が詰まったら、録画だけがあふれて止まる。入力の側（分配）は待たされない。
    #[tokio::test]
    async fn a_stuck_file_stops_only_the_recording() {
        let limits = Limits {
            queue_max_bytes: 64 * 1024,
            max_message_size: 16 * 1024,
            ..Limits::default()
        };
        let ctx = ctx(limits);
        let slot = ctx.fanout.slot(InputId::Landscape);
        slot.begin_session().unwrap();
        let queue = DestQueue::new(
            ctx.config.limits.queue_max_bytes,
            ctx.config.limits.queue_max_age,
        );
        let shared = Arc::new(RecShared::new(
            InputId::Landscape,
            PathBuf::from("unused"),
            "unused.flv".into(),
            Arc::clone(&queue),
        ));
        let generation = slot
            .attach(MEMBER, Arc::clone(&queue), Instant::now())
            .unwrap();
        // 読み手のいない管。少し書くと、それ以上は進まなくなる。
        let (mut stuck, _never_read) = tokio::io::duplex(1024);
        let cancel = CancellationToken::new();
        let pumping = pump(&ctx, &shared, &mut stuck, slot, generation, &cancel);
        let feeding = async {
            for seq in 0..64u64 {
                let started = Instant::now();
                slot.publish(
                    video(&ctx.budget, seq, seq as u32 * 33, seq == 0, 4096),
                    detail(seq == 0),
                );
                assert!(
                    started.elapsed() < Duration::from_millis(100),
                    "publish waited"
                );
                tokio::task::yield_now().await;
            }
        };
        let (end, ()) = tokio::join!(pumping, feeding);
        assert!(
            matches!(end, End::Failed(ReasonCode::QueueBytesExceeded, _)),
            "the recording should stop for overload"
        );
        // 入力は生きている。
        assert!(matches!(
            *slot.phase().borrow(),
            crate::fanout::Phase::Active { .. }
        ));
    }
}
