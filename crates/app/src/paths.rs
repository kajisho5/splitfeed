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
