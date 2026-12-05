//! FLV ファイルの読み取り。ffmpeg が作ったファイルの中身を、中継の結果と見比べるために使う。

use bytes::Bytes;

use crate::Recorded;

/// FLV ファイルに入っているタグ（音声・映像・データ）を順に取り出す。
pub fn parse(data: &[u8]) -> Result<Vec<Recorded>, String> {
    if data.len() < 13 || &data[..3] != b"FLV" {
        return Err("not an FLV file".into());
    }
    let header_len = u32::from_be_bytes(data[5..9].try_into().expect("4 bytes")) as usize;
    let mut at = header_len + 4;
    let mut tags = Vec::new();
    while at < data.len() {
        let Some(head) = data.get(at..at + 11) else {
            return Err(format!("truncated tag header at byte {at}"));
        };
        let size =
            (usize::from(head[1]) << 16) | (usize::from(head[2]) << 8) | usize::from(head[3]);
        let timestamp = (u32::from(head[7]) << 24)
            | (u32::from(head[4]) << 16)
            | (u32::from(head[5]) << 8)
            | u32::from(head[6]);
        let Some(body) = data.get(at + 11..at + 11 + size) else {
            return Err(format!("truncated tag body at byte {at}"));
        };
        tags.push(Recorded {
            type_id: head[0] & 0x1f,
            timestamp,
            payload: Bytes::copy_from_slice(body),
        });
        at += 11 + size + 4;
    }
    Ok(tags)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_tags_with_extended_timestamps() {
        let mut file = b"FLV\x01\x05\x00\x00\x00\x09\x00\x00\x00\x00".to_vec();
        for (kind, timestamp, body) in [
            (9u8, 5u32, &[0x17u8, 1][..]),
            (8, 0x0123_4567, &[0xaf, 1, 9][..]),
        ] {
            file.push(kind);
            file.extend_from_slice(&(body.len() as u32).to_be_bytes()[1..]);
            file.extend_from_slice(&timestamp.to_be_bytes()[1..]);
            file.push((timestamp >> 24) as u8);
            file.extend_from_slice(&[0, 0, 0]);
            file.extend_from_slice(body);
            file.extend_from_slice(&(11 + body.len() as u32).to_be_bytes());
        }
        let tags = parse(&file).unwrap();
        assert_eq!(tags.len(), 2);
        assert_eq!((tags[0].type_id, tags[0].timestamp), (9, 5));
        assert_eq!((tags[1].type_id, tags[1].timestamp), (8, 0x0123_4567));
        assert_eq!(&tags[1].payload[..], &[0xaf, 1, 9]);
        assert!(parse(b"nope").is_err());
        assert!(parse(&file[..file.len() - 6]).is_err());
    }
}
