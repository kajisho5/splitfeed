//! メッセージの種別と、命令・制御メッセージの読み書き、映像と音声の見分け。
//!
//! 映像と音声は先頭の数バイトしか見ない。符号化データそのものは読まないし、書き換えない。

use crate::RtmpError;
use crate::amf0::{self, Value};

/// メッセージの種別番号。
pub mod type_id {
    pub const SET_CHUNK_SIZE: u8 = 1;
    pub const ABORT: u8 = 2;
    pub const ACKNOWLEDGEMENT: u8 = 3;
    pub const USER_CONTROL: u8 = 4;
    pub const WINDOW_ACK_SIZE: u8 = 5;
    pub const SET_PEER_BANDWIDTH: u8 = 6;
    pub const AUDIO: u8 = 8;
    pub const VIDEO: u8 = 9;
    pub const DATA_AMF3: u8 = 15;
    pub const COMMAND_AMF3: u8 = 17;
    pub const DATA_AMF0: u8 = 18;
    pub const COMMAND_AMF0: u8 = 20;
    pub const AGGREGATE: u8 = 22;
}

/// 命令（connect、publish、_result、onStatus など）。
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    pub name: String,
    pub transaction_id: f64,
    /// 名前と番号のあとに続く値。
    pub args: Vec<Value>,
}

impl Command {
    pub fn new(name: &str, transaction_id: f64, args: Vec<Value>) -> Self {
        Self {
            name: name.to_owned(),
            transaction_id,
            args,
        }
    }

    /// AMF0 の命令メッセージの中身にする。
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        amf0::encode(&Value::String(self.name.clone()), &mut out);
        amf0::encode(&Value::Number(self.transaction_id), &mut out);
        for arg in &self.args {
            amf0::encode(arg, &mut out);
        }
        out
    }

    /// 命令メッセージ（AMF0 または AMF3 の包み）を読む。
    pub fn decode(message_type: u8, payload: &[u8]) -> Result<Self, RtmpError> {
        let body = match message_type {
            type_id::COMMAND_AMF0 => payload,
            // AMF3 の命令は、先頭の1バイト（0）のあとが AMF0 になっている。
            type_id::COMMAND_AMF3 => match payload.split_first() {
                Some((0, rest)) => rest,
                _ => return Err(RtmpError::Malformed("AMF3 command (unsupported encoding)")),
            },
            _ => return Err(RtmpError::Malformed("command (wrong message type)")),
        };
        let mut values = amf0::decode_all(body)?.into_iter().peekable();
        let Some(Value::String(name)) = values.next() else {
            return Err(RtmpError::Malformed("command (missing name)"));
        };
        // 番号を付けない知らせもある（ffmpeg の受け手が返す `onFCPublish` など）。
        // そのときは番号 0 として扱い、続く値はそのまま残す。
        let transaction_id = match values.peek() {
            Some(Value::Number(id)) => {
                let id = *id;
                values.next();
                id
            }
            _ => 0.0,
        };
        Ok(Self {
            name,
            transaction_id,
            args: values.collect(),
        })
    }

    /// `onStatus` や `_result` の情報オブジェクトから `code` を取り出す。
    pub fn status_code(&self) -> Option<&str> {
        self.args.iter().find_map(|v| v.get("code")?.as_str())
    }

    /// `onStatus` の情報オブジェクトから `level` を取り出す。
    pub fn status_level(&self) -> Option<&str> {
        self.args.iter().find_map(|v| v.get("level")?.as_str())
    }
}

/// 4バイトの数値1つだけの制御メッセージ（チャンクの大きさ、確認応答など）を読む。
pub fn decode_u32(payload: &[u8]) -> Result<u32, RtmpError> {
    let bytes: [u8; 4] = payload
        .get(..4)
        .and_then(|b| b.try_into().ok())
        .ok_or(RtmpError::Malformed("control message (too short)"))?;
    Ok(u32::from_be_bytes(bytes))
}

/// 「相手が送ってよい帯域」を知らせる制御メッセージの中身。
pub fn set_peer_bandwidth(size: u32, limit_type: u8) -> [u8; 5] {
    let mut out = [0u8; 5];
    out[..4].copy_from_slice(&size.to_be_bytes());
    out[4] = limit_type;
    out
}

/// 利用者制御メッセージ「ストリーム開始」の中身。
pub fn user_control_stream_begin(stream_id: u32) -> [u8; 6] {
    let mut out = [0u8; 6];
    out[2..].copy_from_slice(&stream_id.to_be_bytes());
    out
}

/// データメッセージ（種別 18）が、ストリームの説明（メタデータ）かどうか。
pub fn is_metadata(payload: &[u8]) -> bool {
    let mut buf = payload;
    matches!(
        amf0::decode(&mut buf),
        Ok(Value::String(name)) if name == "@setDataFrame" || name == "onMetaData"
    )
}

/// 送り手が説明（メタデータ）で名乗った映像の形。中身を解析した値ではない。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DeclaredVideo {
    pub width: u32,
    pub height: u32,
    /// 1秒あたりのコマ数。書かれていなければ `None`。
    pub framerate: Option<f64>,
}

/// ストリームの説明から、幅・高さ・コマ数を読む。読めなければ `None`。
pub fn declared_video(payload: &[u8]) -> Option<DeclaredVideo> {
    let values = amf0::decode_all(payload).ok()?;
    let table = values
        .iter()
        .find(|value| matches!(value, Value::Object(_) | Value::EcmaArray(_)))?;
    let size = |key: &str| {
        let number = table.get(key)?.as_f64()?;
        (number.is_finite() && (1.0..=65_535.0).contains(&number)).then_some(number as u32)
    };
    let framerate = table
        .get("framerate")
        .and_then(Value::as_f64)
        .filter(|rate| rate.is_finite() && (0.0..=1000.0).contains(rate) && *rate > 0.0);
    Some(DeclaredVideo {
        width: size("width")?,
        height: size("height")?,
        framerate,
    })
}

/// 映像の符号化方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoCodec {
    /// H.264（従来の RTMP の書き方）。
    H264,
    /// 従来の書き方の、H.264 以外。数字は方式の番号。
    Legacy(u8),
    /// Enhanced RTMP の書き方（HEVC、AV1 など）。4文字の方式名。
    Enhanced([u8; 4]),
}

impl VideoCodec {
    /// キーフレームの見分けをテストで確認できている方式かどうか。
    /// 確認できていない方式では、途中から入り直す位置を決められない。
    pub fn is_verified(self) -> bool {
        matches!(self, VideoCodec::H264)
    }

    /// 画面やログに出す名前。
    pub fn label(self) -> String {
        match self {
            VideoCodec::H264 => "H.264".to_owned(),
            VideoCodec::Legacy(id) => format!("legacy codec {id}"),
            VideoCodec::Enhanced(fourcc) => String::from_utf8_lossy(&fourcc).into_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoInfo {
    pub codec: VideoCodec,
    /// ここから再生を始められる絵かどうか（確認済みの方式でだけ信用する）。
    pub is_keyframe: bool,
    /// 方式の設定（シーケンスヘッダー）かどうか。
    pub is_sequence_header: bool,
}

/// 映像メッセージの先頭を見て、方式とキーフレームかどうかを見分ける。
pub fn inspect_video(payload: &[u8]) -> Option<VideoInfo> {
    let first = *payload.first()?;
    if first & 0x80 != 0 {
        // Enhanced RTMP：上位ビットが立ち、絵の種類が3ビット、包みの種類が4ビット。
        let fourcc: [u8; 4] = payload.get(1..5)?.try_into().ok()?;
        let frame_type = (first >> 4) & 0x07;
        let packet_type = first & 0x0f;
        return Some(VideoInfo {
            codec: VideoCodec::Enhanced(fourcc),
            is_keyframe: frame_type == 1 && packet_type != 0,
            is_sequence_header: packet_type == 0,
        });
    }
    let frame_type = first >> 4;
    let codec_id = first & 0x0f;
    if codec_id != 7 {
        return Some(VideoInfo {
            codec: VideoCodec::Legacy(codec_id),
            is_keyframe: frame_type == 1,
            is_sequence_header: false,
        });
    }
    // H.264：2バイト目が 0 なら設定、1 なら絵のデータ。
    let packet_type = *payload.get(1)?;
    Some(VideoInfo {
        codec: VideoCodec::H264,
        is_keyframe: frame_type == 1 && packet_type == 1,
        is_sequence_header: packet_type == 0,
    })
}

/// 音声の符号化方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCodec {
    Aac,
    /// 従来の書き方の、AAC 以外。数字は方式の番号。
    Legacy(u8),
    /// Enhanced RTMP の書き方。4文字の方式名。
    Enhanced([u8; 4]),
}

impl AudioCodec {
    pub fn label(self) -> String {
        match self {
            AudioCodec::Aac => "AAC".to_owned(),
            AudioCodec::Legacy(id) => format!("legacy codec {id}"),
            AudioCodec::Enhanced(fourcc) => String::from_utf8_lossy(&fourcc).into_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AudioInfo {
    pub codec: AudioCodec,
    pub is_sequence_header: bool,
}

/// 音声メッセージの先頭を見て、方式と設定かどうかを見分ける。
pub fn inspect_audio(payload: &[u8]) -> Option<AudioInfo> {
    let first = *payload.first()?;
    match first >> 4 {
        10 => Some(AudioInfo {
            codec: AudioCodec::Aac,
            is_sequence_header: *payload.get(1)? == 0,
        }),
        9 => {
            let fourcc: [u8; 4] = payload.get(1..5)?.try_into().ok()?;
            Some(AudioInfo {
                codec: AudioCodec::Enhanced(fourcc),
                is_sequence_header: first & 0x0f == 0,
            })
        }
        other => Some(AudioInfo {
            codec: AudioCodec::Legacy(other),
            is_sequence_header: false,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_round_trip() {
        let command = Command::new(
            "publish",
            5.0,
            vec![Value::Null, Value::string("key"), Value::string("live")],
        );
        let wire = command.encode();
        assert_eq!(
            Command::decode(type_id::COMMAND_AMF0, &wire).unwrap(),
            command
        );
        let mut amf3 = vec![0];
        amf3.extend_from_slice(&wire);
        assert_eq!(
            Command::decode(type_id::COMMAND_AMF3, &amf3).unwrap(),
            command
        );
        assert!(Command::decode(type_id::COMMAND_AMF3, &[3, 1]).is_err());
        assert!(Command::decode(type_id::COMMAND_AMF0, &[0x05]).is_err());

        // 番号のない知らせ
        let mut bare = Vec::new();
        amf0::encode(&Value::string("onFCPublish"), &mut bare);
        let notice = Command::decode(type_id::COMMAND_AMF0, &bare).unwrap();
        assert_eq!(
            (notice.name.as_str(), notice.transaction_id),
            ("onFCPublish", 0.0)
        );
        amf0::encode(&Value::Null, &mut bare);
        let notice = Command::decode(type_id::COMMAND_AMF0, &bare).unwrap();
        assert_eq!(notice.args, vec![Value::Null]);
    }

    #[test]
    fn status_fields() {
        let command = Command::new(
            "onStatus",
            0.0,
            vec![
                Value::Null,
                Value::object([
                    ("level", Value::string("error")),
                    ("code", Value::string("NetStream.Publish.BadName")),
                ]),
            ],
        );
        assert_eq!(command.status_code(), Some("NetStream.Publish.BadName"));
        assert_eq!(command.status_level(), Some("error"));
    }

    #[test]
    fn video_inspection() {
        let key = inspect_video(&[0x17, 1, 0, 0, 0]).unwrap();
        assert_eq!(key.codec, VideoCodec::H264);
        assert!(key.is_keyframe && !key.is_sequence_header);
        let header = inspect_video(&[0x17, 0, 0, 0, 0]).unwrap();
        assert!(!header.is_keyframe && header.is_sequence_header);
        let inter = inspect_video(&[0x27, 1, 0, 0, 0]).unwrap();
        assert!(!inter.is_keyframe && !inter.is_sequence_header);
        // H.264 なのに2バイト目がない
        assert_eq!(inspect_video(&[0x17]), None);
        assert_eq!(inspect_video(&[]), None);

        let hevc = inspect_video(&[0x91, b'h', b'v', b'c', b'1', 0]).unwrap();
        assert_eq!(hevc.codec, VideoCodec::Enhanced(*b"hvc1"));
        assert!(!hevc.codec.is_verified());
        assert!(VideoCodec::H264.is_verified());
        let other = inspect_video(&[0x12]).unwrap();
        assert_eq!(other.codec, VideoCodec::Legacy(2));
    }

    #[test]
    fn audio_inspection() {
        let header = inspect_audio(&[0xaf, 0, 0x12, 0x10]).unwrap();
        assert_eq!(header.codec, AudioCodec::Aac);
        assert!(header.is_sequence_header);
        assert!(!inspect_audio(&[0xaf, 1, 0x21]).unwrap().is_sequence_header);
        assert_eq!(inspect_audio(&[0xaf]), None);
        assert_eq!(inspect_audio(&[0x2f]).unwrap().codec, AudioCodec::Legacy(2));
        let opus = inspect_audio(&[0x90, b'O', b'p', b'u', b's']).unwrap();
        assert_eq!(opus.codec, AudioCodec::Enhanced(*b"Opus"));
    }

    #[test]
    fn metadata_detection() {
        let mut wire = Vec::new();
        amf0::encode(&Value::string("@setDataFrame"), &mut wire);
        amf0::encode(&Value::string("onMetaData"), &mut wire);
        assert!(is_metadata(&wire));
        let mut other = Vec::new();
        amf0::encode(&Value::string("onTextData"), &mut other);
        assert!(!is_metadata(&other));
        assert!(!is_metadata(&[]));
    }

    #[test]
    fn control_payloads() {
        assert_eq!(decode_u32(&[0, 0, 0x10, 0]).unwrap(), 4096);
        assert!(decode_u32(&[0, 0]).is_err());
        assert_eq!(set_peer_bandwidth(5_000_000, 2), [0, 0x4c, 0x4b, 0x40, 2]);
        assert_eq!(user_control_stream_begin(1), [0, 0, 0, 0, 0, 1]);
    }

    #[test]
    fn declared_video_is_read_from_metadata() {
        let mut payload = Vec::new();
        amf0::encode(&Value::string("@setDataFrame"), &mut payload);
        amf0::encode(&Value::string("onMetaData"), &mut payload);
        amf0::encode(
            &Value::EcmaArray(vec![
                ("width".to_owned(), Value::Number(1080.0)),
                ("height".to_owned(), Value::Number(1920.0)),
                ("framerate".to_owned(), Value::Number(60.0)),
            ]),
            &mut payload,
        );
        assert_eq!(
            declared_video(&payload),
            Some(DeclaredVideo {
                width: 1080,
                height: 1920,
                framerate: Some(60.0)
            })
        );

        // 幅や高さがない・おかしい説明は読まない。
        let mut odd = Vec::new();
        amf0::encode(&Value::string("onMetaData"), &mut odd);
        amf0::encode(
            &Value::object([
                ("width", Value::Number(f64::NAN)),
                ("height", Value::Number(720.0)),
            ]),
            &mut odd,
        );
        assert_eq!(declared_video(&odd), None);
        assert_eq!(declared_video(&[0xff, 0x00]), None);
    }
}
