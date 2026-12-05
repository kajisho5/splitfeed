//! 翻訳が詰まっても、映像と音声の送信に影響しないこと。
//!
//! 本物の心臓部で中継しながら、返事をしない翻訳サービスにコメントを流し込み続ける。
//! 配信先には、送ったものがすべて、送ったままの順で届かなければならない。

#[path = "../../core/tests/common/mod.rs"]
mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use common::*;
use splitfeed_core::InputId;
use splitfeed_testkit::destination::FakeDestination;
use splitfeed_testkit::publisher::Publisher;
use splitfeed_translate::stub::{Step, StubTranslator};
use splitfeed_translate::{Job, Limits, Service};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stuck_translator_does_not_disturb_the_relay() {
    let fake = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d0", fake.port(), InputId::Landscape)],
    )
    .await;

    // 返事をしない翻訳サービス。係は4つとも、時間切れまでふさがる。
    let limits = Limits {
        timeout: Duration::from_millis(300),
        ..Limits::default()
    };
    let service = Arc::new(Service::start(
        StubTranslator::always(Step::Hang),
        limits,
        1,
    ));
    let flooding = Arc::new(AtomicBool::new(true));
    let flood = {
        let service = Arc::clone(&service);
        let flooding = Arc::clone(&flooding);
        tokio::spawn(async move {
            let mut sent = 0u64;
            while flooding.load(Ordering::Relaxed) {
                for _ in 0..200 {
                    drop(service.submit(Job {
                        text: format!("comment {sent}"),
                        source_lang: "en".to_owned(),
                        target_lang: "ja".to_owned(),
                    }));
                    sent += 1;
                }
                tokio::task::yield_now().await;
            }
            sent
        })
    };

    let mut source = Publisher::connect(harness.ingest, APP, KEY_LANDSCAPE)
        .await
        .expect("publisher accepted");
    harness.wait_dest("d0", "live").await;
    source.preamble().await.unwrap();
    source.frames(0, 300, 30, 3000, None).await.unwrap();
    let sent = source.unpublish().await.unwrap();
    wait_messages(&fake, 0, sent.len()).await;
    assert_eq!(fake.sessions()[0].messages, sent);
    assert_eq!(harness.dest("d0").overflow_count, 0);

    flooding.store(false, Ordering::Relaxed);
    let comments = flood.await.unwrap();
    let metrics = service.metrics();
    // 流し込んだ分は、上限（100件）を超えて溜まらずに捨てられている。
    assert!(comments > 1000, "only {comments} comments were submitted");
    assert!(metrics.pending <= 100 + 4, "{metrics:?}");
    assert!(metrics.dropped > 0, "{metrics:?}");

    Arc::try_unwrap(service)
        .unwrap_or_else(|_| panic!("the flood task still holds the service"))
        .shutdown()
        .await;
}
