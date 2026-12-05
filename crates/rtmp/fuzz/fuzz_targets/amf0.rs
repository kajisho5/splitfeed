//! 壊れた AMF0 を読ませる。読めたものは、書き戻して読み直しても同じになること。
#![no_main]

use libfuzzer_sys::fuzz_target;
use splitfeed_rtmp::amf0;

fn encode_all(values: &[amf0::Value]) -> Vec<u8> {
    let mut out = Vec::new();
    for value in values {
        amf0::encode(value, &mut out);
    }
    out
}

fuzz_target!(|data: &[u8]| {
    let Ok(values) = amf0::decode_all(data) else {
        return;
    };
    let first = encode_all(&values);
    let again = amf0::decode_all(&first).expect("自分で書いたものは読める");
    // NaN は自分自身と等しくならないので、値ではなく書き出したバイト列で比べる。
    assert_eq!(first, encode_all(&again));
});
