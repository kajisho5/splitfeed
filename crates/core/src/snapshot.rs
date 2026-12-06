//! 状態の写し。心臓部が1秒ごとに書き出し、画面や翻訳はこれを読むだけ。
//! キーや URL の中身は入らない。

use serde::Serialize;

use crate::model::{InputId, ReasonCode};

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    /// 写しを作った時刻（1970年からのミリ秒）。
    pub at_unix_ms: u64,
    /// 心臓部が起動してからの時間。
    pub uptime_ms: u64,
    pub relay: RelayView,
    pub memory: MemoryView,
    pub inputs: Vec<InputView>,
    pub destinations: Vec<DestinationView>,
    /// 録画。録っている入力と、失敗して止まった入力のぶんだけ。
    pub recordings: Vec<RecordingView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RecordingView {
    pub input: InputId,
    /// `starting` / `recording` / `failed`
    pub state: &'static str,
    /// 失敗して止まった理由。
    pub reason: Option<ReasonCode>,
    /// 置いたフォルダ。
    pub dir: String,
    pub file_name: String,
    pub started_unix_ms: u64,
    /// ファイルに書いた量。
    pub written_bytes: u64,
    /// 録画の先頭からの時間（映像と音声の時刻の差。まだ何も書いていなければ 0）。
    pub position_ms: u64,
    pub queue_bytes: u64,
    pub queue_age_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RelayView {
    /// 受付中かどうか。
    pub accepting: bool,
    /// 受付を始められなかった理由（ポートが使用中など）。
    pub listen_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemoryView {
    /// いま抱えている映像・音声の中身の合計。
    pub payload_bytes: u64,
    /// その上限。
    pub budget_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct InputView {
    pub id: InputId,
    /// `idle` / `publishing` / `waiting_reconnect`
    pub state: &'static str,
    pub since_unix_ms: Option<u64>,
    /// 直近1秒の受信量（ビット毎秒）。
    pub bitrate_bps: u64,
    pub received_bytes: u64,
    pub messages: u64,
    pub last_message_unix_ms: Option<u64>,
    /// 直近に入力が終わった理由。
    pub last_end_reason: Option<&'static str>,
    pub video_codec: Option<String>,
    /// キーフレームの見分けを確認できている方式かどうか。
    pub video_codec_verified: Option<bool>,
    pub audio_codec: Option<String>,
    /// 送り手が名乗った映像の幅と高さ（中身を解析した値ではない）。
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// 送り手が名乗った1秒あたりのコマ数。
    pub framerate: Option<f64>,
    /// 直近のキーフレームの間隔のうち、いちばん短いものと長いもの（時刻を読んだ実測）。
    pub keyframe_interval_min_ms: Option<u32>,
    pub keyframe_interval_max_ms: Option<u32>,
    pub timestamp_regressions: u64,
    pub ignored_messages: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct LastError {
    pub code: ReasonCode,
    pub at_unix_ms: u64,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DestinationView {
    pub id: String,
    pub name: String,
    pub input: InputId,
    /// `disabled` / `idle` / `held` / `needs_key` / `connecting` / `live` / `backoff` /
    /// `needs_attention` / `needs_resync` / `stopping`
    pub state: &'static str,
    /// 要確認・要再同期の理由。
    pub reason: Option<ReasonCode>,
    /// 再接続待ちの残り時間。
    pub retry_in_ms: Option<u64>,
    /// 再接続待ちが何回目か。
    pub attempt: Option<u32>,
    pub since_unix_ms: u64,
    pub last_connected_unix_ms: Option<u64>,
    pub sent_bytes: u64,
    /// 直近1秒の送信量（ビット毎秒）。
    pub send_rate_bps: u64,
    pub queue_bytes: u64,
    pub queue_age_ms: u64,
    pub reconnects: u64,
    /// 待ち行列があふれた回数。
    pub overflow_count: u64,
    pub last_error: Option<LastError>,
}
