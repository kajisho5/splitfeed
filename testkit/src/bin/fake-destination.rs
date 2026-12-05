//! 偽の配信先を1つ立てる。画面のテスト（web/e2e）が、本物のアプリの相手として使う。
//!
//! 使い方：`fake-destination <ポート> [accept|reject-publish]`
//! 立ち上がったら `ready` と1行出し、止められるまで動く。

use std::net::SocketAddr;
use std::process::ExitCode;

use splitfeed_testkit::destination::FakeDestination;

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1);
    let port = arguments.next().and_then(|text| text.parse::<u16>().ok());
    let mode = arguments.next().unwrap_or_else(|| "accept".to_owned());
    let (Some(port), true) = (port, matches!(mode.as_str(), "accept" | "reject-publish")) else {
        eprintln!("usage: fake-destination <port> [accept|reject-publish]");
        return ExitCode::from(2);
    };
    let destination = FakeDestination::start_on(SocketAddr::from(([127, 0, 0, 1], port))).await;
    destination.set_reject_publish(mode == "reject-publish");
    println!("ready");
    match tokio::signal::ctrl_c().await {
        Ok(()) => {
            destination.stop().await;
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("fake-destination: {error}");
            ExitCode::FAILURE
        }
    }
}
