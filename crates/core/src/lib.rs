//! 中継の心臓部。
//!
//! OBS などから受けた RTMP を、映像と音声を作り直さずに複数の配信先へ同時に送る。
//! 画面や翻訳は一切呼ばない。外へ見せるのは次の3つだけ。
//!
//! - [`Relay::send`]：命令を送る（返事を待たずに戻る）
//! - [`Relay::snapshot`]：1秒ごとに書き出す「状態の写し」
//! - [`Relay::events`]：直近の出来事
//!
//! 1か所の配信先の不調がほかを止めないよう、配信先ごとに待ち行列と送信係を分けている。
//! 分配する側（[`fanout`]）は、どの配信先の送信も待たない。

pub mod backoff;
pub mod budget;
pub mod command;
pub mod events;
pub mod fanout;
pub mod media;
pub mod model;
pub mod probe;
pub mod queue;
pub mod record;
pub mod session;
pub mod snapshot;
pub mod tls;

mod ingest;
mod relay;
mod worker;

pub use command::{Command, CommandError, DestinationStart};
pub use model::{
    ConfigError, DestinationConfig, DestinationState, InputConfig, InputId, Limits, ReasonCode,
    RelayConfig, Scheme, Secret, StartPolicy,
};
pub use relay::Relay;
pub use snapshot::Snapshot;
