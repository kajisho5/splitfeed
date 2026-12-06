//! 本物の送り手・受け手（ffmpeg）を使った確認。
//!
//! 中継とは別の実装である ffmpeg に送らせ、受けさせて、映像・音声の中身が
//! 1バイトも変わっていないことを確かめる。ffmpeg が要るので `#[ignore]` を付けてある。
//! CI では ffmpeg を入れたうえで `cargo test -- --include-ignored` で必ず実行する。

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::*;
use splitfeed_core::{Command, InputId};
use splitfeed_testkit::destination::FakeDestination;
use splitfeed_testkit::{Recorded, ffmpeg, flv};

/// テストごとの作業フォルダ。終わったら消す。
struct Workdir(PathBuf);

impl Workdir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("splitfeed-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).expect("create work dir");
        Self(path)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Workdir {
    fn drop(&mut self) {
        // 消せなくても、OS の一時フォルダなのでテストの結果には関係しない。
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn is_setup(message: &Recorded) -> bool {
    match message.type_id {
        9 => message.payload.len() >= 2 && message.payload[0] == 0x17 && message.payload[1] == 0,
        8 => message.payload.len() >= 2 && message.payload[0] >> 4 == 10 && message.payload[1] == 0,
        _ => false,
    }
}

/// 元のファイルの映像・音声（設定を除く）。
fn source_media(tags: &[Recorded]) -> Vec<Recorded> {
    tags.iter()
        .filter(|t| t.is_media() && !is_setup(t))
        .cloned()
        .collect()
}

/// 元のファイルの設定（映像・音声のシーケンスヘッダー）。
fn source_setup(tags: &[Recorded]) -> Vec<Recorded> {
    tags.iter().filter(|t| is_setup(t)).cloned().collect()
}

/// ffmpeg → 中継 → 偽の配信先。届いた中身と時刻が、元のファイルと同じ。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs ffmpeg"]
async fn ffmpeg_input_arrives_byte_for_byte() {
    let work = Workdir::new("in");
    let source = work.file("source.flv");
    ffmpeg::generate_flv(&source, 5).await;
    let tags = flv::parse(&std::fs::read(&source).unwrap()).unwrap();
    let media = source_media(&tags);
    let setup = source_setup(&tags);
    assert_eq!(setup.len(), 2, "one video and one audio setup");
    assert!(media.len() > 200);

    let fake = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d", fake.port(), InputId::Landscape)],
    )
    .await;
    let url = format!("rtmp://{}/{APP}/{KEY_LANDSCAPE}", harness.ingest);
    ffmpeg::wait(ffmpeg::push(&source, &url, true), "push").await;
    fake.wait_for("the session to end", PATIENCE, |s| {
        !s.is_empty() && s[0].closed
    })
    .await;

    let received = fake.sessions()[0].messages.clone();
    // 先頭は、説明（データ）と設定。
    let received_setup: Vec<Recorded> = received.iter().filter(|m| is_setup(m)).cloned().collect();
    assert_eq!(
        received_setup
            .iter()
            .map(|m| &m.payload)
            .collect::<Vec<_>>(),
        setup.iter().map(|m| &m.payload).collect::<Vec<_>>(),
        "setup payloads are untouched"
    );
    assert_eq!(
        received[0].type_id, 18,
        "the stream description comes first"
    );

    // そのあとは、キーフレームから最後まで、元のファイルと同じ並び・同じ時刻・同じ中身。
    let received_media = source_media(&received);
    let first = &received_media[0];
    let start = media
        .iter()
        .position(|m| m == first)
        .expect("found in the source");
    // 配信先が入力の最初のメッセージより先につながっていれば先頭から、
    // そうでなければキーフレームから始まる。
    assert!(
        start == 0 || first.is_h264_keyframe(),
        "starts at the top or at a keyframe"
    );
    assert_eq!(
        received_media[..],
        media[start..],
        "byte for byte, to the end"
    );
    assert!(
        received_media.len() > 60,
        "at least two seconds were relayed"
    );

    assert_eq!(harness.input(InputId::Landscape).ignored_messages, 0);
    harness.relay.shutdown().await;
}

/// ffmpeg → 中継 → ffmpeg（配信先として待ち受け）。受け手が書いたファイルの中身が、元と同じ。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs ffmpeg"]
async fn ffmpeg_receiver_gets_the_same_payloads() {
    let work = Workdir::new("out");
    let source = work.file("source.flv");
    let output = work.file("received.flv");
    ffmpeg::generate_flv(&source, 5).await;
    let media = source_media(&flv::parse(&std::fs::read(&source).unwrap()).unwrap());

    let port = free_port();
    // ffmpeg の受け手は、URL の最後の部分と配信キーが同じでないと断る。
    let receiver = ffmpeg::receive(
        &format!("rtmp://127.0.0.1:{port}/app/destination-key-d"),
        &output,
    );
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d", port, InputId::Landscape)],
    )
    .await;
    let url = format!("rtmp://{}/{APP}/{KEY_LANDSCAPE}", harness.ingest);
    ffmpeg::wait(ffmpeg::push(&source, &url, true), "push").await;
    harness.wait_input(InputId::Landscape, "idle").await;
    ffmpeg::wait(receiver, "receive").await;

    let received = source_media(&flv::parse(&std::fs::read(&output).unwrap()).unwrap());
    assert!(
        received.len() > 60,
        "only {} media tags were written",
        received.len()
    );
    let first = &received[0];
    let start = media
        .iter()
        .position(|m| m.payload == first.payload)
        .expect("the first payload exists in the source");
    assert!(
        start == 0 || media[start].is_h264_keyframe(),
        "starts at the top or at a keyframe"
    );
    // 受け手の ffmpeg は時刻を 0 から振り直すので、時刻は「間隔」で比べる。
    let offset = media[start].timestamp - first.timestamp;
    for (got, want) in received.iter().zip(&media[start..]) {
        assert_eq!(got.type_id, want.type_id);
        assert_eq!(
            got.payload, want.payload,
            "payload at source time {}",
            want.timestamp
        );
        assert_eq!(got.timestamp + offset, want.timestamp);
    }
    assert_eq!(received.len(), media.len() - start, "runs to the end");
    assert_eq!(harness.dest("d").reconnects, 0);
    harness.relay.shutdown().await;
    tokio::time::sleep(Duration::from_millis(50)).await;
}

/// ffmpeg → 中継 → 録画。書いたファイルは、元と同じ中身・同じ時刻で、別の実装（ffprobe）でも読める。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "needs ffmpeg"]
async fn the_recording_is_readable_and_byte_for_byte() {
    let work = Workdir::new("rec");
    let source = work.file("source.flv");
    ffmpeg::generate_flv(&source, 5).await;
    let media = source_media(&flv::parse(&std::fs::read(&source).unwrap()).unwrap());

    let harness = Harness::start(fast_limits(), Vec::new()).await;
    let url = format!("rtmp://{}/{APP}/{KEY_LANDSCAPE}", harness.ingest);
    let pushing = ffmpeg::push(&source, &url, true);
    harness.wait_input(InputId::Landscape, "publishing").await;
    harness
        .relay
        .send(Command::StartRecording {
            input: InputId::Landscape,
            dir: work.0.clone(),
            file_name: "recording.flv".to_owned(),
        })
        .unwrap();
    ffmpeg::wait(pushing, "push").await;
    harness.wait_event("recording_stopped").await;

    let recorded =
        source_media(&flv::parse(&std::fs::read(work.file("recording.flv")).unwrap()).unwrap());
    let start = media
        .iter()
        .position(|m| *m == recorded[0])
        .expect("found in the source");
    assert!(
        start == 0 || recorded[0].is_h264_keyframe(),
        "starts at the top or at a keyframe"
    );
    assert_eq!(recorded[..], media[start..], "byte for byte, to the end");
    assert!(recorded.len() > 60, "at least two seconds were recorded");

    // 絵だけを数える（ffmpeg が最後に送る「終わりの印」は、絵ではない）。
    let pictures = recorded
        .iter()
        .filter(|m| m.type_id == 9 && m.payload.get(1) == Some(&1))
        .count() as u64;
    let shown: Vec<u32> = recorded
        .iter()
        .filter(|m| m.type_id == 9 && m.payload.get(1) == Some(&1))
        .map(|m| m.timestamp)
        .collect();
    let (packets, first, last) = ffmpeg::probe_video(&work.file("recording.flv")).await;
    assert_eq!(packets, pictures, "ffprobe reads every picture");
    // 時刻は書き換えていない。途中から録り始めたら、最初の絵の時刻は 0 ではない。
    for (read, written) in [(first, shown[0]), (last, *shown.last().unwrap())] {
        let written = f64::from(written) / 1000.0;
        assert!(
            (read - written).abs() < 0.002,
            "ffprobe reads a picture at {read} s, the tag says {written} s"
        );
    }
    harness.relay.shutdown().await;
}
