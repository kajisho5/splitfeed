//! RTMP の解析だけを行う部品。
//!
//! 挨拶（ハンドシェイク）、チャンク、AMF0、メッセージの種別と大きさの検査を扱う。
//! 通信もファイルも触らない。バイト列を受け取り、値を返すだけなので、
//! 壊れた入力で叩くテスト（ファジング）をそのままかけられる。
//! 映像と音声の中身（符号化データ）は読まない。先頭の数バイトで種別を見分けるだけ。

pub mod amf0;
pub mod chunk;
pub mod handshake;
pub mod message;

mod error;

pub use error::RtmpError;
