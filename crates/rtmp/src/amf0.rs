//! AMF0（RTMP の命令で使う値の書き方）の最小限。
//!
//! 命令（connect、publish など）を読むのと書くのに要る型だけを扱う。
//! 入れ子の深さと要素数に上限を設け、壊れた入力でメモリを使い切らないようにしている。

use crate::RtmpError;

/// 入れ子にできる深さの上限。
pub const MAX_DEPTH: usize = 16;

const NUMBER: u8 = 0x00;
const BOOLEAN: u8 = 0x01;
const STRING: u8 = 0x02;
const OBJECT: u8 = 0x03;
const NULL: u8 = 0x05;
const UNDEFINED: u8 = 0x06;
const ECMA_ARRAY: u8 = 0x08;
const OBJECT_END: u8 = 0x09;
const STRICT_ARRAY: u8 = 0x0a;
const DATE: u8 = 0x0b;
const LONG_STRING: u8 = 0x0c;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number(f64),
    Boolean(bool),
    String(String),
    Object(Vec<(String, Value)>),
    Null,
    Undefined,
    EcmaArray(Vec<(String, Value)>),
    StrictArray(Vec<Value>),
    Date { millis: f64, timezone: i16 },
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Number(n) => Some(*n),
            _ => None,
        }
    }

    /// オブジェクト（または連想配列）から名前で値を引く。
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(pairs) | Value::EcmaArray(pairs) => {
                pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v)
            }
            _ => None,
        }
    }

    /// 名前と値の組からオブジェクトを作る。
    pub fn object<const N: usize>(pairs: [(&str, Value); N]) -> Value {
        Value::Object(pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    pub fn string(text: &str) -> Value {
        Value::String(text.to_owned())
    }
}

/// バイト列の先頭から値を1つ読み、読んだ分だけ `buf` を進める。
pub fn decode(buf: &mut &[u8]) -> Result<Value, RtmpError> {
    decode_at(buf, 0)
}

/// バイト列に並んだ値をすべて読む。
pub fn decode_all(mut buf: &[u8]) -> Result<Vec<Value>, RtmpError> {
    let mut values = Vec::new();
    while !buf.is_empty() {
        values.push(decode(&mut buf)?);
    }
    Ok(values)
}

fn take<'a>(buf: &mut &'a [u8], n: usize) -> Result<&'a [u8], RtmpError> {
    if buf.len() < n {
        return Err(RtmpError::Malformed("AMF0 value (truncated)"));
    }
    let (head, tail) = buf.split_at(n);
    *buf = tail;
    Ok(head)
}

fn read_u16(buf: &mut &[u8]) -> Result<u16, RtmpError> {
    Ok(u16::from_be_bytes(
        take(buf, 2)?.try_into().expect("2 bytes"),
    ))
}

fn read_u32(buf: &mut &[u8]) -> Result<u32, RtmpError> {
    Ok(u32::from_be_bytes(
        take(buf, 4)?.try_into().expect("4 bytes"),
    ))
}

fn read_f64(buf: &mut &[u8]) -> Result<f64, RtmpError> {
    Ok(f64::from_be_bytes(
        take(buf, 8)?.try_into().expect("8 bytes"),
    ))
}

fn read_text(buf: &mut &[u8], len: usize) -> Result<String, RtmpError> {
    Ok(String::from_utf8_lossy(take(buf, len)?).into_owned())
}

fn read_pairs(buf: &mut &[u8], depth: usize) -> Result<Vec<(String, Value)>, RtmpError> {
    let mut pairs = Vec::new();
    loop {
        let key_len = usize::from(read_u16(buf)?);
        if key_len == 0 {
            // 終わりの印（空の名前のあとに 0x09）。
            if take(buf, 1)?[0] != OBJECT_END {
                return Err(RtmpError::Malformed("AMF0 object (missing end marker)"));
            }
            return Ok(pairs);
        }
        let key = read_text(buf, key_len)?;
        let value = decode_at(buf, depth + 1)?;
        pairs.push((key, value));
    }
}

fn decode_at(buf: &mut &[u8], depth: usize) -> Result<Value, RtmpError> {
    if depth > MAX_DEPTH {
        return Err(RtmpError::AmfTooDeep(MAX_DEPTH));
    }
    let marker = take(buf, 1)?[0];
    match marker {
        NUMBER => Ok(Value::Number(read_f64(buf)?)),
        BOOLEAN => Ok(Value::Boolean(take(buf, 1)?[0] != 0)),
        STRING => {
            let len = usize::from(read_u16(buf)?);
            Ok(Value::String(read_text(buf, len)?))
        }
        LONG_STRING => {
            let len = read_u32(buf)? as usize;
            Ok(Value::String(read_text(buf, len)?))
        }
        OBJECT => Ok(Value::Object(read_pairs(buf, depth)?)),
        NULL => Ok(Value::Null),
        UNDEFINED => Ok(Value::Undefined),
        ECMA_ARRAY => {
            // 件数の欄は目安でしかないので読み飛ばし、終わりの印まで読む。
            read_u32(buf)?;
            Ok(Value::EcmaArray(read_pairs(buf, depth)?))
        }
        STRICT_ARRAY => {
            let count = read_u32(buf)? as usize;
            // どの値も1バイト以上あるので、残りより多い件数は壊れている。
            if count > buf.len() {
                return Err(RtmpError::Malformed("AMF0 array (count exceeds data)"));
            }
            let mut items = Vec::with_capacity(count);
            for _ in 0..count {
                items.push(decode_at(buf, depth + 1)?);
            }
            Ok(Value::StrictArray(items))
        }
        DATE => {
            let millis = read_f64(buf)?;
            let timezone = read_u16(buf)? as i16;
            Ok(Value::Date { millis, timezone })
        }
        other => Err(RtmpError::AmfUnsupportedType(other)),
    }
}

fn write_key(out: &mut Vec<u8>, key: &str) {
    let len = u16::try_from(key.len()).expect("AMF0 key longer than 65535 bytes");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(key.as_bytes());
}

fn write_pairs(out: &mut Vec<u8>, pairs: &[(String, Value)]) {
    for (key, value) in pairs {
        write_key(out, key);
        encode(value, out);
    }
    out.extend_from_slice(&[0, 0, OBJECT_END]);
}

/// 値を1つ `out` の末尾へ書き足す。
pub fn encode(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Number(n) => {
            out.push(NUMBER);
            out.extend_from_slice(&n.to_be_bytes());
        }
        Value::Boolean(b) => {
            out.push(BOOLEAN);
            out.push(u8::from(*b));
        }
        Value::String(s) => {
            if let Ok(len) = u16::try_from(s.len()) {
                out.push(STRING);
                out.extend_from_slice(&len.to_be_bytes());
            } else {
                let len = u32::try_from(s.len()).expect("AMF0 string longer than 4 GiB");
                out.push(LONG_STRING);
                out.extend_from_slice(&len.to_be_bytes());
            }
            out.extend_from_slice(s.as_bytes());
        }
        Value::Object(pairs) => {
            out.push(OBJECT);
            write_pairs(out, pairs);
        }
        Value::Null => out.push(NULL),
        Value::Undefined => out.push(UNDEFINED),
        Value::EcmaArray(pairs) => {
            out.push(ECMA_ARRAY);
            out.extend_from_slice(&(pairs.len() as u32).to_be_bytes());
            write_pairs(out, pairs);
        }
        Value::StrictArray(items) => {
            out.push(STRICT_ARRAY);
            out.extend_from_slice(&(items.len() as u32).to_be_bytes());
            for item in items {
                encode(item, out);
            }
        }
        Value::Date { millis, timezone } => {
            out.push(DATE);
            out.extend_from_slice(&millis.to_be_bytes());
            out.extend_from_slice(&timezone.to_be_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_every_type() {
        let value = Value::object([
            ("app", Value::string("live")),
            ("n", Value::Number(-1.5)),
            ("t", Value::Boolean(true)),
            ("nil", Value::Null),
            ("undef", Value::Undefined),
            (
                "meta",
                Value::EcmaArray(vec![("width".into(), Value::Number(1920.0))]),
            ),
            (
                "list",
                Value::StrictArray(vec![Value::Number(1.0), Value::string("x")]),
            ),
            (
                "when",
                Value::Date {
                    millis: 1.0e12,
                    timezone: 540,
                },
            ),
            ("long", Value::String("あ".repeat(30_000))),
        ]);
        let mut wire = Vec::new();
        encode(&value, &mut wire);
        encode(&Value::Number(7.0), &mut wire);
        let decoded = decode_all(&wire).unwrap();
        assert_eq!(decoded, vec![value, Value::Number(7.0)]);
    }

    #[test]
    fn known_bytes_for_connect_prefix() {
        let mut wire = Vec::new();
        encode(&Value::string("connect"), &mut wire);
        encode(&Value::Number(1.0), &mut wire);
        assert_eq!(
            wire,
            [
                0x02, 0x00, 0x07, b'c', b'o', b'n', b'n', b'e', b'c', b't', 0x00, 0x3f, 0xf0, 0, 0,
                0, 0, 0, 0
            ]
        );
    }

    #[test]
    fn rejects_truncated_and_unknown() {
        assert!(decode_all(&[0x02, 0x00, 0x05, b'a']).is_err());
        assert!(decode_all(&[0x00, 1, 2, 3]).is_err());
        assert_eq!(
            decode_all(&[0x11]),
            Err(RtmpError::AmfUnsupportedType(0x11))
        );
        assert!(decode_all(&[0x03, 0x00, 0x00, 0x08]).is_err());
        assert!(decode_all(&[0x0a, 0xff, 0xff, 0xff, 0xff, 0x05]).is_err());
    }

    #[test]
    fn rejects_deep_nesting() {
        // 配列の中に配列を入れ続ける。
        let mut wire = Vec::new();
        for _ in 0..(MAX_DEPTH + 2) {
            wire.extend_from_slice(&[0x0a, 0, 0, 0, 1]);
        }
        wire.push(0x05);
        assert_eq!(decode_all(&wire), Err(RtmpError::AmfTooDeep(MAX_DEPTH)));
    }

    #[test]
    fn random_input_never_panics() {
        let mut state = 0x1234_5678_9abc_def1u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..20_000 {
            let len = (next() % 64) as usize;
            let data: Vec<u8> = (0..len).map(|_| (next() % 14) as u8).collect();
            let _ = decode_all(&data);
        }
    }
}
