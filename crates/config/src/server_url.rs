//! 配信先の URL。
//!
//! 画面では `rtmps://live.example.com/app` の形で入力させ、キーは別の欄にする。
//! URL に利用者名・パスワード・問い合わせ（`?` 以降）を入れさせない。キーが紛れ込むのを防ぐため。

use splitfeed_core::Scheme;
use thiserror::Error;
use url::{Host, Url};

/// RTMP の決まったポート。
const RTMP_PORT: u16 = 1935;
/// RTMPS でポートを省いたときに使うポート。
const RTMPS_PORT: u16 = 443;
const MAX_LEN: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerUrl {
    pub scheme: Scheme,
    /// 名前、または IP アドレス（IPv6 は角かっこなし）。
    pub host: String,
    pub port: u16,
    /// アプリ名。先頭と末尾の `/` は含まない。
    pub app: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum UrlError {
    #[error("the URL is too long")]
    TooLong,
    #[error("the URL could not be read")]
    Malformed,
    #[error("only rtmp:// and rtmps:// are allowed")]
    Scheme,
    #[error("the URL must not contain a user name or password")]
    Credentials,
    #[error("the URL must not contain '?' or '#'")]
    QueryOrFragment,
    #[error("the URL has no host")]
    Host,
    #[error("the URL has no app name after the host")]
    App,
}

impl UrlError {
    /// 画面へ返す、理由の名前。
    pub fn code(self) -> &'static str {
        match self {
            UrlError::TooLong => "url_too_long",
            UrlError::Malformed => "url_malformed",
            UrlError::Scheme => "url_scheme",
            UrlError::Credentials => "url_credentials",
            UrlError::QueryOrFragment => "url_query",
            UrlError::Host => "url_host",
            UrlError::App => "url_app",
        }
    }
}

pub fn parse(input: &str) -> Result<ServerUrl, UrlError> {
    let input = input.trim();
    if input.len() > MAX_LEN {
        return Err(UrlError::TooLong);
    }
    let url = Url::parse(input).map_err(|_| UrlError::Malformed)?;
    let scheme = match url.scheme() {
        "rtmp" => Scheme::Rtmp,
        "rtmps" => Scheme::Rtmps,
        _ => return Err(UrlError::Scheme),
    };
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlError::Credentials);
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(UrlError::QueryOrFragment);
    }
    let host = match url.host() {
        Some(Host::Domain(name)) if !name.is_empty() => name.to_owned(),
        Some(Host::Ipv4(address)) => address.to_string(),
        Some(Host::Ipv6(address)) => address.to_string(),
        _ => return Err(UrlError::Host),
    };
    let port = url.port().unwrap_or(match scheme {
        Scheme::Rtmp => RTMP_PORT,
        Scheme::Rtmps => RTMPS_PORT,
    });
    if port == 0 {
        return Err(UrlError::Malformed);
    }
    let app = url.path().trim_matches('/').to_owned();
    if app.is_empty() {
        return Err(UrlError::App);
    }
    Ok(ServerUrl {
        scheme,
        host,
        port,
        app,
    })
}

impl ServerUrl {
    /// 画面に出す形。キーは含まない。
    pub fn display(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let default = match self.scheme {
            Scheme::Rtmp => RTMP_PORT,
            Scheme::Rtmps => RTMPS_PORT,
        };
        if self.port == default {
            format!("{}://{}/{}", self.scheme.as_str(), host, self.app)
        } else {
            format!(
                "{}://{}:{}/{}",
                self.scheme.as_str(),
                host,
                self.port,
                self.app
            )
        }
    }

    /// つなぐ先が、このPCや家の中のネットワークを指す番号かどうか（名前は調べない）。
    /// 外の配信サービスのつもりで内側の機器へつないでしまうのを、画面で注意するために使う。
    pub fn is_local_address(&self) -> bool {
        use std::net::IpAddr;
        if self.host.eq_ignore_ascii_case("localhost") {
            return true;
        }
        match self.host.parse::<IpAddr>() {
            Ok(IpAddr::V4(v4)) => {
                v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified()
            }
            Ok(IpAddr::V6(v6)) => {
                v6.is_loopback()
                    || v6.is_unspecified()
                    || v6.is_unique_local()
                    || v6.is_unicast_link_local()
            }
            Err(_) => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_plain_and_secure_urls() {
        let url = parse(" rtmp://live.example.com/app ").unwrap();
        assert_eq!(
            (url.scheme, url.host.as_str(), url.port, url.app.as_str()),
            (Scheme::Rtmp, "live.example.com", 1935, "app")
        );
        assert_eq!(url.display(), "rtmp://live.example.com/app");

        let url = parse("rtmps://live.example.com:8443/live2/extra/").unwrap();
        assert_eq!(
            (url.scheme, url.port, url.app.as_str()),
            (Scheme::Rtmps, 8443, "live2/extra")
        );
        assert_eq!(url.display(), "rtmps://live.example.com:8443/live2/extra");
        assert_eq!(parse("rtmps://live.example.com/app").unwrap().port, 443);

        let url = parse("rtmp://[2001:db8::1]:1936/app").unwrap();
        assert_eq!(url.host, "2001:db8::1");
        assert_eq!(url.display(), "rtmp://[2001:db8::1]:1936/app");
    }

    #[test]
    fn refuses_anything_that_could_carry_a_key_or_another_protocol() {
        assert_eq!(parse("http://example.com/app"), Err(UrlError::Scheme));
        assert_eq!(parse("file:///etc/passwd"), Err(UrlError::Scheme));
        assert_eq!(
            parse("rtmp://user:pass@example.com/app"),
            Err(UrlError::Credentials)
        );
        assert_eq!(
            parse("rtmp://user@example.com/app"),
            Err(UrlError::Credentials)
        );
        assert_eq!(
            parse("rtmp://example.com/app?key=abc"),
            Err(UrlError::QueryOrFragment)
        );
        assert_eq!(
            parse("rtmp://example.com/app#frag"),
            Err(UrlError::QueryOrFragment)
        );
        assert_eq!(parse("rtmp://example.com"), Err(UrlError::App));
        assert_eq!(parse("rtmp://example.com/"), Err(UrlError::App));
        assert_eq!(parse("example.com/app"), Err(UrlError::Malformed));
        assert_eq!(parse(""), Err(UrlError::Malformed));
        assert_eq!(
            parse(&format!("rtmp://example.com/{}", "a".repeat(600))),
            Err(UrlError::TooLong)
        );
    }

    #[test]
    fn notices_local_addresses() {
        for local in [
            "rtmp://127.0.0.1/app",
            "rtmp://localhost/app",
            "rtmp://192.168.1.20/app",
            "rtmp://10.0.0.5/app",
            "rtmp://[::1]/app",
            "rtmp://[fd00::1]/app",
        ] {
            assert!(parse(local).unwrap().is_local_address(), "{local}");
        }
        assert!(
            !parse("rtmp://live.example.com/app")
                .unwrap()
                .is_local_address()
        );
        assert!(!parse("rtmp://203.0.113.9/app").unwrap().is_local_address());
    }
}
