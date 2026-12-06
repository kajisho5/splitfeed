//! 作り直さない録画の結合テスト。
//!
//! 作り物の送り手から受けたものを録り、書かれた FLV を testkit の読み手で読んで、
//! 送ったものと見比べる。

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::*;
use splitfeed_core::snapshot::RecordingView;
use splitfeed_core::{Command, InputId, ReasonCode};
use splitfeed_testkit::destination::FakeDestination;
use splitfeed_testkit::publisher::Publisher;
use splitfeed_testkit::{Recorded, flv};

const FILE: &str = "splitfeed-20260102-030405-landscape.flv";

async fn publisher(harness: &Harness) -> Publisher {
    Publisher::connect(harness.ingest, APP, KEY_LANDSCAPE)
        .await
        .expect("publisher accepted")
}

fn start(harness: &Harness, dir: &Path) {
    harness
        .relay
        .send(Command::StartRecording {
            input: InputId::Landscape,
            dir: dir.to_owned(),
            file_name: FILE.to_owned(),
        })
        .expect("send");
}

fn recording(harness: &Harness) -> Option<RecordingView> {
    harness
        .relay
        .snapshot_now()
        .recordings
        .into_iter()
        .find(|view| view.input == InputId::Landscape)
}

async fn wait_recording(harness: &Harness, state: &str) -> RecordingView {
    harness
        .eventually(&format!("the recording to be {state}"), || {
            recording(harness).is_some_and(|view| view.state == state)
        })
        .await;
    recording(harness).expect("recording in snapshot")
}

async fn wait_no_recording(harness: &Harness) {
    harness
        .eventually("the recording to go away", || recording(harness).is_none())
        .await;
}

fn read(dir: &Path) -> Vec<Recorded> {
    flv::parse(&std::fs::read(dir.join(FILE)).expect("read the recording")).expect("valid FLV")
}

fn workdir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("temp dir");
    // まだ無いフォルダを指す。録画が作る。
    let target = dir.path().join("SPLITFEED");
    (dir, target)
}

/// 入力の最初から録ると、送ったものが、種別・時刻・中身ともそのまま並ぶ。配信先がなくても録れる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn records_everything_unchanged_without_any_destination() {
    let (_keep, dir) = workdir();
    let harness = Harness::start(fast_limits(), Vec::new()).await;
    let mut source = publisher(&harness).await;
    harness.wait_input(InputId::Landscape, "publishing").await;
    start(&harness, &dir);
    let view = wait_recording(&harness, "recording").await;
    assert_eq!(view.file_name, FILE);
    assert_eq!(view.dir, dir.display().to_string());

    source.preamble().await.unwrap();
    source.frames(0, 90, 30, 3000, None).await.unwrap();
    // 時刻が 0xFFFFFF を超えるものも、そのまま書く。
    source.video(0x0100_0000, true, 500).await.unwrap();
    let sent = source.unpublish().await.unwrap();

    // 入力が戻らなければ、ファイルを閉じて、録画の行は消える。
    wait_no_recording(&harness).await;
    assert!(harness.has_event("recording_stopped"));
    assert_eq!(read(&dir), sent);
    let size = std::fs::metadata(dir.join(FILE)).unwrap().len();
    let expected: u64 = 13
        + sent
            .iter()
            .map(|m| m.payload.len() as u64 + 15)
            .sum::<u64>();
    assert_eq!(size, expected);
}

/// 途中から録ると、説明と設定が先に入り、次のキーフレームから始まる。
/// 同時に送っている配信先には、何も変わらずに届く。止めると行が消える。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn joins_midway_and_does_not_disturb_destinations() {
    let (_keep, dir) = workdir();
    let fake = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d", fake.port(), InputId::Landscape)],
    )
    .await;
    let mut source = publisher(&harness).await;
    harness.wait_dest("d", "live").await;
    source.preamble().await.unwrap();
    source.frames(0, 40, 30, 2000, None).await.unwrap();
    harness
        .eventually("the first frames to arrive", || {
            harness.input(InputId::Landscape).messages >= 83
        })
        .await;

    start(&harness, &dir);
    wait_recording(&harness, "recording").await;
    source.frames(40, 80, 30, 2000, None).await.unwrap();
    harness
        .eventually("the recording to catch up", || {
            recording(&harness).is_some_and(|view| view.position_ms == (119 - 60) * 33)
        })
        .await;

    harness
        .relay
        .send(Command::StopRecording(InputId::Landscape))
        .unwrap();
    wait_no_recording(&harness).await;
    let sent = source.unpublish().await.unwrap();

    let tags = read(&dir);
    assert_eq!(tags[..3], sent[..3], "description and setup come first");
    // 40枚目から送り直したので、次のキーフレームは60枚目。
    let from = sent
        .iter()
        .position(|m| m.type_id == 9 && m.timestamp == 60 * 33)
        .unwrap();
    assert!(sent[from].is_h264_keyframe());
    assert_eq!(tags[3..], sent[from..], "then everything from the keyframe");

    wait_messages(&fake, 0, sent.len()).await;
    assert_eq!(fake.sessions()[0].messages, sent);
    assert_eq!(harness.dest("d").overflow_count, 0);
}

/// 空きが足りなくなったら、録画だけが止まる。配信先への送りは続く。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn low_disk_space_stops_only_the_recording() {
    let (_keep, dir) = workdir();
    let fake = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d", fake.port(), InputId::Landscape)],
    )
    .await;
    let mut source = publisher(&harness).await;
    harness.wait_dest("d", "live").await;
    source.preamble().await.unwrap();

    // 始めるときに足りなければ、ファイルを作らずにやめる。
    harness.disk.0.store(1024, Ordering::Relaxed);
    start(&harness, &dir);
    let view = wait_recording(&harness, "failed").await;
    assert_eq!(view.reason, Some(ReasonCode::DiskLow));
    assert!(!dir.join(FILE).exists());
    // 知らせは、片づけるまで残る。
    harness
        .relay
        .send(Command::StopRecording(InputId::Landscape))
        .unwrap();
    wait_no_recording(&harness).await;

    // 録っている途中で足りなくなったとき。
    harness.disk.0.store(u64::MAX, Ordering::Relaxed);
    start(&harness, &dir);
    wait_recording(&harness, "recording").await;
    source.frames(0, 30, 30, 1000, None).await.unwrap();
    harness.disk.0.store(1024, Ordering::Relaxed);
    let view = wait_recording(&harness, "failed").await;
    assert_eq!(view.reason, Some(ReasonCode::DiskLow));
    assert!(harness.has_event("recording_failed"));

    // 配信先は、そのあとも受け取り続ける。
    source.frames(30, 30, 30, 1000, None).await.unwrap();
    let sent = source.unpublish().await.unwrap();
    wait_messages(&fake, 0, sent.len()).await;
    assert_eq!(fake.sessions()[0].messages, sent);
    // 止まる前に書いた分は、読める。
    let tags = read(&dir);
    assert_eq!(tags[..], sent[..tags.len()]);
    assert!(tags.len() > 3);
}

/// 同じ名前のファイルは上書きしない。入力が来ていなければ、録画は始まらない。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn never_overwrites_and_needs_an_input() {
    let (_keep, dir) = workdir();
    let harness = Harness::start(fast_limits(), Vec::new()).await;
    start(&harness, &dir);
    harness.wait_event("recording_start_ignored").await;
    assert!(recording(&harness).is_none());
    assert!(!dir.exists());

    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(FILE), b"keep me").unwrap();
    let _source = publisher(&harness).await;
    harness.wait_input(InputId::Landscape, "publishing").await;
    start(&harness, &dir);
    let view = wait_recording(&harness, "failed").await;
    assert_eq!(view.reason, Some(ReasonCode::FileCreateFailed));
    assert_eq!(std::fs::read(dir.join(FILE)).unwrap(), b"keep me");

    // 2回目の開始は、失敗の知らせを置き換える。
    tokio::time::sleep(Duration::from_millis(50)).await;
    std::fs::remove_file(dir.join(FILE)).unwrap();
    start(&harness, &dir);
    wait_recording(&harness, "recording").await;
}
