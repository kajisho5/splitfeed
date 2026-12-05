//! 壊れたチャンクの列を流し込む。落ちないこと、上限を超えて抱え込まないことを確かめる。
#![no_main]

use libfuzzer_sys::fuzz_target;
use splitfeed_rtmp::chunk::{ChunkDecoder, DecoderLimits};
use splitfeed_rtmp::message::{decode_u32, type_id};

const MAX_MESSAGE: u32 = 4096;

fuzz_target!(|data: &[u8]| {
    let Some((&step, rest)) = data.split_first() else {
        return;
    };
    let limits = DecoderLimits {
        max_message_size: MAX_MESSAGE,
        ..DecoderLimits::default()
    };
    let mut decoder = ChunkDecoder::new(limits);
    // 1回に渡す量を変えて、どこで区切られても同じように進むことを見る。
    let step = usize::from(step % 64) + 1;
    let mut pushed = 0usize;
    for piece in rest.chunks(step) {
        decoder.push(piece);
        pushed += piece.len();
        loop {
            match decoder.next_message() {
                Ok(Some(message)) => {
                    assert!(message.payload.len() <= MAX_MESSAGE as usize);
                    // 通信層と同じように、制御メッセージは解析器へ返す。
                    match message.type_id {
                        type_id::SET_CHUNK_SIZE => {
                            if let Ok(size) = decode_u32(&message.payload) {
                                if decoder.set_chunk_size(size).is_err() {
                                    return;
                                }
                            }
                        }
                        type_id::ABORT => {
                            if let Ok(csid) = decode_u32(&message.payload) {
                                decoder.abort(csid);
                            }
                        }
                        _ => {}
                    }
                }
                Ok(None) => break,
                Err(_) => return,
            }
        }
        // まだ切り出していない分は、渡した量を超えない。
        assert!(decoder.buffered() <= pushed);
    }
});
