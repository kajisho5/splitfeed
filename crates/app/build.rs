//! 画面のファイル（web/dist）が出来ているかを確かめる。無いまま進むと、
//! 埋め込みの所で分かりにくいエラーになるので、ここで作り方を伝える。
//!
//! Windows 向けには、実行ファイルにアイコンと製品名・バージョンを入れる。
//! 署名（SignPath）の決まりで、製品名はプロジェクト名と同じにする。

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

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let icon =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/windows/splitfeed.ico");
        println!("cargo::rerun-if-changed={}", icon.display());
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon(&icon.to_string_lossy())
            .set("ProductName", "SPLITFEED")
            .set("FileDescription", "SPLITFEED")
            .set("OriginalFilename", "splitfeed.exe")
            .set("LegalCopyright", "MIT License");
        if let Err(error) = resource.compile() {
            panic!("Windows 用の情報（アイコン・製品名）を入れられませんでした：{error}");
        }
    }
}
