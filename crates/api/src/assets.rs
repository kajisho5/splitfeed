//! 画面のファイル。実物はアプリ本体が実行ファイルに埋め込み、ここへ渡す。

use std::borrow::Cow;

/// 画面のファイルの置き場。
pub trait Assets: Send + Sync + 'static {
    /// `index.html` や `assets/app.js` のような、先頭に `/` の付かない道で引く。
    fn get(&self, path: &str) -> Option<Cow<'static, [u8]>>;
}

/// 拡張子から種類を決める。画面が使う種類だけ。
pub fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}
