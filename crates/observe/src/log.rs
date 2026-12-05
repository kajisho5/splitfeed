//! 記録ファイル。
//!
//! ファイル名は書き始めた時刻（`splitfeed-<1970年からの秒>.jsonl`）。次のどれかで新しいファイルに替える：
//! 大きさが上限に達した、書き始めてから1日たった。書くたびに、古いものを消す：
//! 書き始めが保持期間より前のもの、数が上限を超えた分（古い順）。
//! 書く回数は多くても1秒に数件、ファイルは最大10個なので、毎回確かめても軽い。

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;

const PREFIX: &str = "splitfeed-";
const SUFFIX: &str = ".jsonl";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogConfig {
    pub dir: PathBuf,
    /// 1ファイルの大きさの上限。
    pub max_bytes: u64,
    /// 残すファイルの数。
    pub max_files: usize,
    /// 残す期間。
    pub max_age: Duration,
    /// 1つのファイルに書き続ける期間。
    pub rotate_after: Duration,
}

impl LogConfig {
    /// 仕様の初期値：10 MiB × 10 ファイル、7日。
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            max_bytes: 10 * 1024 * 1024,
            max_files: 10,
            max_age: Duration::from_secs(7 * 24 * 60 * 60),
            rotate_after: Duration::from_secs(24 * 60 * 60),
        }
    }
}

fn unix_seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or(0)
}

/// 記録ファイルの名前から、書き始めの時刻を読む。記録ファイルでなければ `None`。
fn started_at(name: &str) -> Option<u64> {
    name.strip_prefix(PREFIX)?
        .strip_suffix(SUFFIX)?
        .parse()
        .ok()
}

/// フォルダの中の記録ファイル。古い順。
fn list(dir: &Path) -> io::Result<Vec<(u64, PathBuf)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if let Some(started) = entry.file_name().to_str().and_then(started_at) {
            files.push((started, entry.path()));
        }
    }
    files.sort();
    Ok(files)
}

struct Current {
    file: File,
    started: u64,
    written: u64,
}

pub struct LogWriter {
    config: LogConfig,
    current: Option<Current>,
}

impl LogWriter {
    /// フォルダを用意し、古い記録を消す。ファイルは最初の1行を書くときに作る。
    pub fn open(config: LogConfig) -> io::Result<Self> {
        Self::open_at(config, SystemTime::now())
    }

    pub fn open_at(config: LogConfig, now: SystemTime) -> io::Result<Self> {
        fs::create_dir_all(&config.dir)?;
        let writer = Self {
            config,
            current: None,
        };
        writer.prune(now)?;
        Ok(writer)
    }

    /// 1件書く。
    pub fn write(&mut self, record: &impl Serialize) -> io::Result<()> {
        self.write_at(record, SystemTime::now())
    }

    pub fn write_at(&mut self, record: &impl Serialize, now: SystemTime) -> io::Result<()> {
        let mut line = serde_json::to_vec(record).map_err(io::Error::other)?;
        line.push(b'\n');
        let size = line.len() as u64;
        let seconds = unix_seconds(now);

        let replace = match &self.current {
            Some(current) => {
                current.written + size > self.config.max_bytes
                    || seconds.saturating_sub(current.started) >= self.config.rotate_after.as_secs()
            }
            None => true,
        };
        if replace {
            self.current = None;
            self.current = Some(self.start(seconds)?);
        }
        self.prune(now)?;
        let current = self.current.as_mut().expect("a log file is open");
        current.file.write_all(&line)?;
        current.written += size;
        Ok(())
    }

    /// 新しいファイルを作る。同じ秒に作ったものがあれば、次の秒の名前にする。
    fn start(&self, mut seconds: u64) -> io::Result<Current> {
        loop {
            let path = self.config.dir.join(format!("{PREFIX}{seconds}{SUFFIX}"));
            let mut options = OpenOptions::new();
            options.append(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&path) {
                Ok(file) => {
                    return Ok(Current {
                        file,
                        started: seconds,
                        written: 0,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => seconds += 1,
                Err(error) => return Err(error),
            }
        }
    }

    /// 古い記録を消す。いま書いているファイルには触らない。
    fn prune(&self, now: SystemTime) -> io::Result<()> {
        let files = list(&self.config.dir)?;
        let oldest_kept = unix_seconds(now).saturating_sub(self.config.max_age.as_secs());
        let writing = self.current.as_ref().map(|current| current.started);
        let excess = files.len().saturating_sub(self.config.max_files);
        for (index, (started, path)) in files.iter().enumerate() {
            if Some(*started) == writing {
                continue;
            }
            if index < excess || *started < oldest_kept {
                fs::remove_file(path)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: u64 = 24 * 60 * 60;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    fn names(dir: &Path) -> Vec<u64> {
        list(dir)
            .unwrap()
            .into_iter()
            .map(|(started, _)| started)
            .collect()
    }

    fn total_bytes(dir: &Path) -> u64 {
        list(dir)
            .unwrap()
            .iter()
            .map(|(_, path)| fs::metadata(path).unwrap().len())
            .sum()
    }

    #[test]
    fn each_record_is_one_json_line() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = LogWriter::open(LogConfig::new(dir.path())).unwrap();
        writer
            .write_at(&serde_json::json!({"kind": "a", "n": 1}), at(1000))
            .unwrap();
        writer
            .write_at(
                &serde_json::json!({"kind": "b", "text": "改行\nを含む"}),
                at(1001),
            )
            .unwrap();
        let text = fs::read_to_string(dir.path().join("splitfeed-1000.jsonl")).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        for line in lines {
            serde_json::from_str::<serde_json::Value>(line).unwrap();
        }
    }

    #[test]
    fn size_and_count_stay_within_the_limits() {
        let dir = tempfile::tempdir().unwrap();
        let config = LogConfig {
            max_bytes: 1000,
            max_files: 3,
            ..LogConfig::new(dir.path())
        };
        let mut writer = LogWriter::open(config).unwrap();
        let record = serde_json::json!({"padding": "x".repeat(80)});
        for step in 0..200u64 {
            writer.write_at(&record, at(5000 + step)).unwrap();
            assert!(names(dir.path()).len() <= 3);
            assert!(total_bytes(dir.path()) <= 3 * 1000);
        }
        for (_, path) in list(dir.path()).unwrap() {
            assert!(fs::metadata(path).unwrap().len() <= 1000);
        }
        assert_eq!(names(dir.path()).len(), 3);
    }

    #[test]
    fn nothing_older_than_seven_days_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = LogWriter::open_at(LogConfig::new(dir.path()), at(100 * DAY)).unwrap();
        let record = serde_json::json!({"kind": "tick"});
        // 6時間ごとに、20日ぶん書く。
        for step in 0..80u64 {
            let now = 100 * DAY + step * (DAY / 4);
            writer.write_at(&record, at(now)).unwrap();
            for started in names(dir.path()) {
                assert!(
                    now - started <= 7 * DAY,
                    "a file from {started} is kept at {now}"
                );
            }
        }
        // 1日ごとに新しいファイルに替わっている。
        let kept = names(dir.path());
        assert!(kept.len() >= 7 && kept.len() <= 8, "{kept:?}");
    }

    #[test]
    fn old_files_are_removed_when_the_app_starts() {
        let dir = tempfile::tempdir().unwrap();
        let now = unix_seconds(SystemTime::now());
        let old = dir
            .path()
            .join(format!("splitfeed-{}.jsonl", now - 8 * DAY));
        let recent = dir.path().join(format!("splitfeed-{}.jsonl", now - DAY));
        let other = dir.path().join("notes.txt");
        for path in [&old, &recent, &other] {
            fs::write(path, "{}\n").unwrap();
        }
        LogWriter::open(LogConfig::new(dir.path())).unwrap();
        assert!(!old.exists());
        assert!(recent.exists());
        // 記録ファイルでないものには触らない。
        assert!(other.exists());
    }

    #[test]
    fn a_restart_in_the_same_second_does_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let record = serde_json::json!({"kind": "start"});
        for _ in 0..2 {
            let mut writer = LogWriter::open_at(LogConfig::new(dir.path()), at(7000)).unwrap();
            writer.write_at(&record, at(7000)).unwrap();
        }
        assert_eq!(names(dir.path()), vec![7000, 7001]);
    }
}
