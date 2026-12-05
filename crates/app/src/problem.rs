//! 起動できなかったときの知らせ方。
//!
//! 常駐アプリには文字を出す窓がないので、説明を書いた小さなページを既定のブラウザで開く。

use std::fs;
use std::path::{Path, PathBuf};

use crate::engine::StartError;

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// 説明のページを書く。置き場に書けなければ、一時フォルダに書く。
pub fn write_page(data_dir: Option<&Path>, error: &StartError) -> std::io::Result<PathBuf> {
    let (ja, en) = error.explain();
    let page = format!(
        "<!doctype html>\n<meta charset=\"utf-8\">\n<title>SPLITFEED</title>\n\
         <body style=\"background:#20262b;color:#e8ecee;font:16px/1.7 system-ui,sans-serif;padding:48px;max-width:640px\">\n\
         <h1 style=\"font-size:20px\">SPLITFEED を起動できませんでした</h1>\n<p>{}</p>\n\
         <h1 style=\"font-size:20px;margin-top:32px\">SPLITFEED could not start</h1>\n<p>{}</p>\n",
        escape(&ja),
        escape(&en),
    );
    let name = "startup-problem.html";
    if let Some(dir) = data_dir {
        let path = dir.join(name);
        if fs::write(&path, &page).is_ok() {
            return Ok(path);
        }
    }
    let path = std::env::temp_dir().join(format!("splitfeed-{name}"));
    fs::write(&path, page)?;
    Ok(path)
}
