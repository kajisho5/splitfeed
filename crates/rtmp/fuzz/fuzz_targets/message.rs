//! 壊れた命令・映像・音声の中身を読ませる。落ちないこと。
#![no_main]

use libfuzzer_sys::fuzz_target;
use splitfeed_rtmp::message::{self, Command, type_id};

fuzz_target!(|data: &[u8]| {
    for kind in [type_id::COMMAND_AMF0, type_id::COMMAND_AMF3] {
        if let Ok(command) = Command::decode(kind, data) {
            let _ = command.status_code();
            let _ = command.status_level();
            let encoded = command.encode();
            Command::decode(type_id::COMMAND_AMF0, &encoded).expect("自分で書いた命令は読める");
        }
    }
    let _ = message::decode_u32(data);
    let _ = message::is_metadata(data);
    if let Some(info) = message::inspect_video(data) {
        let _ = info.codec.label();
        let _ = info.codec.is_verified();
    }
    if let Some(info) = message::inspect_audio(data) {
        let _ = info.codec.label();
    }
});
