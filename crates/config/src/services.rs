//! 配信先のひな形。
//!
//! 入れるのは、公式の資料で確かめられた値だけ（調べた日：2026-12-05。根拠は `docs/v1-design.md` の6章）。
//! 接続先は、公式の資料に文字列が載っているものだけを持つ。ほかは人に貼ってもらう。
//! 目安の数字は変わりうるので、リリースのたびに見直す。

use serde::Serialize;
use splitfeed_core::Scheme;

use crate::model::CredentialMode;

/// 公式の資料に載っている接続先。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Endpoint {
    pub scheme: Scheme,
    pub host: &'static str,
    pub port: u16,
    pub app: &'static str,
}

/// 縦型の映像を、ふつうの1本の RTMP で受けるかどうか。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Portrait {
    /// 公式に記載がない。
    Unknown,
    /// 受ける。
    Accepted,
    /// 受けない、または受け付けないことがある。
    Discouraged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Service {
    pub id: &'static str,
    /// 画面に出す名前（サービスの名前なので訳さない）。
    pub name: &'static str,
    pub endpoint: Option<Endpoint>,
    /// キーの扱いの初期値。
    pub credential: CredentialMode,
    /// 映像ビットレートの上限の目安（kbps）。
    pub max_video_kbps: Option<u32>,
    /// キーフレーム間隔の、すすめられている値（ミリ秒）。
    pub keyframe_recommended_ms: Option<u32>,
    /// キーフレーム間隔の、超えてはいけない値（ミリ秒）。無ければ、すすめられている値と比べる。
    pub keyframe_max_ms: Option<u32>,
    pub portrait: Portrait,
}

pub const SERVICES: &[Service] = &[
    Service {
        id: "twitch",
        name: "Twitch",
        // https://ingest.twitch.tv/ingests の url_template_secure
        endpoint: Some(Endpoint {
            scheme: Scheme::Rtmps,
            host: "ingest.global-contribute.live-video.net",
            port: 443,
            app: "app",
        }),
        credential: CredentialMode::Saved,
        max_video_kbps: Some(6000),
        keyframe_recommended_ms: Some(2000),
        keyframe_max_ms: None,
        portrait: Portrait::Discouraged,
    },
    Service {
        id: "youtube",
        name: "YouTube Live",
        endpoint: None,
        credential: CredentialMode::Saved,
        // 解像度ごとに違うので、1つの上限としては比べない。
        max_video_kbps: None,
        keyframe_recommended_ms: Some(2000),
        keyframe_max_ms: Some(4000),
        portrait: Portrait::Accepted,
    },
    Service {
        id: "kick",
        name: "Kick",
        endpoint: None,
        credential: CredentialMode::Saved,
        max_video_kbps: Some(8000),
        keyframe_recommended_ms: Some(2000),
        keyframe_max_ms: None,
        portrait: Portrait::Unknown,
    },
    Service {
        id: "facebook",
        name: "Facebook Live",
        endpoint: None,
        credential: CredentialMode::EachTime,
        max_video_kbps: Some(9000),
        keyframe_recommended_ms: Some(2000),
        keyframe_max_ms: Some(4000),
        portrait: Portrait::Discouraged,
    },
    Service {
        id: "twitcasting",
        name: "ツイキャス",
        endpoint: None,
        credential: CredentialMode::Saved,
        // 上限は人が 1・6・60 Mbps から選ぶので、ここでは比べない。
        max_video_kbps: None,
        keyframe_recommended_ms: Some(2000),
        keyframe_max_ms: None,
        portrait: Portrait::Unknown,
    },
    Service {
        id: "x",
        name: "X",
        endpoint: None,
        credential: CredentialMode::Saved,
        // 公式の2つのページで数字が食い違うので、比べない。
        max_video_kbps: None,
        keyframe_recommended_ms: Some(3000),
        keyframe_max_ms: None,
        portrait: Portrait::Unknown,
    },
    Service {
        id: "17live",
        name: "17LIVE",
        endpoint: None,
        credential: CredentialMode::EachTime,
        max_video_kbps: None,
        keyframe_recommended_ms: Some(2000),
        keyframe_max_ms: None,
        portrait: Portrait::Accepted,
    },
];

pub fn find(id: &str) -> Option<&'static Service> {
    SERVICES.iter().find(|service| service.id == id)
}

impl Service {
    /// キーフレーム間隔が、これを超えたら注意を出す値。
    pub fn keyframe_limit_ms(&self) -> Option<u32> {
        self.keyframe_max_ms.or(self.keyframe_recommended_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server_url;

    #[test]
    fn ids_are_unique_and_endpoints_are_usable() {
        for (index, service) in SERVICES.iter().enumerate() {
            assert!(
                SERVICES[..index].iter().all(|other| other.id != service.id),
                "{} is listed twice",
                service.id
            );
            assert_eq!(find(service.id), Some(service));
            if let Some(endpoint) = service.endpoint {
                // 画面で貼るのと同じ読み取りに通る URL であること。
                let url = format!(
                    "{}://{}:{}/{}",
                    endpoint.scheme.as_str(),
                    endpoint.host,
                    endpoint.port,
                    endpoint.app
                );
                let parsed = server_url::parse(&url).expect("a usable url");
                assert_eq!(parsed.host, endpoint.host);
                assert_eq!(parsed.port, endpoint.port);
                assert_eq!(parsed.app, endpoint.app);
            }
            if let (Some(recommended), Some(max)) =
                (service.keyframe_recommended_ms, service.keyframe_max_ms)
            {
                assert!(recommended <= max);
            }
        }
        assert!(find("no-such-service").is_none());
    }

    #[test]
    fn only_officially_confirmed_endpoints_are_bundled() {
        let bundled: Vec<&str> = SERVICES
            .iter()
            .filter(|service| service.endpoint.is_some())
            .map(|service| service.id)
            .collect();
        assert_eq!(bundled, ["twitch"]);
    }
}
