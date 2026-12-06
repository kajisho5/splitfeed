//! 記録と計測。
//!
//! - [`log`]：1行に1件の JSON で、このPCのファイルに書く。1ファイル 10 MiB、最大10ファイル、最長7日
//! - [`metrics`]：このプロセスのメモリと CPU の使用量
//! - [`recorder`]：心臓部の出来事と1分ごとのまとめを、記録に書き続ける
//! - [`report`]：配信レポートの集計と保存、「ここ切り抜き」の印
//! - [`alerts`]：落ちたときに何を知らせるかの判断
//! - [`disk`]：録画を置く場所の空き
//!
//! 映像と音声を運ぶ処理の中では書かない。心臓部が1秒ごとに出す「状態の写し」と出来事を、
//! 別の実行環境で読んで書くだけ。キー、コメントの本文、合い鍵、一回限りのコードは書かない。

pub mod alerts;
pub mod disk;
#[cfg(test)]
mod fixtures;
pub mod log;
pub mod metrics;
pub mod recorder;
pub mod report;

pub use disk::SystemDisk;
pub use log::{LogConfig, LogWriter};
pub use metrics::{ProcessSampler, ProcessUsage};
