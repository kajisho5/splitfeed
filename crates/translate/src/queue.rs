//! 待ち行列・使い回し・遮断の状態。ここは鍵をかけて短く触るだけで、待つ処理は置かない。

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use serde::Serialize;
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::adapter::Job;

/// 上限と初期値（引き継ぎ書 付録7章）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limits {
    /// 待たせておける件数。超えたら、いちばん古いものを捨てる。
    pub queue: usize,
    /// 同時に動かす翻訳係の数。
    pub workers: usize,
    /// 1回の翻訳に待つ時間。
    pub timeout: Duration,
    /// 一時的な失敗のやり直し回数。
    pub retries: u32,
    /// 結果を使い回す時間と件数。
    pub cache_ttl: Duration,
    pub cache_max: usize,
    /// 続けてこの回数失敗したら、しばらく翻訳を止める。
    pub breaker_failures: u32,
    pub breaker_open: Duration,
    /// 回数制限で待つ時間の上限（知らされた時間が長すぎても、これより長くは止めない）。
    pub rate_limit_max_wait: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            queue: 100,
            workers: 4,
            timeout: Duration::from_secs(5),
            retries: 2,
            cache_ttl: Duration::from_secs(5 * 60),
            cache_max: 1000,
            breaker_failures: 5,
            breaker_open: Duration::from_secs(30),
            rate_limit_max_wait: Duration::from_secs(60),
        }
    }
}

/// 翻訳できなかったので、原文のまま出すときの理由。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fallback {
    /// 待ち行列がいっぱいで、古いものとして捨てられた。
    QueueFull,
    /// 時間内に返事がなかった、または一時的な失敗が続いた。
    Failed,
    /// 返事が読めなかった。
    InvalidResponse,
    /// 回数の制限に当たっている。
    RateLimited,
    /// 失敗が続いたので、翻訳を止めている。
    BreakerOpen,
    /// 翻訳の部品が止められた。
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Translated(String),
    /// 原文のまま出す。
    Original(Fallback),
}

/// 計測値。コメントの本文は入らない。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Metrics {
    /// 待っている件数（順番待ち＋翻訳中）。
    pub pending: usize,
    /// 翻訳サービスを呼んだ回数。
    pub executed: u64,
    /// 返事が来た呼び出しの、かかった時間の合計と回数。
    pub response_ms_total: u64,
    pub responses: u64,
    pub cache_hits: u64,
    pub retries: u64,
    pub rate_limited: u64,
    pub failures: u64,
    /// 待ち行列がいっぱいで捨てた件数。
    pub dropped: u64,
    pub breaker_open: bool,
}

/// 使い回しの鍵。原文、言語、サービス、設定のバージョンがすべて同じときだけ同じ結果を返す。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Key {
    pub job: Job,
    pub provider: String,
    pub config_version: u64,
}

pub(crate) enum Submitted {
    /// すぐに答えが出た。
    Done(Outcome),
    /// 待つ。新しく順番待ちに入れたなら `wake` が真。
    Waiting {
        ticket: oneshot::Receiver<Outcome>,
        wake: bool,
    },
}

#[derive(Default)]
pub(crate) struct State {
    /// 順番待ち。古い順。
    queue: VecDeque<Key>,
    /// 順番待ちと翻訳中のもの。同じコメントは1つにまとめ、待っている人を並べる。
    waiters: HashMap<Key, Vec<oneshot::Sender<Outcome>>>,
    cache: HashMap<Key, (String, Instant)>,
    /// 使い回しに入れた順（古いものから捨てるため）。
    cache_order: VecDeque<Key>,
    consecutive_failures: u32,
    breaker_until: Option<Instant>,
    rate_limited_until: Option<Instant>,
    stopped: bool,
    pub metrics: Metrics,
}

impl State {
    pub fn submit(&mut self, key: Key, limits: &Limits, now: Instant) -> Submitted {
        if self.stopped {
            return Submitted::Done(Outcome::Original(Fallback::Stopped));
        }
        if let Some((text, stored)) = self.cache.get(&key) {
            if now.duration_since(*stored) < limits.cache_ttl {
                self.metrics.cache_hits += 1;
                return Submitted::Done(Outcome::Translated(text.clone()));
            }
            self.cache.remove(&key);
            self.cache_order.retain(|other| other != &key);
        }
        let (sender, ticket) = oneshot::channel();
        // 同じコメントがもう待っているなら、そこに並ぶ（翻訳は1回で済ませる）。
        if let Some(waiting) = self.waiters.get_mut(&key) {
            waiting.push(sender);
            return Submitted::Waiting {
                ticket,
                wake: false,
            };
        }
        if self.breaker_is_open(now) {
            return Submitted::Done(Outcome::Original(Fallback::BreakerOpen));
        }
        if self.rate_limited_until.is_some_and(|until| now < until) {
            return Submitted::Done(Outcome::Original(Fallback::RateLimited));
        }
        if self.queue.len() >= limits.queue
            && let Some(oldest) = self.queue.pop_front()
        {
            self.metrics.dropped += 1;
            self.finish(&oldest, Outcome::Original(Fallback::QueueFull));
        }
        self.waiters.insert(key.clone(), vec![sender]);
        self.queue.push_back(key);
        self.metrics.pending = self.waiters.len();
        Submitted::Waiting { ticket, wake: true }
    }

    /// 次に翻訳するものを取り出す。
    pub fn take(&mut self) -> Option<Key> {
        self.queue.pop_front()
    }

    pub fn is_stopped(&self) -> bool {
        self.stopped
    }

    /// 待っている人すべてに答えを渡す。
    fn finish(&mut self, key: &Key, outcome: Outcome) {
        if let Some(waiting) = self.waiters.remove(key) {
            for sender in waiting {
                // 受け取る側がもう待っていなければ、渡さなくてよい。
                let _ = sender.send(outcome.clone());
            }
        }
        self.metrics.pending = self.waiters.len();
    }

    pub fn succeeded(&mut self, key: &Key, text: String, limits: &Limits, now: Instant) {
        self.consecutive_failures = 0;
        self.breaker_until = None;
        self.metrics.breaker_open = false;
        if limits.cache_max > 0 {
            while self.cache.len() >= limits.cache_max {
                match self.cache_order.pop_front() {
                    Some(oldest) => {
                        self.cache.remove(&oldest);
                    }
                    None => break,
                }
            }
            if self
                .cache
                .insert(key.clone(), (text.clone(), now))
                .is_none()
            {
                self.cache_order.push_back(key.clone());
            }
        }
        self.finish(key, Outcome::Translated(text));
    }

    pub fn failed(&mut self, key: &Key, why: Fallback, limits: &Limits, now: Instant) {
        self.metrics.failures += 1;
        self.consecutive_failures += 1;
        if self.consecutive_failures >= limits.breaker_failures {
            self.breaker_until = Some(now + limits.breaker_open);
            self.metrics.breaker_open = true;
        }
        self.finish(key, Outcome::Original(why));
    }

    /// 回数の制限に当たった。知らされた時間（上限つき）だけ、新しい翻訳を受けない。
    pub fn rate_limited(&mut self, wait: Option<Duration>, limits: &Limits, now: Instant) {
        self.metrics.rate_limited += 1;
        if let Some(wait) = wait {
            self.rate_limited_until = Some(now + wait.min(limits.rate_limit_max_wait));
        }
    }

    fn breaker_is_open(&mut self, now: Instant) -> bool {
        match self.breaker_until {
            Some(until) if now < until => true,
            Some(_) => {
                // 時間が来た。次の1件を試しに通す。失敗すれば、また止まる。
                self.breaker_until = None;
                self.metrics.breaker_open = false;
                // 数え直しは成功したときだけ。1つ戻しておくと、試しの1件が失敗すればすぐにまた止まる。
                self.consecutive_failures = self.consecutive_failures.saturating_sub(1);
                false
            }
            None => false,
        }
    }

    /// 止める。待っている人には「止められた」と答える。
    pub fn stop(&mut self) {
        self.stopped = true;
        self.queue.clear();
        let keys: Vec<Key> = self.waiters.keys().cloned().collect();
        for key in keys {
            self.finish(&key, Outcome::Original(Fallback::Stopped));
        }
    }
}
