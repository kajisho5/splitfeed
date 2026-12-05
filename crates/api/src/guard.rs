//! 接続元の検査。
//!
//! 管理画面は 127.0.0.1 で待ち受けるが、それだけでは足りない。利用者が開いた別のサイトが、
//! ブラウザを使ってこの窓口へ要求を送れるからである（名前を 127.0.0.1 に向け直す攻撃も含む）。
//! そこで、要求に付いてくる Host と Origin が自分自身のものかを確かめる。

use std::net::SocketAddr;

use axum::http::{HeaderMap, Method, header};

/// 合い鍵を入れるクッキーの名前。
pub const SESSION_COOKIE: &str = "splitfeed_session";
/// CSRF 用の合言葉を入れるヘッダーの名前。
pub const CSRF_HEADER: &str = "x-csrf-token";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// 同じPCの中からの接続ではない。
    NotLoopback,
    /// Host が自分のものではない。
    Host,
    /// Origin が自分のものではない、または状態を変える要求なのに Origin がない。
    Origin,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Refusal::NotLoopback => "not_loopback",
            Refusal::Host => "bad_host",
            Refusal::Origin => "bad_origin",
        }
    }
}

/// 自分自身を指す Host の一覧（ポート付き）。
fn own_hosts(port: u16) -> [String; 3] {
    [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ]
}

/// 要求を受けてよいか。
///
/// `allow_null_origin` は、一回限りのコードを送る要求のときだけ `true`。
/// あの要求は手元のファイルから送られるので、Origin が `null` になる。
pub fn check(
    peer: SocketAddr,
    port: u16,
    method: &Method,
    headers: &HeaderMap,
    allow_null_origin: bool,
) -> Result<(), Refusal> {
    if !peer.ip().is_loopback() {
        return Err(Refusal::NotLoopback);
    }
    let hosts = own_hosts(port);
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .ok_or(Refusal::Host)?;
    if !hosts.iter().any(|own| own.eq_ignore_ascii_case(host)) {
        return Err(Refusal::Host);
    }

    let changes_state = !matches!(*method, Method::GET | Method::HEAD);
    match headers.get(header::ORIGIN) {
        None if changes_state => Err(Refusal::Origin),
        None => Ok(()),
        Some(value) => {
            let origin = value.to_str().map_err(|_| Refusal::Origin)?;
            let own = hosts
                .iter()
                .any(|host| origin.eq_ignore_ascii_case(&format!("http://{host}")));
            if own || (allow_null_origin && origin == "null") {
                Ok(())
            } else {
                Err(Refusal::Origin)
            }
        }
    }
}

/// クッキーから合い鍵を取り出す。
pub fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == SESSION_COOKIE)
        .map(|(_, value)| value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    const PORT: u16 = 8765;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.append(*name, HeaderValue::from_static(value));
        }
        map
    }

    fn local() -> SocketAddr {
        "127.0.0.1:50000".parse().unwrap()
    }

    #[test]
    fn own_host_and_origin_pass() {
        for host in [
            "127.0.0.1:8765",
            "localhost:8765",
            "LOCALHOST:8765",
            "[::1]:8765",
        ] {
            assert_eq!(
                check(
                    local(),
                    PORT,
                    &Method::GET,
                    &headers(&[("host", host)]),
                    false
                ),
                Ok(())
            );
        }
        let own = headers(&[
            ("host", "127.0.0.1:8765"),
            ("origin", "http://127.0.0.1:8765"),
        ]);
        assert_eq!(check(local(), PORT, &Method::POST, &own, false), Ok(()));
        let via_name = headers(&[
            ("host", "localhost:8765"),
            ("origin", "http://localhost:8765"),
        ]);
        assert_eq!(
            check(local(), PORT, &Method::DELETE, &via_name, false),
            Ok(())
        );
    }

    #[test]
    fn foreign_hosts_are_refused() {
        // 名前を 127.0.0.1 に向け直す攻撃では、Host が攻撃者の名前になる。
        for host in [
            "evil.example:8765",
            "127.0.0.1",
            "127.0.0.1:9999",
            "127.0.0.1:8765.evil.example",
        ] {
            assert_eq!(
                check(
                    local(),
                    PORT,
                    &Method::GET,
                    &headers(&[("host", host)]),
                    false
                ),
                Err(Refusal::Host),
                "{host}"
            );
        }
        assert_eq!(
            check(local(), PORT, &Method::GET, &HeaderMap::new(), false),
            Err(Refusal::Host)
        );
    }

    #[test]
    fn foreign_origins_are_refused() {
        for origin in [
            "http://evil.example",
            "https://127.0.0.1:8765",
            "http://127.0.0.1:9999",
            "http://127.0.0.1:8765.evil.example",
            "null",
        ] {
            let request = headers(&[("host", "127.0.0.1:8765"), ("origin", origin)]);
            assert_eq!(
                check(local(), PORT, &Method::POST, &request, false),
                Err(Refusal::Origin),
                "{origin}"
            );
            assert_eq!(
                check(local(), PORT, &Method::GET, &request, false),
                Err(Refusal::Origin),
                "{origin}"
            );
        }
        // 状態を変える要求には Origin が要る。
        assert_eq!(
            check(
                local(),
                PORT,
                &Method::POST,
                &headers(&[("host", "127.0.0.1:8765")]),
                false
            ),
            Err(Refusal::Origin)
        );
    }

    #[test]
    fn null_origin_is_allowed_only_where_asked() {
        let request = headers(&[("host", "127.0.0.1:8765"), ("origin", "null")]);
        assert_eq!(check(local(), PORT, &Method::POST, &request, true), Ok(()));
        let foreign = headers(&[
            ("host", "127.0.0.1:8765"),
            ("origin", "http://evil.example"),
        ]);
        assert_eq!(
            check(local(), PORT, &Method::POST, &foreign, true),
            Err(Refusal::Origin)
        );
    }

    #[test]
    fn connections_from_other_machines_are_refused() {
        let peer: SocketAddr = "192.168.1.9:50000".parse().unwrap();
        assert_eq!(
            check(
                peer,
                PORT,
                &Method::GET,
                &headers(&[("host", "127.0.0.1:8765")]),
                false
            ),
            Err(Refusal::NotLoopback)
        );
    }

    #[test]
    fn finds_the_session_cookie() {
        let request = headers(&[("cookie", "other=1; splitfeed_session=abc123; x=y")]);
        assert_eq!(session_token(&request), Some("abc123"));
        assert_eq!(session_token(&headers(&[("cookie", "other=1")])), None);
        assert_eq!(session_token(&HeaderMap::new()), None);
        // 似た名前にだまされない。
        assert_eq!(
            session_token(&headers(&[("cookie", "xsplitfeed_session=evil")])),
            None
        );
    }
}
