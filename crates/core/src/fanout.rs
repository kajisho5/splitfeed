//! 分配。入力1本につき1つの [`Slot`] があり、届いたメッセージを配信先の待ち行列へ配る。
//!
//! 配るときは待ち行列へ参照を入れるだけで、どの配信先の送信も待たない。
//! 途中から入ってくる配信先（入り直しを含む）には、覚えておいた
//! 「ストリームの説明」と「方式の設定」を先に渡し、次のキーフレームから流し始める。

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use splitfeed_rtmp::message::{self, AudioCodec, DeclaredVideo, VideoCodec};
use tokio::sync::watch;

use crate::media::{Detail, MediaMessage};
use crate::model::{InputId, ReasonCode};
use crate::queue::{DestQueue, Overflow, Push};

/// 入力の様子。送信係はこれを見て、つなぐ・閉じるを決める。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// 入力がない。
    Idle,
    /// 入力がある（切れた直後の、入り直し待ちのあいだも含む）。
    /// `epoch` は入力が始まるたびに増える。
    /// `generation` は入力が完全に終わる（配信先を閉じる）たびに増える。
    /// 送信係は、自分が加わったときの `generation` と違っていたら、閉じて最初からやり直す。
    Active { epoch: u64, generation: u64 },
}

/// 画面に出す入力の状態。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputState {
    Idle,
    Publishing,
    /// 切れたあと、入り直しを待っている。
    WaitingReconnect,
}

/// 途中から入れない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resync {
    CodecUnverified,
    MissingInitData,
}

impl Resync {
    pub fn reason(self) -> ReasonCode {
        match self {
            Resync::CodecUnverified => ReasonCode::CodecUnverified,
            Resync::MissingInitData => ReasonCode::MissingInitData,
        }
    }
}

/// 配信先を加えられない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachError {
    /// 入力がない（つないでいるあいだに終わった）。
    NoInput,
    Resync(Resync),
}

/// 入力を受け付けられない理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotBusy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gate {
    /// すべて流す。
    Open,
    /// 次のキーフレームまで、設定とデータメッセージだけ流す。
    WaitKeyframe,
}

struct Member {
    destination: String,
    queue: Arc<DestQueue>,
    gate: Gate,
}

#[derive(Default)]
struct Inner {
    epoch: u64,
    generation: u64,
    publishing: bool,
    /// 入り直し待ちの期限を見張っている入力の番号。
    grace_epoch: Option<u64>,
    messages_in_session: u64,
    metadata: Option<Arc<MediaMessage>>,
    video_header: Option<Arc<MediaMessage>>,
    audio_header: Option<Arc<MediaMessage>>,
    video_codec: Option<VideoCodec>,
    audio_codec: Option<AudioCodec>,
    declared_video: Option<DeclaredVideo>,
    members: Vec<Member>,
    state_since: Option<SystemTime>,
    last_end_reason: Option<&'static str>,
    last_video_ts: Option<u32>,
    last_audio_ts: Option<u32>,
    keyframes: KeyframeIntervals,
}

/// 覚えておくキーフレームの間隔の数。
const KEYFRAME_INTERVALS: usize = 8;

/// 直近のキーフレームの間隔。時刻を読むだけで、何も書き換えない。
#[derive(Default)]
struct KeyframeIntervals {
    last_ts: Option<u32>,
    recent: [u32; KEYFRAME_INTERVALS],
    len: usize,
    next: usize,
}

impl KeyframeIntervals {
    fn keyframe_at(&mut self, timestamp_ms: u32) {
        if let Some(previous) = self.last_ts {
            let interval = timestamp_ms.wrapping_sub(previous);
            // 時刻が戻ったとき（32ビットの一周を除く）は、間隔として数えない。
            if interval > 0 && interval < u32::MAX / 2 {
                self.recent[self.next] = interval;
                self.next = (self.next + 1) % KEYFRAME_INTERVALS;
                self.len = (self.len + 1).min(KEYFRAME_INTERVALS);
            }
        }
        self.last_ts = Some(timestamp_ms);
    }

    /// いちばん短い間隔と、いちばん長い間隔。まだ1つも測れていなければ `None`。
    fn range(&self) -> Option<(u32, u32)> {
        let recent = &self.recent[..self.len];
        Some((*recent.iter().min()?, *recent.iter().max()?))
    }
}

impl Inner {
    fn forget_stream(&mut self) {
        self.messages_in_session = 0;
        self.metadata = None;
        self.video_header = None;
        self.audio_header = None;
        self.video_codec = None;
        self.audio_codec = None;
        self.declared_video = None;
        self.last_video_ts = None;
        self.last_audio_ts = None;
        self.keyframes = KeyframeIntervals::default();
    }
}

/// 入力の数え上げ。
#[derive(Debug, Default)]
pub struct InputCounters {
    pub received_bytes: AtomicU64,
    pub messages: AtomicU64,
    /// 最後にメッセージを受けた時刻（1970年からのミリ秒。0 はまだなし）。
    pub last_message_unix_ms: AtomicU64,
    /// 時刻が1秒より大きく戻った回数。
    pub timestamp_regressions: AtomicU64,
    /// 中継しない種別なので捨てたメッセージの数。
    pub ignored_messages: AtomicU64,
}

/// 入力の、画面向けの写し。
#[derive(Debug, Clone)]
pub struct SlotView {
    pub state: InputState,
    pub since: Option<SystemTime>,
    pub video_codec: Option<VideoCodec>,
    pub audio_codec: Option<AudioCodec>,
    /// 送り手が説明で名乗った映像の形。
    pub declared_video: Option<DeclaredVideo>,
    /// 直近のキーフレームの間隔の、最短と最長（ミリ秒）。
    pub keyframe_interval_ms: Option<(u32, u32)>,
    pub last_end_reason: Option<&'static str>,
}

pub struct Slot {
    id: InputId,
    inner: Mutex<Inner>,
    phase: watch::Sender<Phase>,
    pub counters: InputCounters,
}

impl Slot {
    pub fn new(id: InputId) -> Self {
        Self {
            id,
            inner: Mutex::new(Inner::default()),
            phase: watch::Sender::new(Phase::Idle),
            counters: InputCounters::default(),
        }
    }

    pub fn id(&self) -> InputId {
        self.id
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("slot lock")
    }

    pub fn phase(&self) -> watch::Receiver<Phase> {
        self.phase.subscribe()
    }

    /// 入力を始める。すでに入力があれば断る。
    ///
    /// 入り直し待ちのあいだにつないだままだった配信先は、新しい入力の先頭から全部受け取る。
    pub fn begin_session(&self) -> Result<u64, SlotBusy> {
        let mut inner = self.lock();
        if inner.publishing {
            return Err(SlotBusy);
        }
        inner.epoch += 1;
        inner.publishing = true;
        inner.grace_epoch = None;
        inner.forget_stream();
        inner.state_since = Some(SystemTime::now());
        for member in &mut inner.members {
            member.gate = Gate::Open;
        }
        let epoch = inner.epoch;
        self.phase.send_replace(Phase::Active {
            epoch,
            generation: inner.generation,
        });
        Ok(epoch)
    }

    /// 入力が切れた。配信先との接続は保ったまま、入り直しを待つ。
    /// 返した番号を [`Slot::expire_grace`] に渡すと、待ち時間切れを知らせられる。
    pub fn input_lost(&self, reason: &'static str) -> u64 {
        let mut inner = self.lock();
        inner.publishing = false;
        inner.grace_epoch = Some(inner.epoch);
        inner.state_since = Some(SystemTime::now());
        inner.last_end_reason = Some(reason);
        inner.epoch
    }

    /// 入り直しの待ち時間が切れた。その間に入力が戻っていれば何もしない。
    pub fn expire_grace(&self, epoch: u64) -> bool {
        let mut inner = self.lock();
        if inner.grace_epoch != Some(epoch) {
            return false;
        }
        self.end_locked(&mut inner);
        true
    }

    /// 入力を終わらせる（受付の停止）。配信先は残りを送り切ってから閉じる。
    pub fn end_session(&self, reason: &'static str) {
        let mut inner = self.lock();
        if inner.publishing || inner.grace_epoch.is_some() {
            inner.last_end_reason = Some(reason);
        }
        self.end_locked(&mut inner);
    }

    fn end_locked(&self, inner: &mut Inner) {
        let was_active = inner.publishing || inner.grace_epoch.is_some();
        inner.publishing = false;
        inner.grace_epoch = None;
        inner.generation += 1;
        inner.forget_stream();
        for member in inner.members.drain(..) {
            member.queue.close();
        }
        if was_active {
            inner.state_since = Some(SystemTime::now());
        }
        self.phase.send_replace(Phase::Idle);
    }

    /// 配信先を加える。入力の途中なら、覚えておいた設定を先に入れ、次のキーフレームを待つ。
    /// 加わったときの `generation` を返す。
    pub fn attach(
        &self,
        destination: &str,
        queue: Arc<DestQueue>,
        now: Instant,
    ) -> Result<u64, AttachError> {
        let mut inner = self.lock();
        inner.members.retain(|m| m.destination != destination);
        if !inner.publishing && inner.grace_epoch.is_none() {
            return Err(AttachError::NoInput);
        }
        queue.open();
        let mut gate = Gate::Open;
        if inner.publishing && inner.messages_in_session > 0 {
            if let Some(codec) = inner.video_codec {
                if !codec.is_verified() {
                    queue.close();
                    return Err(AttachError::Resync(Resync::CodecUnverified));
                }
                if inner.video_header.is_none() {
                    queue.close();
                    return Err(AttachError::Resync(Resync::MissingInitData));
                }
                gate = Gate::WaitKeyframe;
            }
            if inner.audio_codec == Some(AudioCodec::Aac) && inner.audio_header.is_none() {
                queue.close();
                return Err(AttachError::Resync(Resync::MissingInitData));
            }
            let saved = [&inner.metadata, &inner.video_header, &inner.audio_header];
            for message in saved.into_iter().flatten() {
                queue.push(Arc::clone(message), now);
            }
        }
        inner.members.push(Member {
            destination: destination.to_owned(),
            queue,
            gate,
        });
        Ok(inner.generation)
    }

    /// 配信先を外す。待ち行列の中身は捨てる。
    pub fn detach(&self, destination: &str) {
        let mut inner = self.lock();
        inner.members.retain(|member| {
            if member.destination == destination {
                member.queue.close();
                member.queue.clear();
                false
            } else {
                true
            }
        });
    }

    /// 届いたメッセージを配る。待たない。
    pub fn publish(&self, message: Arc<MediaMessage>, detail: Detail) {
        let now = message.arrived_at;
        let mut inner = self.lock();
        if !inner.publishing {
            return;
        }
        inner.messages_in_session += 1;
        match detail {
            Detail::Video(info) => {
                inner.video_codec = Some(info.codec);
                if info.is_sequence_header {
                    inner.video_header = Some(Arc::clone(&message));
                }
                if regressed(inner.last_video_ts, message.timestamp_ms) {
                    self.counters
                        .timestamp_regressions
                        .fetch_add(1, Ordering::Relaxed);
                }
                inner.last_video_ts = Some(message.timestamp_ms);
                if info.is_keyframe && info.codec.is_verified() {
                    inner.keyframes.keyframe_at(message.timestamp_ms);
                }
            }
            Detail::Audio(info) => {
                inner.audio_codec = Some(info.codec);
                if info.is_sequence_header {
                    inner.audio_header = Some(Arc::clone(&message));
                }
                if regressed(inner.last_audio_ts, message.timestamp_ms) {
                    self.counters
                        .timestamp_regressions
                        .fetch_add(1, Ordering::Relaxed);
                }
                inner.last_audio_ts = Some(message.timestamp_ms);
            }
            Detail::Metadata { describes_stream } => {
                if describes_stream {
                    inner.declared_video = message::declared_video(&message.payload);
                    inner.metadata = Some(Arc::clone(&message));
                }
            }
        }

        inner.members.retain_mut(|member| {
            let pass = match member.gate {
                Gate::Open => true,
                Gate::WaitKeyframe => match detail {
                    Detail::Video(info) => {
                        if info.is_keyframe && info.codec.is_verified() {
                            member.gate = Gate::Open;
                            true
                        } else {
                            info.is_sequence_header
                        }
                    }
                    Detail::Audio(info) => info.is_sequence_header,
                    Detail::Metadata { .. } => true,
                },
            };
            if !pass {
                return true;
            }
            // あふれた（または閉じた）待ち行列は分配から外す。送信係があとで入り直す。
            matches!(member.queue.push(Arc::clone(&message), now), Push::Queued)
        });
    }

    /// 待ち行列の滞留がいちばん長い配信先を返す（全体のメモリ予算を空ける候補）。
    fn oldest_member(&self, now: Instant) -> Option<(std::time::Duration, String, Arc<DestQueue>)> {
        let inner = self.lock();
        inner
            .members
            .iter()
            .filter_map(|member| {
                let stats = member.queue.stats(now);
                (stats.messages > 0).then(|| {
                    (
                        stats.oldest_age,
                        member.destination.clone(),
                        Arc::clone(&member.queue),
                    )
                })
            })
            // 滞留が長いほうを優先。同じなら配信先の ID が小さいほう。
            .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
    }

    pub fn view(&self) -> SlotView {
        let inner = self.lock();
        let state = if inner.publishing {
            InputState::Publishing
        } else if inner.grace_epoch.is_some() {
            InputState::WaitingReconnect
        } else {
            InputState::Idle
        };
        SlotView {
            state,
            since: inner.state_since,
            video_codec: inner.video_codec,
            audio_codec: inner.audio_codec,
            declared_video: inner.declared_video,
            keyframe_interval_ms: inner.keyframes.range(),
            last_end_reason: inner.last_end_reason,
        }
    }
}

/// 時刻が1秒より大きく戻ったかどうか（32ビットの一周は戻りに数えない）。
fn regressed(previous: Option<u32>, current: u32) -> bool {
    match previous {
        Some(previous) => {
            let back = previous.wrapping_sub(current);
            back > 1000 && back < u32::MAX / 2
        }
        None => false,
    }
}

/// すべての入力の分配。
pub struct Fanout {
    slots: [Slot; 2],
}

impl Default for Fanout {
    fn default() -> Self {
        Self {
            slots: [Slot::new(InputId::Landscape), Slot::new(InputId::Portrait)],
        }
    }
}

impl Fanout {
    pub fn slot(&self, id: InputId) -> &Slot {
        &self.slots[id.index()]
    }

    pub fn slots(&self) -> &[Slot; 2] {
        &self.slots
    }

    /// 全体のメモリ予算を空けるため、滞留がいちばん長い配信先を1つ切る。
    /// 切った配信先の ID を返す。切れるものがなければ `None`。
    pub fn shed_oldest(&self, now: Instant) -> Option<String> {
        loop {
            let (_, destination, queue) = self
                .slots
                .iter()
                .filter_map(|slot| slot.oldest_member(now))
                .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)))?;
            if queue.shed(Overflow::GlobalBudget) {
                return Some(destination);
            }
            // 選んだ直後に閉じられていた。ほかの候補を探す。
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::Budget;
    use crate::media::MessageKind;
    use bytes::Bytes;
    use splitfeed_rtmp::message::{AudioInfo, VideoInfo};
    use std::time::Duration;

    struct Feed {
        budget: Arc<Budget>,
        seq: u64,
        start: Instant,
    }

    impl Feed {
        fn new() -> Self {
            Self {
                budget: Budget::new(1 << 20),
                seq: 0,
                start: Instant::now(),
            }
        }

        fn make(&mut self, kind: MessageKind, tag: u8, at_ms: u64) -> Arc<MediaMessage> {
            self.seq += 1;
            Arc::new(MediaMessage {
                kind,
                seq: self.seq,
                timestamp_ms: at_ms as u32,
                arrived_at: self.start + Duration::from_millis(at_ms),
                is_keyframe: false,
                is_sequence_header: false,
                payload: self.budget.try_charge(Bytes::from(vec![tag; 4])).unwrap(),
            })
        }

        fn video(
            &mut self,
            slot: &Slot,
            tag: u8,
            at_ms: u64,
            key: bool,
            header: bool,
            codec: VideoCodec,
        ) {
            let message = self.make(MessageKind::Video, tag, at_ms);
            slot.publish(
                message,
                Detail::Video(VideoInfo {
                    codec,
                    is_keyframe: key,
                    is_sequence_header: header,
                }),
            );
        }

        fn audio(&mut self, slot: &Slot, tag: u8, at_ms: u64, header: bool) {
            let message = self.make(MessageKind::Audio, tag, at_ms);
            slot.publish(
                message,
                Detail::Audio(AudioInfo {
                    codec: AudioCodec::Aac,
                    is_sequence_header: header,
                }),
            );
        }

        fn metadata(&mut self, slot: &Slot, tag: u8, at_ms: u64) {
            let message = self.make(MessageKind::Metadata, tag, at_ms);
            slot.publish(
                message,
                Detail::Metadata {
                    describes_stream: true,
                },
            );
        }
    }

    fn drain(queue: &DestQueue) -> Vec<u8> {
        let mut tags = Vec::new();
        while let Some(Ok(message)) = queue.try_pop() {
            tags.push(message.payload[0]);
        }
        tags
    }

    fn queue() -> Arc<DestQueue> {
        DestQueue::new(1 << 16, Duration::from_millis(1500))
    }

    const H264: VideoCodec = VideoCodec::H264;

    #[test]
    fn destination_present_from_the_start_gets_everything() {
        let slot = Slot::new(InputId::Landscape);
        let mut feed = Feed::new();
        let q = queue();
        slot.begin_session().unwrap();
        slot.attach("a", Arc::clone(&q), feed.start).unwrap();
        feed.metadata(&slot, 1, 0);
        feed.video(&slot, 2, 0, false, true, H264);
        feed.audio(&slot, 3, 0, true);
        feed.video(&slot, 4, 0, true, false, H264);
        feed.audio(&slot, 5, 10, false);
        feed.video(&slot, 6, 33, false, false, H264);
        assert_eq!(drain(&q), vec![1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn late_joiner_gets_saved_setup_then_starts_at_keyframe() {
        let slot = Slot::new(InputId::Landscape);
        let mut feed = Feed::new();
        slot.begin_session().unwrap();
        feed.metadata(&slot, 1, 0);
        feed.video(&slot, 2, 0, false, true, H264);
        feed.audio(&slot, 3, 0, true);
        feed.video(&slot, 4, 0, true, false, H264);
        let q = queue();
        slot.attach("a", Arc::clone(&q), feed.start).unwrap();
        feed.video(&slot, 5, 33, false, false, H264);
        feed.audio(&slot, 6, 40, false);
        feed.video(&slot, 7, 66, true, false, H264);
        feed.audio(&slot, 8, 70, false);
        feed.video(&slot, 9, 100, false, false, H264);
        // 説明 → 映像の設定 → 音声の設定 → キーフレーム以降
        assert_eq!(drain(&q), vec![1, 2, 3, 7, 8, 9]);
    }

    /// 覚えておいた設定は届いたのが昔でも、入れた時点から滞留時間を数える。
    #[test]
    fn saved_setup_is_not_stale_when_handed_to_a_late_joiner() {
        let slot = Slot::new(InputId::Landscape);
        let mut feed = Feed::new();
        slot.begin_session().unwrap();
        feed.video(&slot, 1, 0, false, true, H264);
        let q = queue();
        let much_later = feed.start + Duration::from_secs(600);
        slot.attach("a", Arc::clone(&q), much_later).unwrap();
        assert_eq!(q.check_age(much_later + Duration::from_millis(100)), None);
        assert_eq!(
            q.stats(much_later + Duration::from_millis(100)).oldest_age,
            Duration::from_millis(100)
        );
        assert_eq!(drain(&q), vec![1]);
    }

    #[test]
    fn audio_only_stream_resumes_at_next_audio() {
        let slot = Slot::new(InputId::Landscape);
        let mut feed = Feed::new();
        slot.begin_session().unwrap();
        feed.audio(&slot, 1, 0, true);
        feed.audio(&slot, 2, 10, false);
        let q = queue();
        slot.attach("a", Arc::clone(&q), feed.start).unwrap();
        feed.audio(&slot, 3, 20, false);
        assert_eq!(drain(&q), vec![1, 3]);
    }

    #[test]
    fn unverified_codec_or_missing_setup_cannot_join_midway() {
        let slot = Slot::new(InputId::Landscape);
        let mut feed = Feed::new();
        slot.begin_session().unwrap();
        feed.video(&slot, 1, 0, true, false, VideoCodec::Enhanced(*b"hvc1"));
        let q = queue();
        assert_eq!(
            slot.attach("a", Arc::clone(&q), feed.start),
            Err(AttachError::Resync(Resync::CodecUnverified))
        );
        feed.video(&slot, 2, 33, true, false, VideoCodec::Enhanced(*b"hvc1"));
        assert!(drain(&q).is_empty());

        // H.264 だが設定をまだ受け取っていない
        let slot = Slot::new(InputId::Landscape);
        slot.begin_session().unwrap();
        feed.video(&slot, 1, 0, true, false, H264);
        assert_eq!(
            slot.attach("a", queue(), feed.start),
            Err(AttachError::Resync(Resync::MissingInitData))
        );

        // 入力の先頭からいる配信先は、確認できていない方式でも全部受け取る
        let slot = Slot::new(InputId::Landscape);
        slot.begin_session().unwrap();
        let q = queue();
        slot.attach("a", Arc::clone(&q), feed.start).unwrap();
        feed.video(&slot, 7, 0, true, false, VideoCodec::Enhanced(*b"av01"));
        assert_eq!(drain(&q), vec![7]);
    }

    #[test]
    fn reconnecting_input_restarts_attached_destinations_from_the_top() {
        let slot = Slot::new(InputId::Landscape);
        let mut feed = Feed::new();
        let first = slot.begin_session().unwrap();
        assert_eq!(slot.begin_session(), Err(SlotBusy));
        let q = queue();
        feed.video(&slot, 1, 0, false, true, H264);
        slot.attach("a", Arc::clone(&q), feed.start).unwrap();
        assert_eq!(drain(&q), vec![1]);

        let lost = slot.input_lost("publisher_closed");
        assert_eq!(lost, first);
        assert_eq!(slot.view().state, InputState::WaitingReconnect);
        assert_eq!(
            *slot.phase().borrow(),
            Phase::Active {
                epoch: first,
                generation: 0
            }
        );

        let second = slot.begin_session().unwrap();
        assert!(second > first);
        // 古い見張りは何もしない
        assert!(!slot.expire_grace(lost));
        feed.video(&slot, 2, 0, false, false, H264);
        assert_eq!(drain(&q), vec![2], "no keyframe wait after a fresh start");

        let lost = slot.input_lost("publisher_closed");
        assert!(slot.expire_grace(lost));
        assert_eq!(slot.view().state, InputState::Idle);
        assert_eq!(*slot.phase().borrow(), Phase::Idle);
        assert_eq!(feed.budget.used(), 0, "saved setup is released");
        assert_eq!(
            slot.attach("a", queue(), feed.start),
            Err(AttachError::NoInput)
        );
        slot.begin_session().unwrap();
        assert!(matches!(
            *slot.phase().borrow(),
            Phase::Active { generation: 1, .. }
        ));
    }

    #[test]
    fn overflowing_destination_is_dropped_from_fanout_only() {
        let slot = Slot::new(InputId::Landscape);
        let mut feed = Feed::new();
        slot.begin_session().unwrap();
        let slow = DestQueue::new(8, Duration::from_millis(1500));
        let fast = queue();
        slot.attach("slow", Arc::clone(&slow), feed.start).unwrap();
        slot.attach("fast", Arc::clone(&fast), feed.start).unwrap();
        for i in 0..5 {
            feed.video(&slot, i, u64::from(i), i == 0, false, H264);
        }
        assert_eq!(drain(&fast), vec![0, 1, 2, 3, 4]);
        assert!(matches!(slow.try_pop(), Some(Err(Overflow::Bytes))));
    }

    #[test]
    fn shed_picks_longest_wait_then_smallest_id() {
        let fanout = Fanout::default();
        let mut feed = Feed::new();
        let landscape = fanout.slot(InputId::Landscape);
        let portrait = fanout.slot(InputId::Portrait);
        landscape.begin_session().unwrap();
        portrait.begin_session().unwrap();
        let (b, a, c) = (queue(), queue(), queue());
        landscape.attach("b", Arc::clone(&b), feed.start).unwrap();
        portrait.attach("a", Arc::clone(&a), feed.start).unwrap();
        landscape.attach("c", Arc::clone(&c), feed.start).unwrap();
        feed.video(landscape, 1, 0, true, false, H264);
        feed.video(portrait, 1, 0, true, false, H264);
        // c だけ先頭を取り出して、滞留を短くする
        c.try_pop();
        feed.video(landscape, 2, 500, false, false, H264);
        let now = feed.start + Duration::from_millis(600);
        assert_eq!(fanout.shed_oldest(now).as_deref(), Some("a"));
        assert_eq!(fanout.shed_oldest(now).as_deref(), Some("b"));
        assert_eq!(fanout.shed_oldest(now).as_deref(), Some("c"));
        assert_eq!(fanout.shed_oldest(now), None);
    }

    #[test]
    fn counts_timestamp_regressions_but_not_wraparound() {
        assert!(!regressed(None, 5));
        assert!(!regressed(Some(100), 90));
        assert!(regressed(Some(5000), 100));
        assert!(!regressed(Some(u32::MAX - 10), 20));
    }
}
