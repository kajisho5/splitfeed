//! 翻訳係。待ち行列から1つずつ取り出して、翻訳サービスを呼ぶ。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::{Notify, oneshot};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::adapter::{Job, TranslateError, Translator};
use crate::queue::{Fallback, Key, Limits, Metrics, Outcome, State, Submitted};

/// やり直す前に置く間（1回目・2回目…と延ばす）。
const RETRY_PAUSE: Duration = Duration::from_millis(200);

struct Shared<T> {
    translator: T,
    limits: Limits,
    config_version: u64,
    state: Mutex<State>,
    wake: Notify,
}

impl<T> Shared<T> {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().expect("translate state lock")
    }
}

/// 翻訳の結果を待つ札。
pub struct Ticket(TicketInner);

enum TicketInner {
    Done(Outcome),
    Waiting(oneshot::Receiver<Outcome>),
}

impl Ticket {
    /// 結果が出るまで待つ。翻訳できなかったときは、原文のまま出す理由が返る。
    pub async fn outcome(self) -> Outcome {
        match self.0 {
            TicketInner::Done(outcome) => outcome,
            TicketInner::Waiting(receiver) => receiver
                .await
                .unwrap_or(Outcome::Original(Fallback::Stopped)),
        }
    }
}

/// 翻訳の受付。
pub struct Service<T: Translator> {
    shared: Arc<Shared<T>>,
    workers: JoinSet<()>,
}

impl<T: Translator> Service<T> {
    /// 翻訳係を起動する。tokio の実行環境の中で呼ぶこと。
    /// `config_version` は翻訳の設定を変えるたびに増やす番号（古い結果を使い回さないため）。
    pub fn start(translator: T, limits: Limits, config_version: u64) -> Self {
        let shared = Arc::new(Shared {
            translator,
            limits,
            config_version,
            state: Mutex::new(State::default()),
            wake: Notify::new(),
        });
        let mut workers = JoinSet::new();
        for _ in 0..shared.limits.workers.max(1) {
            workers.spawn(work(Arc::clone(&shared)));
        }
        Self { shared, workers }
    }

    /// コメントを1つ頼む。待たずに戻る（待ち行列がいっぱいなら、いちばん古いものが捨てられる）。
    pub fn submit(&self, job: Job) -> Ticket {
        let key = Key {
            job,
            provider: self.shared.translator.id().to_owned(),
            config_version: self.shared.config_version,
        };
        let submitted = self
            .shared
            .state()
            .submit(key, &self.shared.limits, Instant::now());
        match submitted {
            Submitted::Done(outcome) => Ticket(TicketInner::Done(outcome)),
            Submitted::Waiting { ticket, wake } => {
                if wake {
                    self.shared.wake.notify_one();
                }
                Ticket(TicketInner::Waiting(ticket))
            }
        }
    }

    pub fn metrics(&self) -> Metrics {
        self.shared.state().metrics.clone()
    }

    /// 止める。待っているものには「止められた」と答え、翻訳係が終わるのを待つ。
    pub async fn shutdown(mut self) {
        self.shared.state().stop();
        self.shared.wake.notify_waiters();
        self.workers.shutdown().await;
    }
}

async fn work<T: Translator>(shared: Arc<Shared<T>>) {
    loop {
        // 先に待つ用意をしてから列を見る（見たあとに入った合図を取りこぼさないため）。
        let woken = shared.wake.notified();
        let next = {
            let mut state = shared.state();
            if state.is_stopped() {
                return;
            }
            state.take()
        };
        match next {
            Some(key) => {
                // ほかにも待っているものがあれば、ほかの係を起こす。
                shared.wake.notify_one();
                run(&shared, key).await;
            }
            None => woken.await,
        }
    }
}

async fn run<T: Translator>(shared: &Shared<T>, key: Key) {
    let limits = &shared.limits;
    let mut attempt = 0;
    loop {
        let started = Instant::now();
        shared.state().metrics.executed += 1;
        let result =
            tokio::time::timeout(limits.timeout, shared.translator.translate(&key.job)).await;
        let now = Instant::now();
        let elapsed = u64::try_from(now.duration_since(started).as_millis()).unwrap_or(u64::MAX);
        let retryable = match result {
            Ok(Ok(text)) => {
                let mut state = shared.state();
                state.metrics.responses += 1;
                state.metrics.response_ms_total += elapsed;
                state.succeeded(&key, text, limits, now);
                return;
            }
            Ok(Err(TranslateError::InvalidResponse)) => {
                let mut state = shared.state();
                state.metrics.responses += 1;
                state.metrics.response_ms_total += elapsed;
                state.failed(&key, Fallback::InvalidResponse, limits, now);
                return;
            }
            Ok(Err(TranslateError::RateLimited { retry_after })) => {
                let mut state = shared.state();
                state.metrics.responses += 1;
                state.metrics.response_ms_total += elapsed;
                state.rate_limited(retry_after, limits, now);
                if retry_after.is_some() {
                    // 待つ時間を知らされた。係をふさがずに、このコメントは原文のまま出す。
                    state.failed(&key, Fallback::RateLimited, limits, now);
                    return;
                }
                Fallback::RateLimited
            }
            Ok(Err(TranslateError::Transient)) => {
                let mut state = shared.state();
                state.metrics.responses += 1;
                state.metrics.response_ms_total += elapsed;
                Fallback::Failed
            }
            // 時間切れ。
            Err(_) => Fallback::Failed,
        };
        if attempt >= limits.retries {
            shared
                .state()
                .failed(&key, retryable, limits, Instant::now());
            return;
        }
        attempt += 1;
        shared.state().metrics.retries += 1;
        tokio::time::sleep(RETRY_PAUSE * attempt).await;
        if shared.state().is_stopped() {
            return;
        }
    }
}
