//! 分配する1つのメッセージ。作ったあとは書き換えない。

use std::time::Instant;

use splitfeed_rtmp::message::{AudioInfo, VideoInfo, type_id};

use crate::budget::Payload;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    Video,
    Audio,
    /// データメッセージ（ストリームの説明など）。
    Metadata,
}

impl MessageKind {
    /// RTMP のメッセージ種別番号。
    pub fn type_id(self) -> u8 {
        match self {
            MessageKind::Video => type_id::VIDEO,
            MessageKind::Audio => type_id::AUDIO,
            MessageKind::Metadata => type_id::DATA_AMF0,
        }
    }
}

#[derive(Debug)]
pub struct MediaMessage {
    pub kind: MessageKind,
    /// 入力順の通し番号。
    pub seq: u64,
    /// 入力の時刻。書き換えない。
    pub timestamp_ms: u32,
    /// 滞留時間の計算用。
    pub arrived_at: Instant,
    /// 確認済みコーデックでだけ信用する。
    pub is_keyframe: bool,
    pub is_sequence_header: bool,
    /// 読み取り専用。参照で共有する。
    pub payload: Payload,
}

/// 分配のときにだけ使う、種別ごとの見分け結果。
#[derive(Debug, Clone, Copy)]
pub enum Detail {
    Video(VideoInfo),
    Audio(AudioInfo),
    Metadata {
        /// ストリームの説明（onMetaData）かどうか。
        describes_stream: bool,
    },
}
