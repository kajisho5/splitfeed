//! 挨拶（ハンドシェイク）。暗号化なしの素の形だけを扱う。
//!
//! 流れ：送り手が C0+C1 を送る → 受け手が S0+S1+S2 を返す → 送り手が C2 を送る。
//! C2 は S1 の写し、S2 は C1 の写し。乱数は呼び出し側が渡す（この部品は乱数源を持たない）。

use crate::RtmpError;

/// RTMP のバージョン番号（C0・S0 の1バイト）。
pub const VERSION: u8 = 3;
/// C1・S1・C2・S2 の大きさ。
pub const BLOCK_SIZE: usize = 1536;
/// C0+C1（または S0+S1）の大きさ。
pub const HELLO_SIZE: usize = 1 + BLOCK_SIZE;
/// C1・S1 に入れる乱数の大きさ。
pub const RANDOM_SIZE: usize = BLOCK_SIZE - 8;

/// C0+C1（または S0+S1）を作る。
pub fn hello(time_ms: u32, random: &[u8; RANDOM_SIZE]) -> [u8; HELLO_SIZE] {
    let mut out = [0u8; HELLO_SIZE];
    out[0] = VERSION;
    out[1..5].copy_from_slice(&time_ms.to_be_bytes());
    // out[5..9] は 0 のまま（素の挨拶の印）
    out[9..].copy_from_slice(random);
    out
}

/// 相手の C0+C1（または S0+S1）を検査し、写して返すべき 1536 バイトを返す。
pub fn peer_block(hello: &[u8; HELLO_SIZE]) -> Result<&[u8; BLOCK_SIZE], RtmpError> {
    if hello[0] != VERSION {
        return Err(RtmpError::UnsupportedVersion(hello[0]));
    }
    Ok(hello[1..].try_into().expect("HELLO_SIZE - 1 == BLOCK_SIZE"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hello_layout() {
        let random = [0xabu8; RANDOM_SIZE];
        let h = hello(0x0102_0304, &random);
        assert_eq!(h[0], 3);
        assert_eq!(&h[1..5], &[1, 2, 3, 4]);
        assert_eq!(&h[5..9], &[0, 0, 0, 0]);
        assert!(h[9..].iter().all(|b| *b == 0xab));
        assert_eq!(peer_block(&h).unwrap()[..], h[1..]);
    }

    #[test]
    fn rejects_other_versions() {
        let mut h = hello(0, &[0u8; RANDOM_SIZE]);
        h[0] = 6;
        assert_eq!(peer_block(&h), Err(RtmpError::UnsupportedVersion(6)));
    }
}
