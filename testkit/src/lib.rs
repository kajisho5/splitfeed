//! テスト用の道具。
//!
//! - [`destination::FakeDestination`]：偽の配信先。受け取ったメッセージを記録し、
//!   読むのを止める・切断する・キーを拒否する、を起こせる。
//! - [`publisher::Publisher`]：OBS の代わりに入力を送る、作り物の送り手。
//! - [`ffmpeg`]・[`flv`]：本物の送り手（ffmpeg）を使うテストのための補助。
//! - [`tls`]：RTMPS のテスト用の証明書。

pub mod destination;
pub mod ffmpeg;
pub mod flv;
pub mod publisher;
pub mod tls;

use bytes::Bytes;

/// やりとりした1つのメッセージ（種別・時刻・中身）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub type_id: u8,
    pub timestamp: u32,
    pub payload: Bytes,
}

impl Recorded {
    /// 映像のキーフレーム（H.264 の従来の書き方）かどうか。
    pub fn is_h264_keyframe(&self) -> bool {
        self.type_id == 9
            && self.payload.len() >= 2
            && self.payload[0] == 0x17
            && self.payload[1] == 1
    }

    /// 映像または音声かどうか。
    pub fn is_media(&self) -> bool {
        matches!(self.type_id, 8 | 9)
    }
}
