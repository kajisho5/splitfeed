//! コメント翻訳の差し込み口。
//!
//! 中継の心臓部とは別の系統で動く。心臓部はこの部品を呼ばないし、この部品も心臓部を呼ばない。
//! 翻訳が遅れても、止まっても、映像と音声の送信は待たされない。
//!
//! このバージョンには、実際の翻訳サービスとの連携は入っていない。つなぐ先の決まりごと
//! （通信の形、認証、送ってよいデータ）が確かめられていないため、推測では作らない。
//! 入っているのは、差し替えられる境界（[`adapter::Translator`]）、上限付きの待ち行列と係
//! （[`Service`]）、テスト用の代役（[`stub::StubTranslator`]）まで。
//!
//! コメントの本文は、記録にも計測値にも入れない。

pub mod adapter;
mod queue;
pub mod stub;
mod worker;

pub use adapter::{Job, TranslateError, Translator};
pub use queue::{Fallback, Limits, Metrics, Outcome};
pub use worker::{Service, Ticket};
