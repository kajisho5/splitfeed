//! SPLITFEED 本体。
//!
//! 起動すると中継の受付を始め、Windows と macOS では常駐アイコンを出す。
//! `--headless` を付けるか、常駐アイコンを出せないOSでは、画面なしで動く。

// リリースの Windows では、黒い窓（コンソール）を出さない。
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assets;
mod engine;
mod handoff;
mod headless;
#[cfg(any(windows, target_os = "macos", test))]
mod notify;
mod paths;
mod problem;
#[cfg(any(windows, target_os = "macos"))]
mod tray;

use std::process::ExitCode;

use engine::{Engine, Options, StartError};

const USAGE: &str = "usage: splitfeed [--headless] [--version]";

fn report(data_dir: Option<&std::path::Path>, error: &StartError, show: bool) {
    eprintln!("splitfeed: {error}");
    match problem::write_page(data_dir, error) {
        Ok(page) if show => {
            if let Err(error) = open::that_detached(&page) {
                eprintln!("splitfeed: the explanation could not be shown: {error}");
            }
        }
        Ok(_) => {}
        Err(error) => eprintln!("splitfeed: the explanation could not be written: {error}"),
    }
}

fn main() -> ExitCode {
    let mut headless = !cfg!(any(windows, target_os = "macos"));
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--headless" => headless = true,
            "--version" => {
                println!("splitfeed {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }

    let Some(data_dir) = paths::data_dir() else {
        eprintln!(
            "splitfeed: the data folder could not be decided; set {}",
            paths::DATA_DIR_ENV
        );
        return ExitCode::FAILURE;
    };
    // ほかの仕事（スレッド）を始める前に聞く。始めたあとでは、OS によっては安全に聞けない。
    let utc_offset = time::UtcOffset::current_local_offset().unwrap_or_else(|_| {
        eprintln!("splitfeed: the local time zone could not be read; recordings are named in UTC");
        time::UtcOffset::UTC
    });
    let options = Options {
        utc_offset,
        notifier: notifier(headless),
        opener: opener(headless),
    };
    let engine = match Engine::start(&data_dir, options) {
        Ok(engine) => engine,
        Err(error) => {
            report(Some(&data_dir), &error, !headless);
            return ExitCode::FAILURE;
        }
    };

    if headless {
        return match headless::run(engine) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("splitfeed: {error}");
                ExitCode::FAILURE
            }
        };
    }
    run_tray(engine)
}

/// PC の通知を出す道具。常駐アイコンを出す起動の仕方のときだけ。
#[cfg(any(windows, target_os = "macos"))]
fn notifier(headless: bool) -> Option<std::sync::Arc<dyn splitfeed_api::Notifier>> {
    (!headless).then(|| std::sync::Arc::new(notify::Desktop) as _)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn notifier(_headless: bool) -> Option<std::sync::Arc<dyn splitfeed_api::Notifier>> {
    None
}

/// 録画のフォルダを開く道具。常駐アイコンを出す起動の仕方のときだけ。
#[cfg(any(windows, target_os = "macos"))]
fn opener(headless: bool) -> Option<std::sync::Arc<dyn splitfeed_api::FolderOpener>> {
    (!headless).then(|| std::sync::Arc::new(notify::Folders) as _)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn opener(_headless: bool) -> Option<std::sync::Arc<dyn splitfeed_api::FolderOpener>> {
    None
}

#[cfg(any(windows, target_os = "macos"))]
fn run_tray(engine: Engine) -> ExitCode {
    tray::run(engine)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn run_tray(engine: Engine) -> ExitCode {
    // ここには来ない（このOSでは、いつも画面なしで動く）。来たら、止めて知らせる。
    engine.shutdown();
    eprintln!("splitfeed: this system has no tray icon; run with --headless");
    ExitCode::FAILURE
}
