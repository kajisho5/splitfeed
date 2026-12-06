//! PC の通知（Windows のトースト、macOS の通知センター）。
//!
//! 何を知らせるかは窓口が決める。ここは、文にして OS に渡すだけ。
//! 文に入るのは、配信先の表示名と起きたことだけ。キーとアドレスは入らない。

use splitfeed_core::InputId;
use splitfeed_observe::alerts::{Alert, AlertKind};

/// 知らせの文（日本語、英語）。
pub fn text(alert: &Alert) -> (String, String) {
    let name = alert.name.as_str();
    let (input_ja, input_en) = match alert.input {
        Some(InputId::Landscape) => ("横型", "landscape"),
        Some(InputId::Portrait) => ("縦型", "portrait"),
        None => ("", ""),
    };
    match alert.kind {
        AlertKind::DestinationDropped => (
            format!("{name}：切れました。入り直しています"),
            format!("{name}: disconnected. Reconnecting"),
        ),
        AlertKind::DestinationAttention => (
            format!("{name}：止まっています。管理画面で確かめてください"),
            format!("{name}: stopped. Check the dashboard"),
        ),
        AlertKind::InputLost => (
            format!("OBS からの入力（{input_ja}）が切れました"),
            format!("The input from OBS ({input_en}) was lost"),
        ),
        AlertKind::RecordingStopped => (
            format!("録画（{input_ja}）が止まりました。管理画面で確かめてください"),
            format!("Recording ({input_en}) stopped. Check the dashboard"),
        ),
        AlertKind::Test => (
            "ためしの通知です".to_owned(),
            "This is a test notification".to_owned(),
        ),
    }
}

/// OS の通知を出す道具。
#[cfg(any(windows, target_os = "macos"))]
pub struct Desktop;

#[cfg(windows)]
impl splitfeed_api::Notifier for Desktop {
    fn notify(&self, alert: &Alert) -> Result<(), String> {
        use tauri_winrt_notification::Toast;
        let (ja, en) = text(alert);
        // インストーラーで登録していないアプリは、自分の名前では出せない。
        // OS に初めからある送り主の名前を借りる（題に SPLITFEED と書く）。
        Toast::new(Toast::POWERSHELL_APP_ID)
            .title("SPLITFEED")
            .text1(&ja)
            .text2(&en)
            .show()
            .map_err(|error| error.to_string())
    }
}

#[cfg(target_os = "macos")]
impl splitfeed_api::Notifier for Desktop {
    fn notify(&self, alert: &Alert) -> Result<(), String> {
        use std::sync::OnceLock;
        /// アプリの束（.app）の名前。`packaging/macos/Info.plist` と同じ。
        const BUNDLE: &str = "com.seventhwell.splitfeed";
        static SENDER: OnceLock<Result<(), String>> = OnceLock::new();
        // 送り主を名乗れなかったら、出せなかったことにする（別のアプリの名前では出さない）。
        SENDER
            .get_or_init(|| {
                mac_notification_sys::set_application(BUNDLE)
                    .map_err(|error| format!("the sender could not be set: {error}"))
            })
            .clone()?;
        let (ja, en) = text(alert);
        let message = format!("{ja}\n{en}");
        mac_notification_sys::Notification::new()
            .title("SPLITFEED")
            .message(&message)
            .asynchronous(true)
            .send()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

/// フォルダを、OS のファイルの一覧（エクスプローラー、Finder）で開く道具。
#[cfg(any(windows, target_os = "macos"))]
pub struct Folders;

#[cfg(any(windows, target_os = "macos"))]
impl splitfeed_api::FolderOpener for Folders {
    fn open(&self, dir: &std::path::Path) -> Result<(), String> {
        // OS に初めからある道具に、フォルダの場所だけを渡す。開いた窓の終わりは待たない。
        #[cfg(windows)]
        const TOOL: &str = "explorer.exe";
        #[cfg(target_os = "macos")]
        const TOOL: &str = "/usr/bin/open";
        std::process::Command::new(TOOL)
            .arg(dir)
            .spawn()
            .map(drop)
            .map_err(|error| error.kind().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_names_the_destination_and_what_happened() {
        let (ja, en) = text(&Alert {
            kind: AlertKind::DestinationDropped,
            name: "みなと配信".to_owned(),
            input: Some(InputId::Landscape),
        });
        assert_eq!(ja, "みなと配信：切れました。入り直しています");
        assert_eq!(en, "みなと配信: disconnected. Reconnecting");
        let (ja, en) = text(&Alert {
            kind: AlertKind::InputLost,
            name: String::new(),
            input: Some(InputId::Portrait),
        });
        assert!(ja.contains("縦型") && en.contains("portrait"));
        for kind in [
            AlertKind::DestinationAttention,
            AlertKind::RecordingStopped,
            AlertKind::Test,
        ] {
            let (ja, en) = text(&Alert {
                kind,
                name: "あおぞら動画".to_owned(),
                input: Some(InputId::Landscape),
            });
            assert!(!ja.is_empty() && !en.is_empty());
        }
    }
}
