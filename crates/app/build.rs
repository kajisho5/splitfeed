//! 画面のファイル（web/dist）が出来ているかを確かめる。無いまま進むと、
//! 埋め込みの所で分かりにくいエラーになるので、ここで作り方を伝える。

use std::path::Path;

fn main() {
    let dist = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    println!("cargo::rerun-if-changed={}", dist.display());
    if !dist.join("index.html").is_file() {
        panic!(
            "画面のファイルがありません（{}）。先に `cd web && npm ci && npm run build` を実行してください。",
            dist.display()
        );
    }
}
