//! 一回限りのコードを、ブラウザへ渡すための小さなファイル。
//!
//! コードを URL に載せると履歴やログに残るので、載せない。代わりに、本人だけが読めるファイルに
//! 「管理画面へコードを送るフォーム」を書き、それを既定のブラウザで開く。
//! コードは60秒・1回で無効になり、ファイルは使われたら（遅くとも期限が来たら）消す。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use splitfeed_core::Secret;

const FILE_NAME: &str = "open-dashboard.html";

pub fn path_in(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

/// ファイルを書く。前のものが残っていたら置き換える。
pub fn write(dir: &Path, admin: SocketAddr, code: &Secret) -> io::Result<PathBuf> {
    let path = path_in(dir);
    remove(dir)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // 本人だけが読み書きできる。Windows では、置き場（%LOCALAPPDATA%）が本人専用。
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    // コードは16進の文字だけなので、そのまま属性に入れてよい。
    let page = format!(
        "<!doctype html>\n<meta charset=\"utf-8\">\n<meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>SPLITFEED</title>\n\
         <form method=\"post\" action=\"http://{admin}/api/session\">\n\
         <input type=\"hidden\" name=\"code\" value=\"{code}\">\n\
         <button>SPLITFEED を開く / Open SPLITFEED</button>\n\
         </form>\n\
         <script>document.forms[0].submit()</script>\n",
        code = code.expose(),
    );
    file.write_all(page.as_bytes())?;
    file.sync_all()?;
    Ok(path)
}

/// ファイルを消す。無ければ何もしない。
pub fn remove(dir: &Path) -> io::Result<()> {
    match fs::remove_file(path_in(dir)) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_posts_the_code_and_never_puts_it_in_a_url() {
        let dir = tempfile::tempdir().unwrap();
        let code = Secret::new("0123abcd".repeat(8));
        let admin: SocketAddr = "127.0.0.1:8765".parse().unwrap();
        let path = write(dir.path(), admin, &code).unwrap();
        let page = fs::read_to_string(&path).unwrap();
        assert!(page.contains("method=\"post\""));
        assert!(page.contains("action=\"http://127.0.0.1:8765/api/session\""));
        assert!(page.contains(&format!("name=\"code\" value=\"{}\"", code.expose())));
        // コードが出てくるのは、送信する値の1か所だけ（URL には載せない）。
        assert_eq!(page.matches(code.expose()).count(), 1);
        assert!(!page.contains('?'));

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        // 書き直すと、前のコードは残らない。
        let next = Secret::new("89efcdab".repeat(8));
        write(dir.path(), admin, &next).unwrap();
        let page = fs::read_to_string(&path).unwrap();
        assert!(!page.contains(code.expose()));

        remove(dir.path()).unwrap();
        assert!(!path.exists());
        remove(dir.path()).unwrap();
    }
}
