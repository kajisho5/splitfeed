//! 本物の送り手・受け手として ffmpeg を動かす補助。
//!
//! ffmpeg を使うテストは、中継とは別の実装で「中身が変わっていないこと」を確かめるためのもの。
//! ffmpeg がない環境では動かせないので、テスト側で `#[ignore]` を付け、
//! CI では ffmpeg を入れたうえで必ず実行する。

use std::path::Path;
use std::process::Stdio;

use tokio::process::{Child, Command};

fn program() -> String {
    std::env::var("FFMPEG").unwrap_or_else(|_| "ffmpeg".to_owned())
}

fn base() -> Command {
    let mut command = Command::new(program());
    command
        .args(["-hide_banner", "-nostdin", "-y", "-loglevel"])
        // うまくいかないときは FFMPEG_LOGLEVEL=debug で詳しい記録を出せる。
        .arg(std::env::var("FFMPEG_LOGLEVEL").unwrap_or_else(|_| "error".to_owned()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    command
}

async fn finish(child: Child, what: &str) {
    let output = child.wait_with_output().await.expect("wait for ffmpeg");
    assert!(
        output.status.success(),
        "ffmpeg ({what}) failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// H.264 と AAC の入った FLV ファイルを作る（1秒ごとにキーフレーム）。
pub async fn generate_flv(path: &Path, seconds: u32) {
    let child = base()
        .args(["-f", "lavfi", "-i", "testsrc2=size=320x240:rate=30"])
        .args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100"])
        .args(["-t", &seconds.to_string()])
        .args([
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "30",
            "-bf",
            "0",
        ])
        .args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "96k"])
        .args(["-f", "flv"])
        .arg(path)
        .spawn()
        .expect("start ffmpeg; set FFMPEG to its path if it is not on PATH");
    finish(child, "generate").await;
}

/// FLV ファイルを、中身を作り直さずに RTMP で送り始める。`realtime` なら実時間の速さで送る。
pub fn push(path: &Path, url: &str, realtime: bool) -> Child {
    let mut command = base();
    if realtime {
        command.arg("-re");
    }
    command
        .arg("-i")
        .arg(path)
        .args(["-c", "copy", "-f", "flv", url])
        .spawn()
        .expect("start ffmpeg")
}

/// RTMP の配信先として待ち受け、受け取ったものを作り直さずに FLV ファイルへ書く。
pub fn receive(url: &str, path: &Path) -> Child {
    base()
        .args(["-listen", "1", "-timeout", "30", "-i", url])
        .args(["-c", "copy", "-f", "flv"])
        .arg(path)
        .spawn()
        .expect("start ffmpeg")
}

/// ffmpeg が正常に終わるのを待つ。
pub async fn wait(child: Child, what: &str) {
    finish(child, what).await;
}

/// ファイルを ffprobe（ffmpeg と一緒に入る読み手）で読み、映像の枚数と、最初と最後の絵の時刻（秒）を返す。
/// 中継とは別の実装で「読めること」と「時刻が届いたままであること」を確かめるためのもの。
pub async fn probe_video(path: &Path) -> (u64, f64, f64) {
    let program = std::env::var("FFPROBE").unwrap_or_else(|_| "ffprobe".to_owned());
    let output = Command::new(program)
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "packet=dts_time"])
        .args(["-of", "default=noprint_wrappers=1:nokey=1"])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .await
        .expect("start ffprobe; set FFPROBE to its path if it is not on PATH");
    assert!(
        output.status.success(),
        "ffprobe failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    let times: Vec<f64> = text
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            line.parse()
                .unwrap_or_else(|_| panic!("ffprobe reported a time that is not a number: {line}"))
        })
        .collect();
    let first = *times.first().expect("ffprobe read no video packet");
    let last = *times.last().expect("ffprobe read no video packet");
    (times.len() as u64, first, last)
}
