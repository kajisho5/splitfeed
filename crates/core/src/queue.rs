//! 配信先ごとの待ち行列。
//!
//! 上限は2つ。合計バイト数（初期値 32 MiB）と、いちばん古いメッセージの滞留時間（初期値 1.5 秒）。
//! どちらかに達したら、この待ち行列の中身を全部捨てて「あふれた」印を付ける。
//! メッセージを1つずつ間引くことはしない（途中を抜くと映像が壊れるため）。
//! 入れる側（分配）は決して待たない。取り出す側（送信係）だけが待つ。

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

use crate::media::MediaMessage;
use crate::model::ReasonCode;

/// あふれた理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overflow {
    Bytes,
    Age,
    /// 全体のメモリ予算を空けるために切られた。
    GlobalBudget,
}

impl Overflow {
    pub fn reason(self) -> ReasonCode {
        match self {
            Overflow::Bytes => ReasonCode::QueueBytesExceeded,
            Overflow::Age => ReasonCode::QueueAgeExceeded,
            Overflow::GlobalBudget => ReasonCode::GlobalMemoryBudget,
        }
    }
}

/// 入れた結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Push {
    Queued,
    /// 受け付けていない（閉じている）。
    Closed,
    Overflowed(Overflow),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QueueStats {
    pub bytes: u64,
    pub messages: usize,
    /// いちばん古いメッセージが待っている時間。
    pub oldest_age: Duration,
    /// あふれた回数（開き直しても消えない）。
    pub overflow_count: u64,
}

#[derive(Debug)]
pub struct DestQueue {
    inner: Mutex<Inner>,
    wake: Notify,
    /// あふれたことを、書き込みの途中の送信係にも知らせる。
    overflow_wake: Notify,
    max_bytes: u64,
    max_age: Duration,
}

#[derive(Debug, Default)]
struct Inner {
    /// （待ち行列に入れた時刻, メッセージ）。滞留時間は入れた時刻から数える。
    /// 途中から入る配信先に渡す「覚えておいた設定」は、届いた時刻が古いため。
    items: VecDeque<(Instant, Arc<MediaMessage>)>,
    bytes: u64,
    accepting: bool,
    overflow: Option<Overflow>,
    overflow_count: u64,
}

impl Inner {
    fn overflow(&mut self, reason: Overflow) {
        self.items.clear();
        self.bytes = 0;
        self.accepting = false;
        self.overflow = Some(reason);
        self.overflow_count += 1;
    }
}

impl DestQueue {
    pub fn new(max_bytes: u64, max_age: Duration) -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::new(Inner::default()),
            wake: Notify::new(),
            overflow_wake: Notify::new(),
            max_bytes,
            max_age,
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("queue lock")
    }

    /// 空にして、受け付けを始める。
    pub fn open(&self) {
        let mut inner = self.lock();
        inner.items.clear();
        inner.bytes = 0;
        inner.overflow = None;
        inner.accepting = true;
    }

    /// 受け付けをやめる。入っている分は残す（送り切るため）。
    pub fn close(&self) {
        self.lock().accepting = false;
        self.wake.notify_one();
    }

    /// 入っている分を捨てる。
    pub fn clear(&self) {
        let mut inner = self.lock();
        inner.items.clear();
        inner.bytes = 0;
    }

    /// メッセージを入れる。待たない。`now` は入れた時刻（滞留時間の起点）。
    pub fn push(&self, message: Arc<MediaMessage>, now: Instant) -> Push {
        let outcome = {
            let mut inner = self.lock();
            if !inner.accepting {
                return Push::Closed;
            }
            let len = message.payload.len() as u64;
            let too_old = inner
                .items
                .front()
                .is_some_and(|(queued_at, _)| now.saturating_duration_since(*queued_at) > self.max_age);
            if too_old {
                inner.overflow(Overflow::Age);
                Push::Overflowed(Overflow::Age)
            } else if inner.bytes + len > self.max_bytes {
                inner.overflow(Overflow::Bytes);
                Push::Overflowed(Overflow::Bytes)
            } else {
                inner.bytes += len;
                inner.items.push_back((now, message));
                Push::Queued
            }
        };
        self.wake.notify_one();
        if matches!(outcome, Push::Overflowed(_)) {
            self.overflow_wake.notify_waiters();
        }
        outcome
    }

    /// 外から「あふれた」ことにする（全体のメモリ予算を空けるとき）。
    /// 受け付け中でなければ何もしない。
    pub fn shed(&self, reason: Overflow) -> bool {
        let shed = {
            let mut inner = self.lock();
            if inner.accepting {
                inner.overflow(reason);
                true
            } else {
                false
            }
        };
        if shed {
            self.wake.notify_one();
            self.overflow_wake.notify_waiters();
        }
        shed
    }

    /// 入力が止まっていても滞留時間の上限を見逃さないための点検。
    pub fn check_age(&self, now: Instant) -> Option<Overflow> {
        let overflowed = {
            let mut inner = self.lock();
            let too_old = inner.accepting
                && inner.items.front().is_some_and(|(queued_at, _)| {
                    now.saturating_duration_since(*queued_at) > self.max_age
                });
            if too_old {
                inner.overflow(Overflow::Age);
            }
            too_old
        };
        if overflowed {
            self.wake.notify_one();
            self.overflow_wake.notify_waiters();
            Some(Overflow::Age)
        } else {
            None
        }
    }

    /// 先頭を取り出す。空なら待つ。あふれていたらその理由を返す。
    pub async fn pop(&self) -> Result<Arc<MediaMessage>, Overflow> {
        loop {
            if let Some(result) = self.try_pop() {
                return result;
            }
            self.wake.notified().await;
        }
    }

    /// あふれるまで待って、その理由を返す。
    /// 送信係が書き込みの途中でも、あふれたらすぐ切れるようにするためのもの。
    pub async fn overflowed(&self) -> Overflow {
        loop {
            // 先に待ち受けを登録してから確かめる。確かめた直後の知らせを見逃さないため。
            let notified = self.overflow_wake.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if let Some(reason) = self.lock().overflow {
                return reason;
            }
            notified.await;
        }
    }

    /// 先頭を取り出す。待たない。空なら `None`。
    pub fn try_pop(&self) -> Option<Result<Arc<MediaMessage>, Overflow>> {
        let mut inner = self.lock();
        if let Some(reason) = inner.overflow {
            return Some(Err(reason));
        }
        let (_, message) = inner.items.pop_front()?;
        inner.bytes -= message.payload.len() as u64;
        Some(Ok(message))
    }

    pub fn stats(&self, now: Instant) -> QueueStats {
        let inner = self.lock();
        QueueStats {
            bytes: inner.bytes,
            messages: inner.items.len(),
            oldest_age: inner
                .items
                .front()
                .map(|(queued_at, _)| now.saturating_duration_since(*queued_at))
                .unwrap_or_default(),
            overflow_count: inner.overflow_count,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::Budget;
    use crate::media::MessageKind;
    use bytes::Bytes;

    fn message(budget: &Arc<Budget>, len: usize, at: Instant) -> Arc<MediaMessage> {
        Arc::new(MediaMessage {
            kind: MessageKind::Video,
            seq: 0,
            timestamp_ms: 0,
            arrived_at: at,
            is_keyframe: false,
            is_sequence_header: false,
            payload: budget.try_charge(Bytes::from(vec![0u8; len])).unwrap(),
        })
    }

    #[test]
    fn byte_limit_drops_everything_and_closes() {
        let budget = Budget::new(10_000);
        let queue = DestQueue::new(100, Duration::from_secs(10));
        let now = Instant::now();
        assert_eq!(queue.push(message(&budget, 10, now), now), Push::Closed);
        queue.open();
        assert_eq!(queue.push(message(&budget, 60, now), now), Push::Queued);
        assert_eq!(queue.push(message(&budget, 40, now), now), Push::Queued);
        assert_eq!(budget.used(), 100);
        assert_eq!(
            queue.push(message(&budget, 1, now), now),
            Push::Overflowed(Overflow::Bytes)
        );
        // 待ち行列が持っていた参照はすべて手放されている。
        assert_eq!(budget.used(), 0);
        assert_eq!(queue.stats(now).bytes, 0);
        assert_eq!(queue.stats(now).overflow_count, 1);
        assert_eq!(queue.push(message(&budget, 1, now), now), Push::Closed);
        assert!(matches!(queue.try_pop(), Some(Err(Overflow::Bytes))));
        queue.open();
        assert!(queue.try_pop().is_none());
        assert_eq!(queue.stats(now).overflow_count, 1);
    }

    #[test]
    fn age_limit_is_checked_on_push_and_on_inspection() {
        let budget = Budget::new(10_000);
        let queue = DestQueue::new(1000, Duration::from_millis(1500));
        let start = Instant::now();
        queue.open();
        queue.push(message(&budget, 10, start), start);
        let later = start + Duration::from_millis(1500);
        assert_eq!(queue.push(message(&budget, 10, later), later), Push::Queued);
        let too_late = start + Duration::from_millis(1501);
        assert_eq!(
            queue.push(message(&budget, 10, too_late), too_late),
            Push::Overflowed(Overflow::Age)
        );
        assert_eq!(budget.used(), 0);

        queue.open();
        queue.push(message(&budget, 10, start), start);
        assert_eq!(queue.check_age(later), None);
        assert_eq!(queue.check_age(too_late), Some(Overflow::Age));
        assert_eq!(queue.check_age(too_late), None);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn close_keeps_items_for_draining() {
        let budget = Budget::new(10_000);
        let queue = DestQueue::new(1000, Duration::from_secs(10));
        let now = Instant::now();
        queue.open();
        queue.push(message(&budget, 10, now), now);
        queue.close();
        assert_eq!(queue.push(message(&budget, 10, now), now), Push::Closed);
        assert!(matches!(queue.try_pop(), Some(Ok(_))));
        assert!(queue.try_pop().is_none());
        assert!(!queue.shed(Overflow::GlobalBudget));
    }

    #[tokio::test]
    async fn pop_waits_for_push_and_for_overflow() {
        let budget = Budget::new(10_000);
        let queue = DestQueue::new(100, Duration::from_secs(10));
        queue.open();
        let waiter = {
            let queue = Arc::clone(&queue);
            tokio::spawn(async move { queue.pop().await.map(|m| m.payload.len()) })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        let now = Instant::now();
        queue.push(message(&budget, 7, now), now);
        assert_eq!(waiter.await.unwrap(), Ok(7));

        let waiter = {
            let queue = Arc::clone(&queue);
            tokio::spawn(async move { queue.pop().await.map(|m| m.payload.len()) })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(queue.shed(Overflow::GlobalBudget));
        assert_eq!(waiter.await.unwrap(), Err(Overflow::GlobalBudget));
    }

    #[tokio::test]
    async fn overflow_is_announced_to_a_busy_worker() {
        let budget = Budget::new(10_000);
        let queue = DestQueue::new(10, Duration::from_secs(10));
        queue.open();
        let watcher = {
            let queue = Arc::clone(&queue);
            tokio::spawn(async move { queue.overflowed().await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!watcher.is_finished());
        let now = Instant::now();
        queue.push(message(&budget, 11, now), now);
        assert_eq!(watcher.await.unwrap(), Overflow::Bytes);
        // すでにあふれているなら、すぐ返る。
        assert_eq!(queue.overflowed().await, Overflow::Bytes);
    }
}
