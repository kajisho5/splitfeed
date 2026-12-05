//! 映像・音声を作り直す部品（デコーダー・エンコーダー）が依存関係に入っていないことの検査。
//!
//! 中継の経路で作り直しが起きないことを、「そもそもその部品を持っていない」ことで保証する。

#[test]
fn dependency_tree_has_no_media_codecs() {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.lock"))
        .expect("read Cargo.lock");
    let forbidden = [
        "ffmpeg",
        "libav",
        "gstreamer",
        "openh264",
        "x264",
        "x265",
        "rav1e",
        "dav1d",
        "libvpx",
        "vpx",
        "fdk-aac",
        "symphonia",
        "opus",
        "mp4parse",
        "h264-reader",
        "less-avc",
    ];
    let names: Vec<&str> = lock
        .lines()
        .filter_map(|line| line.strip_prefix("name = \""))
        .filter_map(|rest| rest.strip_suffix('"'))
        .collect();
    assert!(names.contains(&"splitfeed-core"));
    for name in names {
        for word in forbidden {
            assert!(
                !name.contains(word),
                "dependency `{name}` looks like a media codec ({word})"
            );
        }
    }
}
