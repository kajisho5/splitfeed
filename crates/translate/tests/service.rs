//! 翻訳の差し込み口のテスト（引き継ぎ書 付録11章の「翻訳分離」）。
//! 時間切れ・回数制限・重複・読めない返事・待ち行列の満杯を、代役で起こす。
//! 時計は止めてあり、待ち時間は自動で進む。コメントは架空のもの。

use std::sync::Arc;
use std::time::Duration;

use splitfeed_translate::stub::{Step, StubTranslator};
use splitfeed_translate::{Fallback, Job, Limits, Outcome, Service, TranslateError};

fn job(text: &str) -> Job {
    Job {
        text: text.to_owned(),
        source_lang: "en".to_owned(),
        target_lang: "ja".to_owned(),
    }
}

fn translated(text: &str) -> Outcome {
    Outcome::Translated(format!("[ja] {text}"))
}

#[tokio::test(start_paused = true)]
async fn translates_and_reuses_the_result_for_five_minutes() {
    let stub = Arc::new(StubTranslator::replying());
    let service = Service::start(Arc::clone(&stub), Limits::default(), 1);

    assert_eq!(
        service.submit(job("hello")).outcome().await,
        translated("hello")
    );
    assert_eq!(
        service.submit(job("hello")).outcome().await,
        translated("hello")
    );
    assert_eq!(stub.calls(), 1, "the second one came from the cache");
    assert_eq!(service.metrics().cache_hits, 1);

    // 言語が違えば、別のものとして訳す。
    let mut other = job("hello");
    other.target_lang = "ko".to_owned();
    assert_eq!(
        service.submit(other).outcome().await,
        Outcome::Translated("[ko] hello".to_owned())
    );
    assert_eq!(stub.calls(), 2);

    // 5分たったら、訳し直す。
    tokio::time::advance(Duration::from_secs(5 * 60)).await;
    assert_eq!(
        service.submit(job("hello")).outcome().await,
        translated("hello")
    );
    assert_eq!(stub.calls(), 3);

    let metrics = service.metrics();
    assert_eq!(metrics.executed, 3);
    assert_eq!(metrics.pending, 0);
    assert_eq!(metrics.failures, 0);
    service.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_new_config_version_does_not_reuse_old_results() {
    let stub = Arc::new(StubTranslator::replying());
    let first = Service::start(Arc::clone(&stub), Limits::default(), 1);
    first.submit(job("hello")).outcome().await;
    first.shutdown().await;
    let second = Service::start(Arc::clone(&stub), Limits::default(), 2);
    second.submit(job("hello")).outcome().await;
    assert_eq!(stub.calls(), 2);
    second.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn the_same_comment_is_translated_once_while_it_waits() {
    let stub = Arc::new(StubTranslator::replying().with_delay(Duration::from_secs(1)));
    let service = Service::start(Arc::clone(&stub), Limits::default(), 1);
    let tickets: Vec<_> = (0..10).map(|_| service.submit(job("gg"))).collect();
    for ticket in tickets {
        assert_eq!(ticket.outcome().await, translated("gg"));
    }
    assert_eq!(stub.calls(), 1);
    service.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_timeout_is_retried_twice_and_then_the_original_is_shown() {
    let stub = Arc::new(StubTranslator::always(Step::Hang));
    let service = Service::start(Arc::clone(&stub), Limits::default(), 1);
    let started = tokio::time::Instant::now();
    assert_eq!(
        service.submit(job("nice")).outcome().await,
        Outcome::Original(Fallback::Failed)
    );
    assert_eq!(stub.calls(), 3, "one try and two retries");
    // 5秒を3回。やり直しの前の間（0.2秒と0.4秒）を足しても16秒はかからない。
    let took = started.elapsed();
    assert!(
        took >= Duration::from_secs(15) && took < Duration::from_secs(16),
        "{took:?}"
    );
    let metrics = service.metrics();
    assert_eq!(metrics.retries, 2);
    assert_eq!(metrics.failures, 1);
    assert_eq!(metrics.responses, 0);
    service.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_temporary_failure_is_retried_and_can_recover() {
    let stub =
        Arc::new(StubTranslator::replying().with_script([Step::Fail(TranslateError::Transient)]));
    let service = Service::start(Arc::clone(&stub), Limits::default(), 1);
    assert_eq!(
        service.submit(job("wow")).outcome().await,
        translated("wow")
    );
    assert_eq!(stub.calls(), 2);
    assert_eq!(service.metrics().retries, 1);
    assert_eq!(service.metrics().failures, 0);
    service.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn an_unreadable_reply_is_not_retried() {
    let stub = Arc::new(StubTranslator::always(Step::Fail(
        TranslateError::InvalidResponse,
    )));
    let service = Service::start(Arc::clone(&stub), Limits::default(), 1);
    assert_eq!(
        service.submit(job("lol")).outcome().await,
        Outcome::Original(Fallback::InvalidResponse)
    );
    assert_eq!(stub.calls(), 1);
    assert_eq!(service.metrics().retries, 0);
    service.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn retry_after_is_obeyed() {
    let stub = Arc::new(StubTranslator::replying().with_script([Step::Fail(
        TranslateError::RateLimited {
            retry_after: Some(Duration::from_secs(20)),
        },
    )]));
    let service = Service::start(Arc::clone(&stub), Limits::default(), 1);
    assert_eq!(
        service.submit(job("first")).outcome().await,
        Outcome::Original(Fallback::RateLimited)
    );
    // 知らされた20秒のあいだは、サービスを呼ばずに原文のまま出す。
    tokio::time::advance(Duration::from_secs(19)).await;
    assert_eq!(
        service.submit(job("second")).outcome().await,
        Outcome::Original(Fallback::RateLimited)
    );
    assert_eq!(stub.calls(), 1);
    tokio::time::advance(Duration::from_secs(1)).await;
    assert_eq!(
        service.submit(job("third")).outcome().await,
        translated("third")
    );
    assert_eq!(stub.calls(), 2);
    assert_eq!(service.metrics().rate_limited, 1);
    service.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn a_full_queue_drops_the_oldest_waiting_comment() {
    let limits = Limits {
        queue: 3,
        workers: 1,
        ..Limits::default()
    };
    let stub = Arc::new(StubTranslator::replying().with_delay(Duration::from_secs(1)));
    let service = Service::start(Arc::clone(&stub), limits, 1);
    // 1つ目を係に渡してから、残りを積む。
    let running = service.submit(job("c0"));
    tokio::task::yield_now().await;
    let waiting: Vec<_> = (1..=5)
        .map(|n| service.submit(job(&format!("c{n}"))))
        .collect();
    assert_eq!(service.metrics().dropped, 2);
    assert_eq!(
        service.metrics().pending,
        4,
        "one running and three waiting"
    );

    assert_eq!(running.outcome().await, translated("c0"));
    let mut outcomes = Vec::new();
    for ticket in waiting {
        outcomes.push(ticket.outcome().await);
    }
    assert_eq!(
        outcomes,
        vec![
            Outcome::Original(Fallback::QueueFull),
            Outcome::Original(Fallback::QueueFull),
            translated("c3"),
            translated("c4"),
            translated("c5"),
        ]
    );
    assert_eq!(service.metrics().pending, 0);
    service.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn repeated_failures_stop_translation_for_a_while() {
    let limits = Limits {
        retries: 0,
        ..Limits::default()
    };
    let script = std::iter::repeat_n(Step::Fail(TranslateError::Transient), 6);
    let stub = Arc::new(StubTranslator::replying().with_script(script));
    let service = Service::start(Arc::clone(&stub), limits, 1);
    for n in 0..5 {
        assert_eq!(
            service.submit(job(&format!("f{n}"))).outcome().await,
            Outcome::Original(Fallback::Failed)
        );
    }
    assert!(service.metrics().breaker_open);
    // 止めているあいだは、サービスを呼ばない。
    assert_eq!(
        service.submit(job("blocked")).outcome().await,
        Outcome::Original(Fallback::BreakerOpen)
    );
    assert_eq!(stub.calls(), 5);

    // 30秒たったら1件だけ試す。失敗したら、すぐにまた止まる。
    tokio::time::advance(Duration::from_secs(30)).await;
    assert_eq!(
        service.submit(job("probe")).outcome().await,
        Outcome::Original(Fallback::Failed)
    );
    assert_eq!(
        service.submit(job("blocked again")).outcome().await,
        Outcome::Original(Fallback::BreakerOpen)
    );
    assert_eq!(stub.calls(), 6);

    // 次に試した1件が通れば、元に戻る。
    tokio::time::advance(Duration::from_secs(30)).await;
    assert_eq!(
        service.submit(job("back")).outcome().await,
        translated("back")
    );
    assert!(!service.metrics().breaker_open);
    service.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn the_cache_keeps_at_most_its_limit() {
    let limits = Limits {
        cache_max: 2,
        ..Limits::default()
    };
    let stub = Arc::new(StubTranslator::replying());
    let service = Service::start(Arc::clone(&stub), limits, 1);
    for text in ["a", "b", "c"] {
        service.submit(job(text)).outcome().await;
    }
    // いちばん古い "a" は押し出されている。
    service.submit(job("a")).outcome().await;
    assert_eq!(stub.calls(), 4);
    service.submit(job("c")).outcome().await;
    assert_eq!(stub.calls(), 4);
    service.shutdown().await;
}

#[tokio::test(start_paused = true)]
async fn shutdown_answers_everything_that_was_waiting() {
    let stub = Arc::new(StubTranslator::always(Step::Hang));
    let service = Service::start(Arc::clone(&stub), Limits::default(), 1);
    let tickets: Vec<_> = (0..20)
        .map(|n| service.submit(job(&format!("w{n}"))))
        .collect();
    tokio::task::yield_now().await;
    service.shutdown().await;
    for ticket in tickets {
        assert_eq!(ticket.outcome().await, Outcome::Original(Fallback::Stopped));
    }
}

#[test]
fn metrics_never_carry_the_comment_text() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap();
    runtime.block_on(async {
        let service = Service::start(StubTranslator::replying(), Limits::default(), 1);
        service.submit(job("secret comment text")).outcome().await;
        let printed = format!("{:?}", service.metrics());
        assert!(!printed.contains("secret comment text"));
        service.shutdown().await;
    });
}
