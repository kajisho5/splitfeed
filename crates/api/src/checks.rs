//! 配信前チェック。OBS から届いた映像を、配信先のひな形の目安と比べる。
//!
//! 出すのは注意だけで、配信を止めはしない（目安は変わりうるので、決めるのは人）。
//! 目安を持たない配信先（ひな形を使っていない、公式に数字がない）とは比べない。

use serde::Serialize;
use splitfeed_config::services::{self, Portrait};
use splitfeed_config::{ConfigFile, DestinationEntry};
use splitfeed_core::InputId;
use splitfeed_core::snapshot::InputView;

/// 測った値が目安をこれだけ超えるまでは、注意にしない（1秒ごとの値の揺れで出たり消えたりさせない）。
const TOLERANCE_PERCENT: u64 = 10;

/// 入口（横型・縦型）と、届いた映像の向きが合っているか。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    Ok,
    /// 入れ違い。
    Mismatch,
    /// 送り手が幅と高さを名乗っていないので、分からない。
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WarningKind {
    /// キーフレームの間隔が長い。`measured`・`limit` はミリ秒。
    KeyframeInterval,
    /// ビットレートが高い。`measured`・`limit` は kbps。
    Bitrate,
    /// このサービスは、縦型の映像を受けない（か、受け付けないことがある）。
    PortraitDiscouraged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Warning {
    pub kind: WarningKind,
    /// どの配信先の目安か。
    pub destination: String,
    pub measured: Option<u64>,
    pub limit: Option<u64>,
}

/// 入力1本ぶんの結果。入力が届いているときだけ作る。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InputCheck {
    pub input: InputId,
    pub orientation: Orientation,
    pub warnings: Vec<Warning>,
}

fn orientation(input: &InputView) -> Orientation {
    match (input.width, input.height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => {
            let wrong = match input.id {
                InputId::Landscape => height > width,
                InputId::Portrait => width > height,
            };
            if wrong {
                Orientation::Mismatch
            } else {
                Orientation::Ok
            }
        }
        _ => Orientation::Unknown,
    }
}

fn exceeds(measured: u64, limit: u64) -> bool {
    measured * 100 > limit * (100 + TOLERANCE_PERCENT)
}

fn warnings_for(input: &InputView, entry: &DestinationEntry) -> Vec<Warning> {
    let Some(service) = entry.service.as_deref().and_then(services::find) else {
        return Vec::new();
    };
    let warning = |kind, measured, limit| Warning {
        kind,
        destination: entry.id.clone(),
        measured,
        limit,
    };
    let mut warnings = Vec::new();
    if let (Some(measured), Some(limit)) =
        (input.keyframe_interval_max_ms, service.keyframe_limit_ms())
        && exceeds(u64::from(measured), u64::from(limit))
    {
        warnings.push(warning(
            WarningKind::KeyframeInterval,
            Some(u64::from(measured)),
            Some(u64::from(limit)),
        ));
    }
    let measured_kbps = input.bitrate_bps / 1000;
    if let Some(limit) = service.max_video_kbps
        && exceeds(measured_kbps, u64::from(limit))
    {
        warnings.push(warning(
            WarningKind::Bitrate,
            Some(measured_kbps),
            Some(u64::from(limit)),
        ));
    }
    if input.id == InputId::Portrait && service.portrait == Portrait::Discouraged {
        warnings.push(warning(WarningKind::PortraitDiscouraged, None, None));
    }
    warnings
}

/// 届いている入力それぞれを、その入力を送る予定の配信先の目安と比べる。
pub fn evaluate(config: &ConfigFile, inputs: &[InputView]) -> Vec<InputCheck> {
    inputs
        .iter()
        .filter(|input| input.state == "publishing")
        .map(|input| InputCheck {
            input: input.id,
            orientation: orientation(input),
            warnings: config
                .destinations
                .iter()
                .filter(|entry| {
                    entry.enabled && entry.input == input.id && config.in_active_set(&entry.id)
                })
                .flat_map(|entry| warnings_for(input, entry))
                .collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use splitfeed_config::{CredentialMode, SetEntry};
    use splitfeed_core::Scheme;

    fn input(id: InputId, width: u32, height: u32, kbps: u64, keyframe_ms: u32) -> InputView {
        InputView {
            id,
            state: "publishing",
            since_unix_ms: None,
            bitrate_bps: kbps * 1000,
            received_bytes: 0,
            messages: 0,
            last_message_unix_ms: None,
            last_end_reason: None,
            video_codec: None,
            video_codec_verified: None,
            audio_codec: None,
            width: (width > 0).then_some(width),
            height: (height > 0).then_some(height),
            framerate: None,
            keyframe_interval_min_ms: (keyframe_ms > 0).then_some(keyframe_ms),
            keyframe_interval_max_ms: (keyframe_ms > 0).then_some(keyframe_ms),
            timestamp_regressions: 0,
            ignored_messages: 0,
        }
    }

    fn entry(id: &str, input: InputId, service: Option<&str>) -> DestinationEntry {
        DestinationEntry {
            id: id.to_owned(),
            name: "あおぞら動画".to_owned(),
            enabled: true,
            input,
            scheme: Scheme::Rtmps,
            host: "live.example.com".to_owned(),
            port: 443,
            app: "app".to_owned(),
            credential: CredentialMode::Saved,
            service: service.map(str::to_owned),
        }
    }

    fn config(destinations: Vec<DestinationEntry>) -> ConfigFile {
        ConfigFile {
            destinations,
            ..ConfigFile::default()
        }
    }

    #[test]
    fn orientation_follows_the_declared_size() {
        let cases = [
            (InputId::Landscape, 1920, 1080, Orientation::Ok),
            (InputId::Landscape, 1080, 1920, Orientation::Mismatch),
            (InputId::Portrait, 1080, 1920, Orientation::Ok),
            (InputId::Portrait, 1920, 1080, Orientation::Mismatch),
            (InputId::Landscape, 1080, 1080, Orientation::Ok),
            (InputId::Landscape, 0, 0, Orientation::Unknown),
        ];
        for (id, width, height, expected) in cases {
            let checks = evaluate(&config(vec![]), &[input(id, width, height, 6000, 2000)]);
            assert_eq!(checks[0].orientation, expected, "{id:?} {width}x{height}");
            assert!(checks[0].warnings.is_empty());
        }
    }

    #[test]
    fn warns_only_against_guidance_the_service_has() {
        let config = config(vec![
            entry("tw", InputId::Landscape, Some("twitch")),
            entry("yt", InputId::Landscape, Some("youtube")),
            entry("own", InputId::Landscape, None),
        ]);
        // 目安どおりなら何も出ない（揺れの分は見逃す）。
        let fine = evaluate(
            &config,
            &[input(InputId::Landscape, 1920, 1080, 6300, 2033)],
        );
        assert!(fine[0].warnings.is_empty(), "{:?}", fine[0].warnings);

        // 4秒：Twitch（2秒）は注意、YouTube Live（4秒以下）は注意なし。
        let slow = evaluate(
            &config,
            &[input(InputId::Landscape, 1920, 1080, 6000, 4000)],
        );
        assert_eq!(
            slow[0].warnings,
            [Warning {
                kind: WarningKind::KeyframeInterval,
                destination: "tw".to_owned(),
                measured: Some(4000),
                limit: Some(2000),
            }]
        );

        // 9000 kbps：上限の数字を持つ Twitch だけ注意。
        let heavy = evaluate(
            &config,
            &[input(InputId::Landscape, 1920, 1080, 9000, 2000)],
        );
        assert_eq!(heavy[0].warnings.len(), 1);
        assert_eq!(heavy[0].warnings[0].kind, WarningKind::Bitrate);
        assert_eq!(heavy[0].warnings[0].limit, Some(6000));

        // まだ測れていない項目は、注意にしない。
        let unknown = evaluate(&config, &[input(InputId::Landscape, 0, 0, 0, 0)]);
        assert!(unknown[0].warnings.is_empty());
    }

    #[test]
    fn looks_only_at_destinations_that_will_be_sent_this_input() {
        let mut config = config(vec![
            entry("tw", InputId::Portrait, Some("twitch")),
            entry("off", InputId::Portrait, Some("twitch")),
            entry("out", InputId::Portrait, Some("twitch")),
            entry("wide", InputId::Landscape, Some("twitch")),
        ]);
        config.destinations[1].enabled = false;
        config.sets = vec![SetEntry {
            id: "s1".to_owned(),
            name: "ふだん".to_owned(),
            destinations: vec!["tw".to_owned(), "off".to_owned(), "wide".to_owned()],
        }];
        config.active_set = Some("s1".to_owned());
        let checks = evaluate(&config, &[input(InputId::Portrait, 1080, 1920, 3000, 2000)]);
        assert_eq!(checks.len(), 1);
        assert_eq!(
            checks[0].warnings,
            [Warning {
                kind: WarningKind::PortraitDiscouraged,
                destination: "tw".to_owned(),
                measured: None,
                limit: None,
            }]
        );

        // 届いていない入力は調べない。
        let mut idle = input(InputId::Portrait, 1080, 1920, 3000, 2000);
        idle.state = "idle";
        assert!(evaluate(&config, &[idle]).is_empty());
    }
}
