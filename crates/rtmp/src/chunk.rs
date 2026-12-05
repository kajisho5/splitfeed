//! チャンクの組み立てと分解。
//!
//! RTMP は1つのメッセージを「チャンク」という小さな切れ端に分けて送る。
//! [`ChunkDecoder`] は受け取ったバイト列からメッセージを組み立て、
//! [`ChunkEncoder`] はメッセージをチャンクに分けて書き出す。
//!
//! 壊れた入力や悪意のある入力でメモリを使い切らないよう、
//! メッセージの大きさ、同時に使えるチャンクストリームの数、
//! 組み立て途中のメッセージの合計に上限を設けている。

use std::collections::HashMap;

use bytes::{Buf, Bytes, BytesMut};

use crate::RtmpError;

/// 取り決め前のチャンクの大きさ。
pub const DEFAULT_CHUNK_SIZE: u32 = 128;
/// 取り決められるチャンクの大きさの上限（最上位ビットは 0 でなければならない）。
pub const MAX_CHUNK_SIZE: u32 = 0x7fff_ffff;

/// 時刻の欄がこの値のとき、続く4バイトに本当の時刻が入る。
const EXTENDED_TIMESTAMP: u32 = 0x00ff_ffff;
/// 組み立て途中のメッセージ用に最初に確保する量の上限。
/// 相手が名乗った長さをそのまま信じて確保しないためのもの。
const INITIAL_RESERVE: usize = 64 * 1024;

/// 組み立て終わった1つのメッセージ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawMessage {
    pub chunk_stream_id: u32,
    pub type_id: u8,
    pub stream_id: u32,
    pub timestamp: u32,
    pub payload: Bytes,
}

/// 分解のときの上限。
#[derive(Debug, Clone, Copy)]
pub struct DecoderLimits {
    /// 1メッセージの最大バイト数。
    pub max_message_size: u32,
    /// 同時に使えるチャンクストリームの数。
    pub max_chunk_streams: usize,
}

impl Default for DecoderLimits {
    fn default() -> Self {
        Self {
            max_message_size: 16 * 1024 * 1024,
            max_chunk_streams: 64,
        }
    }
}

#[derive(Debug, Default)]
struct StreamState {
    timestamp: u32,
    delta: u32,
    length: u32,
    type_id: u8,
    stream_id: u32,
    extended: bool,
    partial: Option<BytesMut>,
}

/// 受け取ったバイト列をメッセージに組み立てる。
#[derive(Debug)]
pub struct ChunkDecoder {
    chunk_size: u32,
    limits: DecoderLimits,
    streams: HashMap<u32, StreamState>,
    input: BytesMut,
    /// いま読んでいるチャンクの（チャンクストリーム番号, 残りバイト数）。
    current: Option<(u32, usize)>,
    /// 組み立て途中のメッセージが名乗っている長さの合計。
    unfinished: u64,
}

impl ChunkDecoder {
    pub fn new(limits: DecoderLimits) -> Self {
        Self {
            chunk_size: DEFAULT_CHUNK_SIZE,
            limits,
            streams: HashMap::new(),
            input: BytesMut::new(),
            current: None,
            unfinished: 0,
        }
    }

    /// 相手から「チャンクの大きさを変える」と知らされたときに呼ぶ。
    pub fn set_chunk_size(&mut self, size: u32) -> Result<(), RtmpError> {
        if size == 0 || size > MAX_CHUNK_SIZE {
            return Err(RtmpError::InvalidChunkSize(size));
        }
        self.chunk_size = size;
        Ok(())
    }

    pub fn chunk_size(&self) -> u32 {
        self.chunk_size
    }

    /// 相手から「このチャンクストリームの途中のメッセージを捨てる」と知らされたときに呼ぶ。
    pub fn abort(&mut self, chunk_stream_id: u32) {
        if let Some(state) = self.streams.get_mut(&chunk_stream_id)
            && state.partial.take().is_some()
        {
            self.unfinished -= u64::from(state.length);
        }
    }

    /// 受け取ったバイト列を足す。
    pub fn push(&mut self, data: &[u8]) {
        self.input.extend_from_slice(data);
    }

    /// まだメッセージになっていない、手元のバイト数。
    pub fn buffered(&self) -> usize {
        self.input.len()
    }

    fn unfinished_limit(&self) -> u64 {
        u64::from(self.limits.max_message_size) * 2
    }

    /// 組み立て終わったメッセージを1つ取り出す。足りなければ `None`。
    ///
    /// エラーを返したあとは、この分解器を使い続けてはいけない（接続を閉じる）。
    pub fn next_message(&mut self) -> Result<Option<RawMessage>, RtmpError> {
        loop {
            if let Some((csid, remaining)) = self.current {
                if self.input.is_empty() {
                    return Ok(None);
                }
                let take = remaining.min(self.input.len());
                let state = self
                    .streams
                    .get_mut(&csid)
                    .expect("current chunk refers to a known chunk stream");
                let partial = state
                    .partial
                    .as_mut()
                    .expect("current chunk has a message in progress");
                partial.extend_from_slice(&self.input[..take]);
                self.input.advance(take);
                if take < remaining {
                    self.current = Some((csid, remaining - take));
                    return Ok(None);
                }
                self.current = None;
                if partial.len() == state.length as usize {
                    let payload = state.partial.take().expect("checked above").freeze();
                    self.unfinished -= u64::from(state.length);
                    return Ok(Some(RawMessage {
                        chunk_stream_id: csid,
                        type_id: state.type_id,
                        stream_id: state.stream_id,
                        timestamp: state.timestamp,
                        payload,
                    }));
                }
                continue;
            }

            let Some(empty_message) = self.read_header()? else {
                return Ok(None);
            };
            if let Some(message) = empty_message {
                return Ok(Some(message));
            }
        }
    }

    /// チャンクの頭（ヘッダー）を1つ読む。
    ///
    /// - `Ok(None)`：バイトが足りない（何も消費していない）。
    /// - `Ok(Some(None))`：頭を読み終え、`self.current` を設定した。
    /// - `Ok(Some(Some(m)))`：長さ 0 のメッセージだったので、その場で完成した。
    fn read_header(&mut self) -> Result<Option<Option<RawMessage>>, RtmpError> {
        let buf = &self.input[..];
        let Some(&first) = buf.first() else {
            return Ok(None);
        };
        let fmt = first >> 6;
        let (csid, basic_len) = match first & 0x3f {
            0 => {
                let Some(&b) = buf.get(1) else {
                    return Ok(None);
                };
                (64 + u32::from(b), 2)
            }
            1 => {
                if buf.len() < 3 {
                    return Ok(None);
                }
                (64 + u32::from(buf[1]) + (u32::from(buf[2]) << 8), 3)
            }
            n => (u32::from(n), 1),
        };
        let header_len = match fmt {
            0 => 11,
            1 => 7,
            2 => 3,
            _ => 0,
        };
        if buf.len() < basic_len + header_len {
            return Ok(None);
        }
        let header = &buf[basic_len..basic_len + header_len];

        let known = self.streams.get(&csid);
        if fmt != 0 && known.is_none() {
            return Err(RtmpError::MissingChunkHeader(csid));
        }
        let in_message = known.is_some_and(|s| s.partial.is_some());
        if in_message && fmt != 3 {
            return Err(RtmpError::HeaderInsideMessage(csid));
        }

        let field = if fmt <= 2 {
            Some(be24(&header[0..3]))
        } else {
            None
        };
        let extended = match field {
            Some(value) => value == EXTENDED_TIMESTAMP,
            None => known.expect("fmt 3 requires a known stream").extended,
        };
        let total_len = basic_len + header_len + if extended { 4 } else { 0 };
        if buf.len() < total_len {
            return Ok(None);
        }
        let time_value = if extended {
            let at = basic_len + header_len;
            u32::from_be_bytes(buf[at..at + 4].try_into().expect("4 bytes"))
        } else {
            field.unwrap_or(0)
        };

        // ここから先は状態を書き換える。必要なバイトはすべて手元にある。
        let (new_length, new_type, new_stream) = match fmt {
            0 => (
                Some(be24(&header[3..6])),
                Some(header[6]),
                Some(u32::from_le_bytes(
                    header[7..11].try_into().expect("4 bytes"),
                )),
            ),
            1 => (Some(be24(&header[3..6])), Some(header[6]), None),
            _ => (None, None, None),
        };

        if !in_message {
            let length = new_length.unwrap_or_else(|| known.expect("checked above").length);
            if length > self.limits.max_message_size {
                return Err(RtmpError::MessageTooLarge {
                    len: length,
                    max: self.limits.max_message_size,
                });
            }
            if self.unfinished + u64::from(length) > self.unfinished_limit() {
                return Err(RtmpError::TooMuchUnfinished {
                    max: self.unfinished_limit(),
                });
            }
            if known.is_none() && self.streams.len() >= self.limits.max_chunk_streams {
                return Err(RtmpError::TooManyChunkStreams(
                    self.limits.max_chunk_streams,
                ));
            }
        }

        self.input.advance(total_len);
        let chunk_size = self.chunk_size as usize;
        let state = self.streams.entry(csid).or_default();

        if in_message {
            // 続きのチャンク。時刻は最初のチャンクで決まっているので読み飛ばすだけ。
            let partial_len = state.partial.as_ref().expect("in_message").len();
            let remaining = state.length as usize - partial_len;
            self.current = Some((csid, remaining.min(chunk_size)));
            return Ok(Some(None));
        }

        state.extended = extended;
        match fmt {
            0 => {
                state.timestamp = time_value;
                // 仕様：この後に頭なし（種類3）で新しいメッセージが来たら、
                // 差分はこの時刻と同じ値として扱う。
                state.delta = time_value;
            }
            1 | 2 => {
                state.delta = time_value;
                state.timestamp = state.timestamp.wrapping_add(time_value);
            }
            _ => {
                state.timestamp = state.timestamp.wrapping_add(state.delta);
            }
        }
        if let Some(length) = new_length {
            state.length = length;
        }
        if let Some(type_id) = new_type {
            state.type_id = type_id;
        }
        if let Some(stream_id) = new_stream {
            state.stream_id = stream_id;
        }

        if state.length == 0 {
            return Ok(Some(Some(RawMessage {
                chunk_stream_id: csid,
                type_id: state.type_id,
                stream_id: state.stream_id,
                timestamp: state.timestamp,
                payload: Bytes::new(),
            })));
        }

        let length = state.length as usize;
        state.partial = Some(BytesMut::with_capacity(length.min(INITIAL_RESERVE)));
        self.unfinished += u64::from(state.length);
        self.current = Some((csid, length.min(chunk_size)));
        Ok(Some(None))
    }
}

fn be24(bytes: &[u8]) -> u32 {
    (u32::from(bytes[0]) << 16) | (u32::from(bytes[1]) << 8) | u32::from(bytes[2])
}

/// メッセージをチャンクに分けて書き出す。
///
/// 最初のチャンクには必ず完全な頭（種類0）を付け、続きは頭なし（種類3）にする。
#[derive(Debug, Clone)]
pub struct ChunkEncoder {
    chunk_size: u32,
}

impl Default for ChunkEncoder {
    fn default() -> Self {
        Self {
            chunk_size: DEFAULT_CHUNK_SIZE,
        }
    }
}

impl ChunkEncoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// これから書き出すチャンクの大きさを変える。
    /// 相手には別途「チャンクの大きさを変える」メッセージで知らせること。
    pub fn set_chunk_size(&mut self, size: u32) -> Result<(), RtmpError> {
        if size == 0 || size > MAX_CHUNK_SIZE {
            return Err(RtmpError::InvalidChunkSize(size));
        }
        self.chunk_size = size;
        Ok(())
    }

    pub fn chunk_size(&self) -> u32 {
        self.chunk_size
    }

    /// 1メッセージを `out` の末尾へ書き足す。
    ///
    /// `chunk_stream_id` は 2〜65599。`payload` は 16,777,215 バイト以下。
    pub fn encode(
        &self,
        out: &mut Vec<u8>,
        chunk_stream_id: u32,
        type_id: u8,
        stream_id: u32,
        timestamp: u32,
        payload: &[u8],
    ) {
        assert!(
            (2..=65_599).contains(&chunk_stream_id),
            "chunk stream id out of range"
        );
        assert!(payload.len() <= 0x00ff_ffff, "payload too large for RTMP");

        let extended = timestamp >= EXTENDED_TIMESTAMP;
        let field = if extended {
            EXTENDED_TIMESTAMP
        } else {
            timestamp
        };
        let chunk_size = self.chunk_size as usize;
        out.reserve(payload.len() + 16 + (payload.len() / chunk_size) * 7);

        write_basic_header(out, 0, chunk_stream_id);
        out.extend_from_slice(&field.to_be_bytes()[1..]);
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes()[1..]);
        out.push(type_id);
        out.extend_from_slice(&stream_id.to_le_bytes());
        if extended {
            out.extend_from_slice(&timestamp.to_be_bytes());
        }

        let mut chunks = payload.chunks(chunk_size);
        if let Some(first) = chunks.next() {
            out.extend_from_slice(first);
        }
        for chunk in chunks {
            write_basic_header(out, 3, chunk_stream_id);
            if extended {
                out.extend_from_slice(&timestamp.to_be_bytes());
            }
            out.extend_from_slice(chunk);
        }
    }
}

fn write_basic_header(out: &mut Vec<u8>, fmt: u8, csid: u32) {
    match csid {
        2..=63 => out.push((fmt << 6) | csid as u8),
        64..=319 => {
            out.push(fmt << 6);
            out.push((csid - 64) as u8);
        }
        _ => {
            let rest = csid - 64;
            out.push((fmt << 6) | 1);
            out.push((rest & 0xff) as u8);
            out.push((rest >> 8) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode_all(decoder: &mut ChunkDecoder, wire: &[u8], step: usize) -> Vec<RawMessage> {
        let mut out = Vec::new();
        for piece in wire.chunks(step.max(1)) {
            decoder.push(piece);
            while let Some(message) = decoder.next_message().unwrap() {
                out.push(message);
            }
        }
        out
    }

    fn pattern(len: usize, seed: u8) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
            .collect()
    }

    #[test]
    fn round_trip_at_every_split() {
        let encoder = ChunkEncoder::new();
        let mut wire = Vec::new();
        let a = pattern(300, 1);
        let b = pattern(5, 2);
        encoder.encode(&mut wire, 6, 9, 1, 1000, &a);
        encoder.encode(&mut wire, 4, 8, 1, 1010, &b);
        encoder.encode(&mut wire, 3, 20, 0, 0, &[]);
        for step in [1, 2, 3, 7, 128, 129, wire.len()] {
            let mut decoder = ChunkDecoder::new(DecoderLimits::default());
            let messages = decode_all(&mut decoder, &wire, step);
            assert_eq!(messages.len(), 3, "step {step}");
            assert_eq!(messages[0].payload, a);
            assert_eq!(messages[0].timestamp, 1000);
            assert_eq!(messages[0].type_id, 9);
            assert_eq!(messages[0].stream_id, 1);
            assert_eq!(messages[1].payload, b);
            assert_eq!(messages[1].chunk_stream_id, 4);
            assert!(messages[2].payload.is_empty());
            assert_eq!(decoder.buffered(), 0);
        }
    }

    #[test]
    fn round_trip_extended_timestamp_and_large_ids() {
        let mut encoder = ChunkEncoder::new();
        encoder.set_chunk_size(100).unwrap();
        for csid in [2, 63, 64, 319, 320, 65_599] {
            let mut wire = Vec::new();
            let body = pattern(450, 9);
            encoder.encode(&mut wire, csid, 9, 7, 0x0123_4567, &body);
            let mut decoder = ChunkDecoder::new(DecoderLimits::default());
            decoder.set_chunk_size(100).unwrap();
            let messages = decode_all(&mut decoder, &wire, 3);
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].chunk_stream_id, csid);
            assert_eq!(messages[0].timestamp, 0x0123_4567);
            assert_eq!(messages[0].stream_id, 7);
            assert_eq!(messages[0].payload, body);
        }
    }

    #[test]
    fn interleaved_chunk_streams() {
        // 映像の途中に音声が挟まる並び。
        let mut wire = Vec::new();
        // 映像：長さ 200、最初の 128 バイト
        wire.extend_from_slice(&[0x06, 0, 0, 10, 0, 0, 200, 9, 1, 0, 0, 0]);
        let video = pattern(200, 3);
        wire.extend_from_slice(&video[..128]);
        // 音声：長さ 4
        wire.extend_from_slice(&[0x04, 0, 0, 12, 0, 0, 4, 8, 1, 0, 0, 0, 1, 2, 3, 4]);
        // 映像の続き
        wire.push(0xc6);
        wire.extend_from_slice(&video[128..]);
        let mut decoder = ChunkDecoder::new(DecoderLimits::default());
        let messages = decode_all(&mut decoder, &wire, 5);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0].type_id, 8);
        assert_eq!(&messages[0].payload[..], &[1, 2, 3, 4]);
        assert_eq!(messages[1].type_id, 9);
        assert_eq!(messages[1].payload, video);
    }

    #[test]
    fn compressed_headers_carry_timestamps_forward() {
        let mut wire = Vec::new();
        // 種類0：時刻 100、長さ 2
        wire.extend_from_slice(&[0x04, 0, 0, 100, 0, 0, 2, 8, 1, 0, 0, 0, 0xaa, 0xbb]);
        // 種類1：差分 20、長さ 1
        wire.extend_from_slice(&[0x44, 0, 0, 20, 0, 0, 1, 8, 0xcc]);
        // 種類2：差分 5
        wire.extend_from_slice(&[0x84, 0, 0, 5, 0xdd]);
        // 種類3：前と同じ差分
        wire.extend_from_slice(&[0xc4, 0xee]);
        let mut decoder = ChunkDecoder::new(DecoderLimits::default());
        let messages = decode_all(&mut decoder, &wire, 1);
        let times: Vec<u32> = messages.iter().map(|m| m.timestamp).collect();
        assert_eq!(times, vec![100, 120, 125, 130]);
        assert!(messages.iter().all(|m| m.stream_id == 1 && m.type_id == 8));
    }

    #[test]
    fn rejects_oversized_message_before_buffering() {
        let mut decoder = ChunkDecoder::new(DecoderLimits {
            max_message_size: 1000,
            max_chunk_streams: 8,
        });
        decoder.push(&[0x06, 0, 0, 0, 0, 0x03, 0xe9, 9, 1, 0, 0, 0]);
        assert_eq!(
            decoder.next_message(),
            Err(RtmpError::MessageTooLarge {
                len: 1001,
                max: 1000
            })
        );
    }

    #[test]
    fn rejects_short_header_on_unknown_stream() {
        let mut decoder = ChunkDecoder::new(DecoderLimits::default());
        decoder.push(&[0xc5, 1, 2, 3]);
        assert_eq!(
            decoder.next_message(),
            Err(RtmpError::MissingChunkHeader(5))
        );
    }

    #[test]
    fn rejects_new_header_inside_message() {
        let mut decoder = ChunkDecoder::new(DecoderLimits::default());
        let mut wire = vec![0x06, 0, 0, 0, 0, 0, 200, 9, 1, 0, 0, 0];
        wire.extend_from_slice(&[0u8; 128]);
        wire.extend_from_slice(&[0x06, 0, 0, 0, 0, 0, 200, 9, 1, 0, 0, 0]);
        decoder.push(&wire);
        assert_eq!(
            decoder.next_message(),
            Err(RtmpError::HeaderInsideMessage(6))
        );
    }

    #[test]
    fn limits_chunk_streams() {
        let mut decoder = ChunkDecoder::new(DecoderLimits {
            max_message_size: 1000,
            max_chunk_streams: 2,
        });
        // 3本のチャンクストリームで、長さ1のメッセージを順に送る。
        decoder.push(&[0x03, 0, 0, 0, 0, 0, 1, 9, 1, 0, 0, 0, 0xff]);
        decoder.push(&[0x04, 0, 0, 0, 0, 0, 1, 9, 1, 0, 0, 0, 0xff]);
        decoder.push(&[0x05, 0, 0, 0, 0, 0, 1, 9, 1, 0, 0, 0, 0xff]);
        assert!(decoder.next_message().unwrap().is_some());
        assert!(decoder.next_message().unwrap().is_some());
        assert_eq!(
            decoder.next_message(),
            Err(RtmpError::TooManyChunkStreams(2))
        );
    }

    #[test]
    fn limits_unfinished_bytes() {
        let mut decoder = ChunkDecoder::new(DecoderLimits {
            max_message_size: 1000,
            max_chunk_streams: 8,
        });
        // 長さ 1000 のメッセージを、最初のチャンクだけ送って止める。3本目で上限（2000）を超える。
        let mut wire = Vec::new();
        for csid in [3u8, 4, 5] {
            wire.extend_from_slice(&[csid, 0, 0, 0, 0, 0x03, 0xe8, 9, 1, 0, 0, 0]);
            wire.extend_from_slice(&[0u8; 128]);
        }
        decoder.push(&wire);
        assert_eq!(
            decoder.next_message(),
            Err(RtmpError::TooMuchUnfinished { max: 2000 })
        );
    }

    #[test]
    fn abort_discards_partial_message() {
        let mut decoder = ChunkDecoder::new(DecoderLimits::default());
        let mut wire = vec![0x06, 0, 0, 0, 0, 0, 200, 9, 1, 0, 0, 0];
        wire.extend_from_slice(&[7u8; 128]);
        decoder.push(&wire);
        assert_eq!(decoder.next_message(), Ok(None));
        decoder.abort(6);
        // 同じチャンクストリームで新しいメッセージを始められる。
        decoder.push(&[0x06, 0, 0, 0, 0, 0, 1, 9, 1, 0, 0, 0, 0x55]);
        let message = decoder.next_message().unwrap().unwrap();
        assert_eq!(&message.payload[..], &[0x55]);
    }

    #[test]
    fn chunk_size_bounds() {
        let mut decoder = ChunkDecoder::new(DecoderLimits::default());
        assert!(decoder.set_chunk_size(0).is_err());
        assert!(decoder.set_chunk_size(0x8000_0000).is_err());
        assert!(decoder.set_chunk_size(MAX_CHUNK_SIZE).is_ok());
    }

    /// 決まった種から作ったでたらめなバイト列を流しても、止まらず、上限を超えて抱え込まない。
    #[test]
    fn random_input_never_panics_or_hoards() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..2000 {
            let limits = DecoderLimits {
                max_message_size: 4096,
                max_chunk_streams: 8,
            };
            let mut decoder = ChunkDecoder::new(limits);
            let len = (next() % 600) as usize;
            let data: Vec<u8> = (0..len).map(|_| next() as u8).collect();
            let mut produced = 0usize;
            'feed: for piece in data.chunks(1 + (next() % 40) as usize) {
                decoder.push(piece);
                loop {
                    match decoder.next_message() {
                        Ok(Some(message)) => {
                            assert!(message.payload.len() <= 4096);
                            produced += 1;
                        }
                        Ok(None) => break,
                        Err(_) => break 'feed,
                    }
                }
                assert!(
                    decoder.buffered() <= 17,
                    "only an unfinished header may stay"
                );
            }
            assert!(produced <= len + 1);
        }
    }
}
