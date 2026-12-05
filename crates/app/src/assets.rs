//! 実行ファイルに埋め込んだ画面のファイル。

use std::borrow::Cow;

use rust_embed::RustEmbed;
use splitfeed_api::Assets;

#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct Dist;

pub struct Embedded;

impl Assets for Embedded {
    fn get(&self, path: &str) -> Option<Cow<'static, [u8]>> {
        Dist::get(path).map(|file| file.data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_and_its_script_are_embedded() {
        let page = Embedded.get("index.html").expect("index.html");
        let page = std::str::from_utf8(&page).unwrap();
        // 画面が読み込む JS と CSS も、同じ埋め込みから引けること。
        for attribute in ["src=\"/", "href=\"/"] {
            let start = page.find(attribute).expect("an asset link") + attribute.len();
            let end = start + page[start..].find('"').unwrap();
            assert!(
                Embedded.get(&page[start..end]).is_some(),
                "{}",
                &page[start..end]
            );
        }
        assert!(Embedded.get("no-such-file.js").is_none());
    }
}
