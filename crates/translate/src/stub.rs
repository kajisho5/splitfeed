//! テスト用の代役。本物の翻訳サービスの代わりに、遅れ・失敗・回数制限を起こせる。

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::adapter::{Job, TranslateError, Translator};

/// 代役の、次の1回の振る舞い。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// `[言語] 原文` の形で返す。
    Reply,
    Fail(TranslateError),
    /// いつまでも返事をしない。
    Hang,
}

#[derive(Debug)]
pub struct StubTranslator {
    /// 先に決めておいた振る舞い。尽きたら `fallback` を繰り返す。
    script: Mutex<VecDeque<Step>>,
    fallback: Step,
    delay: Duration,
    calls: AtomicU64,
}

impl StubTranslator {
    /// いつも返事をする代役。
    pub fn replying() -> Self {
        Self::always(Step::Reply)
    }

    /// いつも同じ振る舞いをする代役。
    pub fn always(step: Step) -> Self {
        Self {
            script: Mutex::new(VecDeque::new()),
            fallback: step,
            delay: Duration::ZERO,
            calls: AtomicU64::new(0),
        }
    }

    /// 最初の何回かの振る舞いを決める。
    pub fn with_script(mut self, steps: impl IntoIterator<Item = Step>) -> Self {
        self.script = Mutex::new(steps.into_iter().collect());
        self
    }

    /// 返事の前に置く間。
    pub fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// 呼ばれた回数。
    pub fn calls(&self) -> u64 {
        self.calls.load(Ordering::Relaxed)
    }
}

impl Translator for StubTranslator {
    fn id(&self) -> &str {
        "stub"
    }

    async fn translate(&self, job: &Job) -> Result<String, TranslateError> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let step = self
            .script
            .lock()
            .expect("stub script lock")
            .pop_front()
            .unwrap_or_else(|| self.fallback.clone());
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        match step {
            Step::Reply => Ok(format!("[{}] {}", job.target_lang, job.text)),
            Step::Fail(error) => Err(error),
            Step::Hang => std::future::pending().await,
        }
    }
}

impl<T: Translator> Translator for std::sync::Arc<T> {
    fn id(&self) -> &str {
        T::id(self)
    }

    async fn translate(&self, job: &Job) -> Result<String, TranslateError> {
        T::translate(self, job).await
    }
}
