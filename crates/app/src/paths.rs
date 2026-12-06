//! データの置き場。

use std::env;
use std::path::PathBuf;

/// 置き場を上書きする環境変数（テストや、置き場を変えたい人のため）。
pub const DATA_DIR_ENV: &str = "SPLITFEED_DATA_DIR";

fn non_empty(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// 設定・キー・受け渡しファイルを置くフォルダ。決められないOSや環境では `None`。
///
/// - Windows：`%LOCALAPPDATA%\SplitFeed\`
/// - macOS：`~/Library/Application Support/SplitFeed/`
/// - ほか：`$XDG_DATA_HOME/splitfeed/`、なければ `~/.local/share/splitfeed/`
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = non_empty(DATA_DIR_ENV) {
        return Some(dir);
    }
    #[cfg(windows)]
    {
        non_empty("LOCALAPPDATA").map(|base| base.join("SplitFeed"))
    }
    #[cfg(target_os = "macos")]
    {
        non_empty("HOME").map(|home| home.join("Library/Application Support/SplitFeed"))
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        non_empty("XDG_DATA_HOME")
            .or_else(|| non_empty("HOME").map(|home| home.join(".local/share")))
            .map(|base| base.join("splitfeed"))
    }
}

/// 録画の置き場所を決めていないときに使うフォルダ。
///
/// - Windows：`%USERPROFILE%\Videos\SPLITFEED`（「ビデオ」の下）
/// - macOS：`~/Movies/SPLITFEED`（「ムービー」の下）
/// - ほか：`~/Videos/SPLITFEED`
///
/// データの置き場を環境変数で変えているとき（テストなど）と、上の場所を決められないときは、
/// データの置き場の下の `recordings`。
pub fn default_recording_dir(data_dir: &std::path::Path) -> PathBuf {
    let videos = if non_empty(DATA_DIR_ENV).is_some() {
        None
    } else if cfg!(windows) {
        non_empty("USERPROFILE").map(|home| home.join("Videos"))
    } else if cfg!(target_os = "macos") {
        non_empty("HOME").map(|home| home.join("Movies"))
    } else {
        non_empty("HOME").map(|home| home.join("Videos"))
    };
    match videos {
        Some(videos) => videos.join("SPLITFEED"),
        None => data_dir.join("recordings"),
    }
}
