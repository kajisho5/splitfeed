//! 配信先につながるかどうかの下見（回線チェックの中身）のテスト。

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::free_port;
use splitfeed_core::probe::probe;
use splitfeed_core::{ReasonCode, Scheme};
use splitfeed_testkit::destination::FakeDestination;
use tokio::net::TcpListener;

fn no_roots() -> Arc<rustls::ClientConfig> {
    splitfeed_core::tls::client_config(rustls::RootCertStore::empty())
}

const LIMIT: Duration = Duration::from_secs(5);

/// つながる配信先には挨拶まで済ませて切る。キーも配信の開始も送らない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reaches_a_destination_without_sending_a_key() {
    let fake = FakeDestination::start().await;
    let result = probe(&no_roots(), Scheme::Rtmp, "127.0.0.1", fake.port(), LIMIT).await;
    assert_eq!(result.failure, None);

    let tls = splitfeed_testkit::tls::generate();
    let secure = FakeDestination::start_tls(tls.acceptor.clone()).await;
    let trusted = splitfeed_core::tls::client_config(tls.roots);
    let result = probe(&trusted, Scheme::Rtmps, "localhost", secure.port(), LIMIT).await;
    assert_eq!(result.failure, None);

    // 偽の配信先の側から見て、つながりはしたが、キーも中身も届いていない。
    for destination in [&fake, &secure] {
        destination
            .wait_for("the probe to connect", LIMIT, |_| true)
            .await;
        assert_eq!(destination.connection_count(), 1);
        for session in destination.sessions() {
            assert_eq!(session.key, "");
            assert_eq!(session.app, "");
            assert!(session.messages.is_empty());
        }
    }
}

/// つながらない理由を見分ける：名前が無い、断られる、返事が無い、証明書が正しくない。
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tells_apart_why_it_cannot_connect() {
    let roots = no_roots();

    let result = probe(&roots, Scheme::Rtmp, "no-such-host.invalid", 1935, LIMIT).await;
    assert_eq!(result.failure, Some(ReasonCode::DnsFailed));

    // だれも待ち受けていないポート。
    let result = probe(&roots, Scheme::Rtmp, "127.0.0.1", free_port(), LIMIT).await;
    assert_eq!(result.failure, Some(ReasonCode::ConnectFailed));

    // つながるが、挨拶に返事をしない相手。持ち時間で打ち切る。
    let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let holding = tokio::spawn(async move {
        let (stream, _) = silent.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(30)).await;
        drop(stream);
    });
    let limit = Duration::from_millis(500);
    let result = probe(&roots, Scheme::Rtmp, "127.0.0.1", port, limit).await;
    assert_eq!(result.failure, Some(ReasonCode::SetupTimeout));
    assert!(result.elapsed_ms >= 500 && result.elapsed_ms < 3000);
    holding.abort();

    // 信頼していない認証局の証明書。検証は必ず行う。
    let tls = splitfeed_testkit::tls::generate();
    let secure = FakeDestination::start_tls(tls.acceptor.clone()).await;
    let result = probe(&roots, Scheme::Rtmps, "localhost", secure.port(), LIMIT).await;
    assert_eq!(result.failure, Some(ReasonCode::TlsCertificateInvalid));
    assert!(secure.sessions().is_empty());
}
