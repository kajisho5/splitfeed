//! 翻訳サービスとの境界。実際のサービスにつなぐ部品は、この形に合わせて後から足す。

use std::future::Future;
use std::time::Duration;

use thiserror::Error;

/// 翻訳してほしいコメント1つ。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Job {
    pub text: String,
    /// 元の言語（例：`en`）。
    pub source_lang: String,
    /// 訳す先の言語（例：`ja`）。
    pub target_lang: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TranslateError {
    /// 一時的な失敗。やり直してよい。
    #[error("temporary failure")]
    Transient,
    /// 回数の制限に当たった。待つ時間を知らされたなら、それに従う。
    #[error("rate limited")]
    RateLimited { retry_after: Option<Duration> },
    /// 返事が読めない、または中身がおかしい。やり直さない。
    #[error("invalid response")]
    InvalidResponse,
}

/// 翻訳サービスへの窓口。
pub trait Translator: Send + Sync + 'static {
    /// サービスとモデルを表す名前。結果の使い回しを、違うサービスの間で混ぜないために使う。
    fn id(&self) -> &str;

    fn translate(&self, job: &Job) -> impl Future<Output = Result<String, TranslateError>> + Send;
}
