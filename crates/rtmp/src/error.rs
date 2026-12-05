use thiserror::Error;

/// 解析で見つかる不正。どれも「その接続を閉じる理由」になる。
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RtmpError {
    #[error("unsupported RTMP version {0}")]
    UnsupportedVersion(u8),
    #[error("message of {len} bytes exceeds the limit of {max} bytes")]
    MessageTooLarge { len: u32, max: u32 },
    #[error("invalid chunk size {0}")]
    InvalidChunkSize(u32),
    #[error("too many chunk streams (limit {0})")]
    TooManyChunkStreams(usize),
    #[error("chunk stream {0} used a short header before any full header")]
    MissingChunkHeader(u32),
    #[error("chunk stream {0} started a new header in the middle of a message")]
    HeaderInsideMessage(u32),
    #[error("unfinished messages exceed the limit of {max} bytes")]
    TooMuchUnfinished { max: u64 },
    #[error("malformed {0}")]
    Malformed(&'static str),
    #[error("AMF0 value nested deeper than {0} levels")]
    AmfTooDeep(usize),
    #[error("unsupported AMF0 type marker {0:#04x}")]
    AmfUnsupportedType(u8),
}
