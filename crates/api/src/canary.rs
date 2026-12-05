//! 同じPCの Livecanary が書く `status.json` を読む。
//!
//! 読むだけ。書かない、消さない、Livecanary を起動しない、通信しない。
//! 形の決まりは kajisho5/Livecanary の `docs/status-file.md`（形の番号 1）。
//! 分からないものを「問題なし」とは出さない。読めなくても中継には何も起きない。

use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// これより前に書かれた結果は「古い」として「分からない」にする（Livecarrier と同じ値）。
const TOO_OLD_MS: i128 = 10 * 60 * 1000;
/// 読む大きさの上限。これより大きいファイルは壊れているものとして扱う。
const MAX_BYTES: u64 = 64 * 1024;

/// 画面に出す1行の元。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PcCheck {
    /// ファイルがない（Livecanary が入っていない、まだ書いていない、このOSでは対象外）。
    Absent,
    /// 気になる点はない。
    Clear,
    /// 確認することがある。
    Look { count: usize, first: Option<Text> },
    /// いま問題が起きている。
    Alert { count: usize, first: Option<Text> },
    /// 分からない。
    Unknown { why: Why },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Text {
    pub en: String,
    pub ja: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Why {
    /// Livecanary が `unknown` と書いた（判断できない規則があった）。
    NotJudged,
    /// 知らない形の番号。
    Format,
    /// 形が決まりと違う、または壊れている。
    Broken,
    /// ファイルを読めなかった。
    Unreadable,
    /// 書かれてから時間がたっている（Livecanary が止まっているかもしれない）。
    Old,
    /// 書かれた時刻がこのPCの時刻より先（時計が合っていない）。
    Ahead,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Level {
    Clear,
    Look,
    Alert,
    Unknown,
}

#[derive(Deserialize, PartialEq, Eq, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum FindingLevel {
    Info,
    Look,
    Alert,
}

#[derive(Deserialize)]
struct Finding {
    level: FindingLevel,
    text: Text,
}

/// 形の番号 1。知らない項目は無視する（番号を上げずに項目を足してよい決まりのため）。
#[derive(Deserialize)]
struct V1 {
    written_at: String,
    level: Level,
    findings: Vec<Finding>,
}

/// Livecanary の `status.json` の場所。このOSで決まっていなければ `None`。
pub fn default_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let base = std::env::var_os("APPDATA").filter(|value| !value.is_empty())?;
        Some(
            PathBuf::from(base)
                .join("com.seventhwell.livecanary")
                .join("status.json"),
        )
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME").filter(|value| !value.is_empty())?;
        Some(
            PathBuf::from(home)
                .join("Library/Application Support/com.seventhwell.livecanary/status.json"),
        )
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        None
    }
}

/// 読んで判断する。Windows では開いたままにすると Livecanary の次の書き込みが失敗しうるので、
/// 開いて読んだらすぐ閉じる。
pub fn read(path: &Path, now: OffsetDateTime) -> PcCheck {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return PcCheck::Absent,
        Err(_) => {
            return PcCheck::Unknown {
                why: Why::Unreadable,
            };
        }
    };
    let mut bytes = Vec::new();
    // 上限より1バイト多く読めたら、大きすぎる。
    match file.take(MAX_BYTES + 1).read_to_end(&mut bytes) {
        Ok(read) if read as u64 <= MAX_BYTES => {}
        _ => {
            return PcCheck::Unknown {
                why: Why::Unreadable,
            };
        }
    }
    match String::from_utf8(bytes) {
        Ok(text) => judge(&text, now),
        Err(_) => PcCheck::Unknown {
            why: Why::Unreadable,
        },
    }
}

/// ファイルの中身から、画面に出す1行を決める。
pub fn judge(text: &str, now: OffsetDateTime) -> PcCheck {
    let unknown = |why| PcCheck::Unknown { why };
    // 形の番号を先に見る。知らない番号は「読めない」で、正常とは出さない。
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return unknown(Why::Broken);
    };
    match value.get("format").and_then(serde_json::Value::as_u64) {
        Some(1) => {}
        Some(_) => return unknown(Why::Format),
        None => return unknown(Why::Broken),
    }
    let Ok(status) = serde_json::from_value::<V1>(value) else {
        return unknown(Why::Broken);
    };
    let Ok(written) = OffsetDateTime::parse(&status.written_at, &Rfc3339) else {
        return unknown(Why::Broken);
    };
    let age_ms = (now - written).whole_milliseconds();
    if age_ms < -TOO_OLD_MS {
        return unknown(Why::Ahead);
    }
    if age_ms > TOO_OLD_MS {
        return unknown(Why::Old);
    }
    let pick = |level: FindingLevel| {
        let matching = status
            .findings
            .iter()
            .filter(|finding| finding.level == level);
        (
            matching.clone().count(),
            matching.clone().next().map(|finding| finding.text.clone()),
        )
    };
    match status.level {
        Level::Clear => PcCheck::Clear,
        Level::Unknown => unknown(Why::NotJudged),
        // 全体の結果は規則以外（機器が消えた、など）でも上がるので、件数が0のこともある。
        Level::Look => {
            let (count, first) = pick(FindingLevel::Look);
            PcCheck::Look { count, first }
        }
        Level::Alert => {
            let (count, first) = pick(FindingLevel::Alert);
            PcCheck::Alert { count, first }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Duration;

    fn now() -> OffsetDateTime {
        OffsetDateTime::parse("2026-12-04T19:30:10+09:00", &Rfc3339).unwrap()
    }

    fn file(level: &str, findings: &str) -> String {
        format!(
            r#"{{"format":1,"app_version":"1.2.0","written_at":"2026-12-04T19:30:05+09:00",
            "checked_at":"2026-12-04T19:30:05+09:00","level":"{level}","findings":[{findings}],
            "added_later":true}}"#
        )
    }

    const USB: &str = r#"{"id":"win-usb-selective-suspend","level":"look",
        "text":{"en":"USB power saving is on","ja":"USBの省電力が有効です"}}"#;
    const INFO: &str = r#"{"id":"note","level":"info","text":{"en":"Note","ja":"メモ"}}"#;

    #[test]
    fn clear_look_and_alert() {
        assert_eq!(judge(&file("clear", ""), now()), PcCheck::Clear);
        assert_eq!(
            judge(&file("look", &format!("{INFO},{USB}")), now()),
            PcCheck::Look {
                count: 1,
                first: Some(Text {
                    en: "USB power saving is on".into(),
                    ja: "USBの省電力が有効です".into()
                })
            }
        );
        // 規則以外の理由で上がったときは、件数が0。
        assert_eq!(
            judge(&file("alert", ""), now()),
            PcCheck::Alert {
                count: 0,
                first: None
            }
        );
    }

    #[test]
    fn anything_uncertain_is_unknown_never_clear() {
        let unknown = |why| PcCheck::Unknown { why };
        assert_eq!(judge(&file("unknown", ""), now()), unknown(Why::NotJudged));
        assert_eq!(judge("{ not json", now()), unknown(Why::Broken));
        assert_eq!(judge("{}", now()), unknown(Why::Broken));
        assert_eq!(
            judge(
                &file("clear", "").replace("\"format\":1", "\"format\":2"),
                now()
            ),
            unknown(Why::Format)
        );
        assert_eq!(
            judge(&file("mystery", ""), now()),
            unknown(Why::Broken),
            "an unknown level is not clear"
        );
        assert_eq!(
            judge(
                &file("clear", "").replace("2026-12-04T19:30:05+09:00", "yesterday"),
                now()
            ),
            unknown(Why::Broken)
        );
        assert_eq!(
            judge(&file("clear", ""), now() + Duration::minutes(11)),
            unknown(Why::Old)
        );
        assert_eq!(
            judge(&file("clear", ""), now() - Duration::minutes(11)),
            unknown(Why::Ahead)
        );
        // 時刻の表し方（ずれの書き方）が違っても、同じ瞬間なら同じに扱う。
        assert_eq!(
            judge(
                &file("clear", "").replace("2026-12-04T19:30:05+09:00", "2026-12-04T10:30:05Z"),
                now()
            ),
            PcCheck::Clear
        );
    }

    #[test]
    fn missing_large_and_binary_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("status.json");
        assert_eq!(read(&path, now()), PcCheck::Absent);
        std::fs::write(&path, vec![b' '; MAX_BYTES as usize + 1]).unwrap();
        assert_eq!(
            read(&path, now()),
            PcCheck::Unknown {
                why: Why::Unreadable
            }
        );
        std::fs::write(&path, [0xff, 0xfe]).unwrap();
        assert_eq!(
            read(&path, now()),
            PcCheck::Unknown {
                why: Why::Unreadable
            }
        );
        std::fs::write(&path, file("clear", "")).unwrap();
        assert_eq!(read(&path, now()), PcCheck::Clear);
    }
}
