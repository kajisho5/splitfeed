//! 中継の心臓部の結合テスト。
//!
//! 送り手は testkit の作り物の送り手、受け手は testkit の偽の配信先。
//! どれも同じPCの中（ループバック）の本物の TCP 接続でつなぐ。

mod common;

use std::time::{Duration, Instant};

use common::*;
use splitfeed_core::{
    Command, DestinationStart, InputId, Limits, ReasonCode, Scheme, Secret, StartPolicy,
};
use splitfeed_testkit::destination::FakeDestination;
use splitfeed_testkit::publisher::{PublishError, Publisher};

async fn publisher(harness: &Harness, key: &str) -> Publisher {
    Publisher::connect(harness.ingest, APP, key)
        .await
        .expect("publisher accepted")
}

/// 配信先が 1・2・4・8 件のどれでも、種別・時刻・中身が送ったままの順で届く。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn relays_everything_unchanged_to_1_2_4_8_destinations() {
    for count in [1usize, 2, 4, 8] {
        let mut fakes = Vec::new();
        let mut configs = Vec::new();
        for index in 0..count {
            let fake = FakeDestination::start().await;
            configs.push(destination(
                &format!("d{index}"),
                fake.port(),
                InputId::Landscape,
            ));
            fakes.push(fake);
        }
        let harness = Harness::start(fast_limits(), configs).await;
        let mut source = publisher(&harness, KEY_LANDSCAPE).await;
        for index in 0..count {
            harness.wait_dest(&format!("d{index}"), "live").await;
        }
        source.preamble().await.unwrap();
        source.frames(0, 90, 30, 3000, None).await.unwrap();
        // 時刻が 0xFFFFFF を超える（拡張時刻になる）メッセージも通す。
        source.video(0x0100_0000, true, 500).await.unwrap();
        source.audio(0x0100_0005, 100).await.unwrap();
        let sent = source.unpublish().await.unwrap();

        for (index, fake) in fakes.iter().enumerate() {
            wait_messages(fake, 0, sent.len()).await;
            let sessions = fake.sessions();
            assert_eq!(sessions.len(), 1, "{count} destinations, d{index}");
            assert_eq!(sessions[0].messages, sent, "{count} destinations, d{index}");
            assert_eq!(sessions[0].app, "app");
            assert_eq!(sessions[0].key, format!("destination-key-d{index}"));
            assert!(harness.dest(&format!("d{index}")).sent_bytes > 0);
        }
        assert_eq!(
            harness.input(InputId::Landscape).video_codec.as_deref(),
            Some("H.264")
        );
        assert_eq!(
            harness.input(InputId::Landscape).video_codec_verified,
            Some(true)
        );
        assert_eq!(
            harness.input(InputId::Landscape).audio_codec.as_deref(),
            Some("AAC")
        );

        harness.relay.send(Command::StopRelay).unwrap();
        for fake in &fakes {
            fake.wait_for("a clean end", PATIENCE, |s| {
                s[0].ended_cleanly && s[0].closed
            })
            .await;
        }
        harness
            .eventually("all payload memory to be released", || {
                harness.relay.snapshot_now().memory.payload_bytes == 0
            })
            .await;
        harness.relay.shutdown().await;
        for fake in fakes {
            fake.stop().await;
        }
    }
}

/// 入力の途中で足した配信先は、説明と設定を先に受け取り、次のキーフレームから始まる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn destination_added_midway_starts_with_setup_then_keyframe() {
    let early = FakeDestination::start().await;
    let late = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("early", early.port(), InputId::Landscape)],
    )
    .await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("early", "live").await;
    source.preamble().await.unwrap();
    source
        .frames(0, 25, 10, 1000, Some(Duration::from_millis(2)))
        .await
        .unwrap();

    harness
        .relay
        .send(Command::UpsertDestination(destination(
            "late",
            late.port(),
            InputId::Landscape,
        )))
        .unwrap();
    harness.wait_dest("late", "live").await;
    source
        .frames(25, 40, 10, 1000, Some(Duration::from_millis(2)))
        .await
        .unwrap();
    let sent = source.unpublish().await.unwrap();

    wait_messages(&early, 0, sent.len()).await;
    assert_eq!(early.sessions()[0].messages, sent);

    late.wait_for("the late session to end", PATIENCE, |s| {
        !s.is_empty() && s[0].closed
    })
    .await;
    let received = late.sessions()[0].messages.clone();
    let start = assert_resumed(&received, &sent);
    assert!(start > 3, "the late destination must not receive the past");
    assert_eq!(received.len() - 3, sent.len() - start, "runs to the end");

    harness.relay.shutdown().await;
}

/// 1件が読むのを止めても、ほかの配信先は遅れずに全部受け取る。
/// 止まった配信先だけが「滞留時間の上限」で切られ、読み始めたら入り直す。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stalled_destination_is_cut_alone_and_recovers() {
    let healthy_a = FakeDestination::start().await;
    let healthy_b = FakeDestination::start().await;
    let stalled = FakeDestination::start().await;
    let limits = Limits {
        queue_max_age: Duration::from_millis(400),
        // 書き込みの待ち時間は長いまま。もし配信先どうしが待ち合っていたら、秒単位の遅れになる。
        write_timeout: Duration::from_secs(5),
        ..fast_limits()
    };
    let harness = Harness::start(
        limits,
        vec![
            destination("a", healthy_a.port(), InputId::Landscape),
            destination("b", healthy_b.port(), InputId::Landscape),
            destination("slow", stalled.port(), InputId::Landscape),
        ],
    )
    .await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    for id in ["a", "b", "slow"] {
        harness.wait_dest(id, "live").await;
    }
    source.preamble().await.unwrap();
    stalled.set_stall(true);

    // 毎秒およそ 10 MB を流し続ける。止まった配信先の通信バッファが埋まり、待ち行列が滞る。
    let mut frame = 0;
    let begun = Instant::now();
    while harness.dest("slow").overflow_count == 0 {
        assert!(
            begun.elapsed() < PATIENCE,
            "the stalled destination was never cut"
        );
        source
            .frames(frame, 10, 30, 50_000, Some(Duration::from_millis(5)))
            .await
            .unwrap();
        frame += 10;
    }
    source
        .frames(frame, 30, 30, 50_000, Some(Duration::from_millis(5)))
        .await
        .unwrap();
    frame += 30;

    // 元気な配信先は全部受け取っている。遅れも小さい。
    for fake in [&healthy_a, &healthy_b] {
        wait_messages(fake, 0, source.sent.len()).await;
        let session = &fake.sessions()[0];
        assert_eq!(session.messages, source.sent);
        let worst = session
            .arrived
            .iter()
            .zip(&source.sent_at)
            .map(|(arrived, sent)| arrived.saturating_duration_since(*sent))
            .max()
            .unwrap();
        assert!(
            worst < Duration::from_secs(1),
            "a healthy destination lagged {worst:?}"
        );
    }
    for id in ["a", "b"] {
        let view = harness.dest(id);
        assert_eq!(view.state, "live");
        assert_eq!((view.reconnects, view.overflow_count), (0, 0));
    }

    // 止まった配信先は、過負荷として記録されている（通信障害や認証エラーとは別の理由）。
    let overloaded = harness.wait_event("destination_overloaded").await;
    assert_eq!(overloaded.destination.as_deref(), Some("slow"));
    assert!(
        overloaded.detail.starts_with("queue_age_exceeded"),
        "{}",
        overloaded.detail
    );
    assert_eq!(
        harness.dest("slow").queue_bytes,
        0,
        "its queue was released"
    );

    // 読み始めたら、入り直して、設定のあとキーフレームから続きを受け取る。
    stalled.set_stall(false);
    let sessions_before = stalled.sessions().len();
    harness
        .eventually("the stalled destination to come back", || {
            harness.dest("slow").state == "live" && stalled.sessions().len() > sessions_before
        })
        .await;
    source
        .frames(frame, 60, 30, 2000, Some(Duration::from_millis(2)))
        .await
        .unwrap();
    let sent = source.unpublish().await.unwrap();
    stalled
        .wait_for("the resumed session to end", PATIENCE, |s| {
            s.last().is_some_and(|s| s.closed)
        })
        .await;
    let resumed = stalled.sessions().last().unwrap().messages.clone();
    assert_resumed(&resumed, &sent);
    assert!(harness.dest("slow").reconnects >= 1);

    harness.relay.shutdown().await;
}

/// 待ち行列の「バイト数の上限」でも、その配信先だけが切られる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn byte_limit_cuts_only_the_slow_destination() {
    let healthy = FakeDestination::start().await;
    let stalled = FakeDestination::start().await;
    let limits = Limits {
        queue_max_bytes: 1024 * 1024,
        max_message_size: 512 * 1024,
        queue_max_age: Duration::from_secs(120),
        write_timeout: Duration::from_secs(5),
        ..fast_limits()
    };
    let harness = Harness::start(
        limits,
        vec![
            destination("ok", healthy.port(), InputId::Landscape),
            destination("slow", stalled.port(), InputId::Landscape),
        ],
    )
    .await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("ok", "live").await;
    harness.wait_dest("slow", "live").await;
    source.preamble().await.unwrap();
    stalled.set_stall(true);

    let mut frame = 0;
    let begun = Instant::now();
    while harness.dest("slow").overflow_count == 0 {
        assert!(
            begun.elapsed() < PATIENCE,
            "the stalled destination was never cut"
        );
        source
            .frames(frame, 10, 30, 100_000, Some(Duration::from_millis(2)))
            .await
            .unwrap();
        frame += 10;
    }
    let overloaded = harness.wait_event("destination_overloaded").await;
    assert!(
        overloaded.detail.starts_with("queue_bytes_exceeded"),
        "{}",
        overloaded.detail
    );
    assert!(harness.relay.snapshot_now().memory.payload_bytes <= 1024 * 1024 + 512 * 1024);

    wait_messages(&healthy, 0, source.sent.len()).await;
    assert_eq!(healthy.sessions()[0].messages, source.sent);
    assert_eq!(harness.dest("ok").overflow_count, 0);
    harness.relay.shutdown().await;
}

/// キーを拒否された配信先は「要確認」になり、自動では入り直さない。手動の再試行でつながる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rejected_key_needs_attention_and_is_not_retried() {
    let fake = FakeDestination::start().await;
    fake.set_reject_publish(true);
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d", fake.port(), InputId::Landscape)],
    )
    .await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("d", "needs_attention").await;
    let view = harness.dest("d");
    assert_eq!(view.reason, Some(ReasonCode::AuthRejected));
    let error = view.last_error.expect("last error");
    assert_eq!(error.code, ReasonCode::AuthRejected);
    assert_eq!(error.detail, "NetStream.Publish.BadName");

    // 待ち時間の最初の値（0.1秒）の何倍も待っても、つなぎ直しに来ない。
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(fake.connection_count(), 1);
    assert_eq!(harness.dest("d").state, "needs_attention");
    assert_eq!(harness.dest("d").reconnects, 0);

    // 配信先のキーは、状態の写しにも出来事にも出ない（配信先が説明文に書いて返してきても）。
    let snapshot = format!("{:?}", harness.relay.snapshot_now());
    let events = format!("{:?}", harness.relay.events());
    assert!(!snapshot.contains("destination-key-d") && !events.contains("destination-key-d"));
    assert!(!snapshot.contains(KEY_LANDSCAPE) && !events.contains(KEY_LANDSCAPE));

    fake.set_reject_publish(false);
    harness
        .relay
        .send(Command::RetryDestination("d".into()))
        .unwrap();
    harness.wait_dest("d", "live").await;
    assert_eq!(fake.connection_count(), 2);
    source.preamble().await.unwrap();
    wait_messages(&fake, 0, 3).await;
    harness.relay.shutdown().await;
}

/// アプリ名を断られた配信先も「要確認」になる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rejected_connect_needs_attention() {
    let fake = FakeDestination::start().await;
    fake.set_reject_connect(true);
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d", fake.port(), InputId::Landscape)],
    )
    .await;
    let _source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("d", "needs_attention").await;
    assert_eq!(harness.dest("d").reason, Some(ReasonCode::ConnectRejected));
    harness.relay.shutdown().await;
}

/// つながらない配信先は、待ち時間を延ばしながら入り直しを続け、相手が現れたらつながる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refused_connection_backs_off_and_recovers() {
    let port = free_port();
    // Windows は、誰も待っていないポートへの接続を断られるまでに約2秒かかる。
    // 「時間切れ」ではなく「断られた」と記録されることを見るので、接続の待ち時間は長めにする。
    let limits = Limits {
        connect_timeout: Duration::from_secs(8),
        ..fast_limits()
    };
    let harness = Harness::start(limits, vec![destination("d", port, InputId::Landscape)]).await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness
        .eventually("three failed attempts", || {
            harness.dest("d").reconnects >= 3
        })
        .await;
    let view = harness.dest("d");
    assert_eq!(
        view.last_error.as_ref().map(|e| e.code),
        Some(ReasonCode::ConnectFailed)
    );
    assert!(matches!(view.state, "backoff" | "connecting"));
    if view.state == "backoff" {
        assert!(view.attempt.unwrap() >= 3);
        // 上限 1 秒に揺らぎ 20% を足した値を超えない。
        assert!(view.retry_in_ms.unwrap() <= 1200);
    }

    let fake = FakeDestination::start_on(format!("127.0.0.1:{port}").parse().unwrap()).await;
    harness.wait_dest("d", "live").await;
    source.preamble().await.unwrap();
    wait_messages(&fake, 0, 3).await;
    harness.relay.shutdown().await;
}

/// 名前を引けない配信先は、通信障害として入り直しを続ける（要確認にはしない）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unresolvable_host_is_retried() {
    let mut config = destination("d", 1935, InputId::Landscape);
    config.host = "splitfeed-test.invalid".to_owned();
    let harness = Harness::start(fast_limits(), vec![config]).await;
    let _source = publisher(&harness, KEY_LANDSCAPE).await;
    harness
        .eventually("a failed lookup", || harness.dest("d").reconnects >= 1)
        .await;
    let view = harness.dest("d");
    assert_eq!(view.last_error.map(|e| e.code), Some(ReasonCode::DnsFailed));
    assert_ne!(view.state, "needs_attention");
    harness.relay.shutdown().await;
}

/// 配信先に切られたら、その配信先だけ入り直し、設定のあとキーフレームから続ける。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dropped_destination_reconnects_and_resumes_at_keyframe() {
    let steady = FakeDestination::start().await;
    let flaky = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![
            destination("steady", steady.port(), InputId::Landscape),
            destination("flaky", flaky.port(), InputId::Landscape),
        ],
    )
    .await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("steady", "live").await;
    harness.wait_dest("flaky", "live").await;
    source.preamble().await.unwrap();
    source
        .frames(0, 30, 10, 1000, Some(Duration::from_millis(2)))
        .await
        .unwrap();
    wait_messages(&flaky, 0, 10).await;

    flaky.disconnect_all();
    let mut frame = 30;
    let begun = Instant::now();
    while flaky.sessions().len() < 2 || harness.dest("flaky").state != "live" {
        assert!(
            begun.elapsed() < PATIENCE,
            "the dropped destination never came back"
        );
        source
            .frames(frame, 5, 10, 1000, Some(Duration::from_millis(2)))
            .await
            .unwrap();
        frame += 5;
    }
    source
        .frames(frame, 40, 10, 1000, Some(Duration::from_millis(2)))
        .await
        .unwrap();
    let sent = source.unpublish().await.unwrap();

    wait_messages(&steady, 0, sent.len()).await;
    assert_eq!(
        steady.sessions()[0].messages,
        sent,
        "the other destination saw no gap"
    );
    assert_eq!(harness.dest("steady").reconnects, 0);

    flaky
        .wait_for("the second session to end", PATIENCE, |s| {
            s.len() == 2 && s[1].closed
        })
        .await;
    let sessions = flaky.sessions();
    let first = &sessions[0].messages;
    assert_eq!(
        first[..],
        sent[..first.len()],
        "before the drop: a prefix of what was sent"
    );
    let start = assert_resumed(&sessions[1].messages, &sent);
    assert!(start >= first.len(), "nothing is delivered twice");
    assert_eq!(harness.dest("flaky").reconnects, 1);
    assert_eq!(
        harness.dest("flaky").last_error.map(|e| e.code),
        Some(ReasonCode::RemoteClosed)
    );
    harness.relay.shutdown().await;
}

/// 入力が切れても、待ち時間のあいだは配信先との接続を保つ。
/// 入力が戻れば同じ接続で続け、戻らなければ配信先を閉じる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn input_loss_keeps_destinations_during_grace_then_closes_them() {
    let fake = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d", fake.port(), InputId::Landscape)],
    )
    .await;

    let mut first = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("d", "live").await;
    first.preamble().await.unwrap();
    first.frames(0, 20, 10, 800, None).await.unwrap();
    let mut expected = first.sent.clone();
    wait_messages(&fake, 0, expected.len()).await;
    drop(first);

    harness
        .wait_input(InputId::Landscape, "waiting_reconnect")
        .await;
    assert_eq!(harness.dest("d").state, "live");
    assert_eq!(
        harness.input(InputId::Landscape).last_end_reason,
        Some("publisher_closed")
    );

    let mut second = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_input(InputId::Landscape, "publishing").await;
    second.preamble().await.unwrap();
    second.frames(0, 20, 10, 800, None).await.unwrap();
    expected.extend(second.sent.iter().cloned());
    wait_messages(&fake, 0, expected.len()).await;
    assert_eq!(
        fake.connection_count(),
        1,
        "the destination connection was kept"
    );
    assert_eq!(fake.sessions()[0].messages, expected);
    assert_eq!(harness.dest("d").reconnects, 0);

    // 今度は戻らない。待ち時間（1.5秒）が過ぎたら、配信先を確実に閉じる。
    second.unpublish().await.unwrap();
    harness
        .wait_input(InputId::Landscape, "waiting_reconnect")
        .await;
    let lost_at = Instant::now();
    harness.wait_input(InputId::Landscape, "idle").await;
    assert!(lost_at.elapsed() >= Duration::from_millis(1200));
    fake.wait_for("the destination to be closed", PATIENCE, |s| {
        s[0].ended_cleanly && s[0].closed
    })
    .await;
    harness.wait_dest("d", "idle").await;
    assert!(harness.has_event("input_ended"));
    assert_eq!(harness.relay.snapshot_now().memory.payload_bytes, 0);
    harness.relay.shutdown().await;
}

/// キーが違う・アプリ名が違う・同じ入力への2本目は、その接続だけ断る。先にいた入力は続く。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refuses_wrong_key_wrong_app_and_a_second_publisher() {
    let fake = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d", fake.port(), InputId::Landscape)],
    )
    .await;

    match Publisher::connect(harness.ingest, APP, "not-the-key").await {
        Err(PublishError::Refused(code)) => assert_eq!(code, "NetStream.Publish.BadName"),
        other => panic!("wrong key was not refused: {:?}", other.err()),
    }
    match Publisher::connect(harness.ingest, "other", KEY_LANDSCAPE).await {
        Err(PublishError::Refused(code)) => assert_eq!(code, "NetConnection.Connect.Rejected"),
        other => panic!("wrong app was not refused: {:?}", other.err()),
    }
    assert_eq!(harness.input(InputId::Landscape).state, "idle");

    let mut first = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("d", "live").await;
    first.preamble().await.unwrap();
    match Publisher::connect(harness.ingest, APP, KEY_LANDSCAPE).await {
        Err(PublishError::Refused(code)) => assert_eq!(code, "NetStream.Publish.BadName"),
        other => panic!("second publisher was not refused: {:?}", other.err()),
    }
    first.frames(0, 10, 5, 500, None).await.unwrap();
    wait_messages(&fake, 0, first.sent.len()).await;
    assert_eq!(fake.sessions()[0].messages, first.sent);

    let refusals: Vec<String> = harness
        .relay
        .events()
        .into_iter()
        .filter(|e| e.code == "input_refused")
        .map(|e| e.detail)
        .collect();
    assert_eq!(
        refusals,
        [
            "the key does not match any input",
            "the app name does not match",
            "this input is already publishing",
        ]
    );
    harness.relay.shutdown().await;
}

/// 入力2本（横型・縦型）を同時に受け、配信先ごとに選んだほうだけを送る。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_inputs_go_to_the_destinations_that_chose_them() {
    let wide = FakeDestination::start().await;
    let tall = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![
            destination("wide", wide.port(), InputId::Landscape),
            destination("tall", tall.port(), InputId::Portrait),
        ],
    )
    .await;
    let mut landscape = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("wide", "live").await;
    assert_eq!(
        harness.dest("tall").state,
        "idle",
        "its input has not started"
    );
    let mut portrait = publisher(&harness, KEY_PORTRAIT).await;
    harness.wait_dest("tall", "live").await;

    landscape.preamble().await.unwrap();
    portrait.preamble().await.unwrap();
    for round in 0..5 {
        landscape
            .frames(round * 10, 10, 10, 1500, None)
            .await
            .unwrap();
        portrait
            .frames(round * 10, 10, 10, 700, None)
            .await
            .unwrap();
    }
    wait_messages(&wide, 0, landscape.sent.len()).await;
    wait_messages(&tall, 0, portrait.sent.len()).await;
    assert_eq!(wide.sessions()[0].messages, landscape.sent);
    assert_eq!(tall.sessions()[0].messages, portrait.sent);
    assert_ne!(landscape.sent, portrait.sent);

    // 横型だけ終わっても、縦型は続く。
    landscape.unpublish().await.unwrap();
    harness.wait_input(InputId::Landscape, "idle").await;
    harness.wait_dest("wide", "idle").await;
    portrait.frames(50, 10, 10, 700, None).await.unwrap();
    wait_messages(&tall, 0, portrait.sent.len()).await;
    assert_eq!(harness.dest("tall").state, "live");
    harness.relay.shutdown().await;
}

/// 全体のメモリ予算に達したら、滞留がいちばん長い配信先を切って空ける。上限は超えない。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn global_budget_sheds_the_longest_waiting_destination() {
    const BUDGET: u64 = 6 * 1024 * 1024;
    let first = FakeDestination::start().await;
    let second = FakeDestination::start().await;
    let limits = Limits {
        global_budget_bytes: BUDGET,
        queue_max_bytes: BUDGET,
        max_message_size: 1024 * 1024,
        queue_max_age: Duration::from_secs(120),
        write_timeout: Duration::from_secs(5),
        ..fast_limits()
    };
    let harness = Harness::start(
        limits,
        vec![
            destination("first", first.port(), InputId::Landscape),
            destination("second", second.port(), InputId::Portrait),
        ],
    )
    .await;
    let mut landscape = publisher(&harness, KEY_LANDSCAPE).await;
    let mut portrait = publisher(&harness, KEY_PORTRAIT).await;
    harness.wait_dest("first", "live").await;
    harness.wait_dest("second", "live").await;
    landscape.preamble().await.unwrap();
    portrait.preamble().await.unwrap();
    first.set_stall(true);
    second.set_stall(true);

    // 先に横型だけ流して「first」の待ち行列を先に滞らせ、そのあと両方を流す。
    let mut frame = 0;
    let begun = Instant::now();
    let mut peak = 0;
    while !harness.has_event("destination_shed_for_budget") {
        assert!(begun.elapsed() < PATIENCE, "nothing was shed");
        landscape.frames(frame, 5, 30, 100_000, None).await.unwrap();
        if frame >= 200 {
            portrait.frames(frame, 5, 30, 100_000, None).await.unwrap();
        }
        frame += 5;
        peak = peak.max(harness.relay.snapshot_now().memory.payload_bytes);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert!(peak <= BUDGET, "payload memory reached {peak}");
    assert!(
        peak > BUDGET / 2,
        "the budget was actually under pressure ({peak})"
    );

    let shed = harness
        .relay
        .events()
        .into_iter()
        .find(|e| e.code == "destination_shed_for_budget")
        .unwrap();
    assert_eq!(
        shed.destination.as_deref(),
        Some("first"),
        "the longest wait goes first"
    );
    harness
        .eventually("the shed destination to report the reason", || {
            harness.dest("first").last_error.map(|e| e.code) == Some(ReasonCode::GlobalMemoryBudget)
        })
        .await;
    // 入力は終わらせていない。
    assert_eq!(harness.input(InputId::Landscape).state, "publishing");
    assert_eq!(harness.input(InputId::Portrait).state, "publishing");
    assert!(!harness.has_event("global_memory_budget_exhausted"));
    harness.relay.shutdown().await;
}

/// 受付を止めると、配信先へ終了を知らせて閉じ、メモリを全部手放す。もう一度始められる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stop_closes_everything_and_start_works_again() {
    let fake = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d", fake.port(), InputId::Landscape)],
    )
    .await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("d", "live").await;
    source.preamble().await.unwrap();
    source.frames(0, 60, 30, 5000, None).await.unwrap();
    wait_messages(&fake, 0, 20).await;

    harness.relay.send(Command::StopRelay).unwrap();
    harness
        .eventually("the relay to stop accepting", || {
            !harness.relay.snapshot_now().relay.accepting
        })
        .await;
    fake.wait_for("a clean end", PATIENCE, |s| {
        s[0].ended_cleanly && s[0].closed
    })
    .await;
    harness.wait_dest("d", "idle").await;
    let received = fake.sessions()[0].messages.clone();
    assert_eq!(
        received[..],
        source.sent[..received.len()],
        "an unbroken prefix"
    );
    assert_eq!(harness.input(InputId::Landscape).state, "idle");
    assert_eq!(harness.relay.snapshot_now().memory.payload_bytes, 0);
    // 受付を止めているあいだは、つなげない。
    assert!(
        Publisher::connect(harness.ingest, APP, KEY_LANDSCAPE)
            .await
            .is_err()
    );

    harness.relay.send(Command::StartRelay).unwrap();
    harness
        .eventually("the relay to accept again", || {
            harness.relay.snapshot_now().relay.accepting
        })
        .await;
    let mut again = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("d", "live").await;
    again.preamble().await.unwrap();
    wait_messages(&fake, 1, 3).await;
    assert_eq!(fake.sessions()[1].messages, again.sent);
    harness.relay.shutdown().await;
    fake.wait_for("the connection to close", PATIENCE, |s| s[1].closed)
        .await;
    fake.stop().await;
}

/// 読まない配信先があっても、止める処理は決められた時間で終わる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_is_bounded_even_with_a_stalled_destination() {
    let stalled = FakeDestination::start().await;
    let limits = Limits {
        drain_timeout: Duration::from_secs(1),
        queue_max_age: Duration::from_secs(120),
        ..fast_limits()
    };
    let harness = Harness::start(
        limits,
        vec![destination("slow", stalled.port(), InputId::Landscape)],
    )
    .await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("slow", "live").await;
    source.preamble().await.unwrap();
    stalled.set_stall(true);
    // 通信バッファを埋めて、待ち行列に残りがある状態にする。
    let mut frame = 0;
    while harness.dest("slow").queue_bytes < 2 * 1024 * 1024 {
        source.frames(frame, 10, 30, 100_000, None).await.unwrap();
        frame += 10;
        assert!(frame < 5000, "the queue never filled");
    }

    let begun = Instant::now();
    let Harness { relay, .. } = harness;
    let events = {
        relay.send(Command::StopRelay).unwrap();
        relay.shutdown()
    };
    events.await;
    let took = begun.elapsed();
    // 送り切りの待ち時間 1 秒 ＋ 終了の知らせ 1 秒 ＋ 余裕。
    assert!(took < Duration::from_secs(5), "shutdown took {took:?}");
    stalled.set_stall(false);
    stalled
        .wait_for("the connection to close", PATIENCE, |s| s[0].closed)
        .await;
}

/// RTMPS：信頼できる証明書ならつながり、信頼できない証明書なら「要確認」になる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rtmps_always_verifies_the_certificate() {
    let tls = splitfeed_testkit::tls::generate();
    let fake = FakeDestination::start_tls(tls.acceptor.clone()).await;
    let mut config = destination("secure", fake.port(), InputId::Landscape);
    config.scheme = Scheme::Rtmps;
    config.host = "localhost".to_owned();

    // 認証局を信頼している場合
    let harness = Harness::start_with_roots(fast_limits(), vec![config.clone()], tls.roots).await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("secure", "live").await;
    source.preamble().await.unwrap();
    source.frames(0, 30, 10, 4000, None).await.unwrap();
    let sent = source.unpublish().await.unwrap();
    wait_messages(&fake, 0, sent.len()).await;
    assert_eq!(fake.sessions()[0].messages, sent);
    harness.relay.shutdown().await;

    // 認証局を信頼していない場合
    let sessions_before = fake.sessions().len();
    let harness = Harness::start_with_roots(
        fast_limits(),
        vec![config.clone()],
        rustls::RootCertStore::empty(),
    )
    .await;
    let _source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("secure", "needs_attention").await;
    assert_eq!(
        harness.dest("secure").reason,
        Some(ReasonCode::TlsCertificateInvalid)
    );
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        harness.dest("secure").reconnects,
        0,
        "not retried automatically"
    );
    assert_eq!(fake.sessions().len(), sessions_before, "nothing was sent");
    harness.relay.shutdown().await;

    // 証明書の名前と接続先の名前が合わない場合（127.0.0.1 でつなぐ）
    config.host = "127.0.0.1".to_owned();
    let other = splitfeed_testkit::tls::generate();
    let harness = Harness::start_with_roots(fast_limits(), vec![config], other.roots).await;
    let _source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("secure", "needs_attention").await;
    assert_eq!(
        harness.dest("secure").reason,
        Some(ReasonCode::TlsCertificateInvalid)
    );
    harness.relay.shutdown().await;
}

/// キーフレームの見分けを確認できていない方式（ここでは HEVC）は、
/// 入力の先頭からいる配信先には全部届くが、途中からは入れない（要再同期）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unverified_codec_cannot_join_midway() {
    let early = FakeDestination::start().await;
    let late = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("early", early.port(), InputId::Landscape)],
    )
    .await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("early", "live").await;
    source.metadata().await.unwrap();
    for frame in 0..20u32 {
        source
            .hevc_video(frame * 33, frame % 10 == 0, 900)
            .await
            .unwrap();
        source.audio(frame * 33, 100).await.unwrap();
    }
    wait_messages(&early, 0, source.sent.len()).await;
    assert_eq!(early.sessions()[0].messages, source.sent);
    let input = harness.input(InputId::Landscape);
    assert_eq!(input.video_codec.as_deref(), Some("hvc1"));
    assert_eq!(input.video_codec_verified, Some(false));

    harness
        .relay
        .send(Command::UpsertDestination(destination(
            "late",
            late.port(),
            InputId::Landscape,
        )))
        .unwrap();
    harness.wait_dest("late", "needs_resync").await;
    assert_eq!(
        harness.dest("late").reason,
        Some(ReasonCode::CodecUnverified)
    );
    for frame in 20..40u32 {
        source
            .hevc_video(frame * 33, frame % 10 == 0, 900)
            .await
            .unwrap();
    }
    wait_messages(&early, 0, source.sent.len()).await;
    assert!(late.sessions().iter().all(|s| s.messages.is_empty()));
    assert_eq!(harness.dest("late").state, "needs_resync");
    harness.relay.shutdown().await;
}

/// 壊れた入力や大きすぎるメッセージは、その入力だけを終わらせる。中継は動き続ける。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bad_input_ends_only_that_input() {
    use tokio::io::AsyncWriteExt;

    let fake = FakeDestination::start().await;
    let limits = Limits {
        max_message_size: 64 * 1024,
        ..fast_limits()
    };
    let harness = Harness::start(
        limits,
        vec![destination("d", fake.port(), InputId::Landscape)],
    )
    .await;

    // RTMP ではないバイト列
    let mut garbage = tokio::net::TcpStream::connect(harness.ingest)
        .await
        .unwrap();
    garbage.write_all(&[0x47; 4000]).await.unwrap();
    harness
        .eventually("the garbage connection to be dropped", || {
            harness.has_event("input_setup_failed")
        })
        .await;

    // 上限（64 KiB）を超えるメッセージ
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("d", "live").await;
    source.preamble().await.unwrap();
    source.frames(0, 5, 5, 1000, None).await.unwrap();
    let good = source.sent.len();
    source.video(200, false, 100_000).await.unwrap();
    harness
        .wait_input(InputId::Landscape, "waiting_reconnect")
        .await;
    assert_eq!(
        harness.input(InputId::Landscape).last_end_reason,
        Some("message_too_large")
    );
    let event = harness
        .relay
        .events()
        .into_iter()
        .find(|e| e.code == "input_message_too_large")
        .expect("the reason is recorded");
    assert!(
        event.detail.contains("exceeds the limit of 65536 bytes"),
        "{}",
        event.detail
    );
    wait_messages(&fake, 0, good).await;
    assert_eq!(fake.sessions()[0].messages, source.sent[..good]);

    // 次の入力は受け付ける。配信先の接続もそのまま。
    let mut next = publisher(&harness, KEY_LANDSCAPE).await;
    next.preamble().await.unwrap();
    wait_messages(&fake, 0, good + 3).await;
    assert_eq!(fake.connection_count(), 1);
    harness.relay.shutdown().await;
}

/// 入力用のポートが使えないときは、理由を状態の写しに出す（勝手に別の場所で待ち受けない）。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reports_a_busy_ingest_port() {
    use splitfeed_core::{InputConfig, Relay, RelayConfig, Secret};

    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = occupied.local_addr().unwrap();
    let relay = Relay::start(
        RelayConfig {
            ingest_addr: address,
            app_name: APP.to_owned(),
            inputs: vec![InputConfig {
                id: InputId::Landscape,
                key: Secret::new(KEY_LANDSCAPE),
            }],
            limits: fast_limits(),
            tls: splitfeed_core::tls::client_config(rustls::RootCertStore::empty()),
            disk: std::sync::Arc::new(splitfeed_core::record::UnknownDisk),
        },
        Vec::new(),
    )
    .unwrap();
    relay.send(Command::StartRelay).unwrap();
    let begun = Instant::now();
    let error = loop {
        if let Some(error) = relay.snapshot_now().relay.listen_error {
            break error;
        }
        assert!(begun.elapsed() < PATIENCE);
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(error.contains(&address.to_string()), "{error}");
    assert!(!relay.snapshot_now().relay.accepting);

    // 空いたら、もう一度始められる。
    drop(occupied);
    relay.send(Command::StartRelay).unwrap();
    while !relay.snapshot_now().relay.accepting {
        assert!(begun.elapsed() < PATIENCE);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(relay.snapshot_now().relay.listen_error, None);
    relay.shutdown().await;
}

/// 配信先は最大8件。置き換え・無効・削除ができる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn destinations_can_be_added_replaced_disabled_and_removed() {
    let fake = FakeDestination::start().await;
    let other = FakeDestination::start().await;
    let configs = (0..8)
        .map(|i| destination(&format!("d{i}"), fake.port(), InputId::Landscape))
        .collect();
    let harness = Harness::start(fast_limits(), configs).await;
    assert_eq!(harness.relay.snapshot_now().destinations.len(), 8);

    // 9件目は断る。
    harness
        .relay
        .send(Command::UpsertDestination(destination(
            "d8",
            fake.port(),
            InputId::Landscape,
        )))
        .unwrap();
    harness
        .eventually("the ninth destination to be rejected", || {
            harness.has_event("destination_rejected")
        })
        .await;
    assert_eq!(harness.relay.snapshot_now().destinations.len(), 8);
    // 形の正しくない設定は、送る前に断る。
    let mut broken = destination("d0", fake.port(), InputId::Landscape);
    broken.host = String::new();
    assert!(
        harness
            .relay
            .send(Command::UpsertDestination(broken))
            .is_err()
    );

    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    for i in 0..8 {
        harness.wait_dest(&format!("d{i}"), "live").await;
    }
    source.preamble().await.unwrap();

    // 置き換え：d0 の行き先を変える。前の接続は終了を知らせて閉じる。
    harness
        .relay
        .send(Command::UpsertDestination(destination(
            "d0",
            other.port(),
            InputId::Landscape,
        )))
        .unwrap();
    other
        .wait_for("the replaced destination to connect", PATIENCE, |s| {
            !s.is_empty()
        })
        .await;
    harness.wait_dest("d0", "live").await;
    fake.wait_for("the old connection to end cleanly", PATIENCE, |s| {
        s.iter().filter(|s| s.ended_cleanly && s.closed).count() == 1
    })
    .await;

    // 無効：d1 を無効にする。
    let mut disabled = destination("d1", fake.port(), InputId::Landscape);
    disabled.enabled = false;
    harness
        .relay
        .send(Command::UpsertDestination(disabled))
        .unwrap();
    harness.wait_dest("d1", "disabled").await;

    // 削除：d2 を外す。
    harness
        .relay
        .send(Command::RemoveDestination("d2".into()))
        .unwrap();
    harness
        .eventually("the removed destination to disappear", || {
            harness.relay.snapshot_now().destinations.len() == 7
        })
        .await;
    fake.wait_for("three connections to end cleanly", PATIENCE, |s| {
        s.iter().filter(|s| s.ended_cleanly && s.closed).count() == 3
    })
    .await;

    // 残りは止まっていない。
    source.frames(0, 10, 10, 500, None).await.unwrap();
    let total = source.sent.len();
    fake.wait_for("the remaining five to receive everything", PATIENCE, |s| {
        s.iter().filter(|s| s.messages.len() == total).count() == 5
    })
    .await;
    harness.relay.shutdown().await;
}

/// 送り手が名乗った解像度とコマ数が、状態の写しに出る。入力が終わったら消える。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn declared_video_shape_appears_in_the_snapshot() {
    let harness = Harness::start(fast_limits(), Vec::new()).await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    assert_eq!(harness.input(InputId::Landscape).width, None);
    source.preamble().await.unwrap();
    harness
        .eventually("the declared shape", || {
            harness.input(InputId::Landscape).width.is_some()
        })
        .await;
    let view = harness.input(InputId::Landscape);
    assert_eq!(
        (view.width, view.height, view.framerate),
        (Some(1920), Some(1080), Some(30.0))
    );
    assert_eq!(harness.input(InputId::Portrait).width, None);
    harness.relay.shutdown().await;
}

/// 入力のキーを取り替えても、いま送っている入力は切れない。次につなぐときから新しいキーになる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn input_key_can_be_replaced_without_cutting_the_stream() {
    const NEW_KEY: &str = "replaced-landscape-key";
    let fake = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d", fake.port(), InputId::Landscape)],
    )
    .await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("d", "live").await;
    source.preamble().await.unwrap();

    // 縦型と同じキーにはできない。
    harness
        .relay
        .send(Command::SetInputKey {
            input: InputId::Landscape,
            key: Secret::new(KEY_PORTRAIT),
        })
        .unwrap();
    harness.wait_event("input_key_rejected").await;

    harness
        .relay
        .send(Command::SetInputKey {
            input: InputId::Landscape,
            key: Secret::new(NEW_KEY),
        })
        .unwrap();
    harness.wait_event("input_key_changed").await;

    // 送っている途中の入力は続く。
    source.frames(0, 30, 10, 2000, None).await.unwrap();
    let sent = source.unpublish().await.unwrap();
    wait_messages(&fake, 0, sent.len()).await;
    assert_eq!(fake.sessions()[0].messages, sent);

    // 古いキーは断られ、新しいキーは通る。
    harness
        .eventually("the input to end", || {
            harness.input(InputId::Landscape).state != "publishing"
        })
        .await;
    assert!(matches!(
        Publisher::connect(harness.ingest, APP, KEY_LANDSCAPE).await,
        Err(PublishError::Refused(_))
    ));
    let renewed = Publisher::connect(harness.ingest, APP, NEW_KEY).await;
    assert!(renewed.is_ok());
    harness.relay.shutdown().await;
}

/// 送り手が配信を終えるとき、終わりの知らせを続けて送っても、切断（リセット）で返さない。
/// ffmpeg は `FCUnpublish` のあとに `deleteStream` を送ってから閉じる。先に手放すと、
/// Windows では ffmpeg が「閉じるときにエラー」と報告する。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_publisher_that_ends_in_steps_is_closed_gracefully() {
    let fake = FakeDestination::start().await;
    let harness = Harness::start(
        fast_limits(),
        vec![destination("d0", fake.port(), InputId::Landscape)],
    )
    .await;
    for _ in 0..5 {
        let mut source = publisher(&harness, KEY_LANDSCAPE).await;
        source.preamble().await.unwrap();
        source.frames(0, 10, 30, 500, None).await.unwrap();
        source
            .unpublish_in_steps(Duration::from_millis(100))
            .await
            .expect("the relay closed the connection without a reset");
        harness
            .wait_input(InputId::Landscape, "waiting_reconnect")
            .await;
    }
    harness.relay.shutdown().await;
}

fn held(id: &str, port: u16) -> splitfeed_core::DestinationConfig {
    splitfeed_core::DestinationConfig {
        start: StartPolicy::OnCommand,
        ..destination(id, port, InputId::Landscape)
    }
}

fn start_of(id: &str, key: Option<&str>) -> Command {
    Command::StartDestinations(vec![DestinationStart {
        id: id.to_owned(),
        key: key.map(Secret::new),
    }])
}

/// 開始待ちの配信先には、開始を命じるまで何も送らない（つなぎもしない）。
/// 命じたら説明と設定のあと次のキーフレームから届き、止めたら開始待ちに戻る。
/// 入力が終わったら、次の入力でもまた開始待ちから始まる。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_destination_sends_nothing_until_started_and_returns_when_stopped() {
    let fake = FakeDestination::start().await;
    let harness = Harness::start(fast_limits(), vec![held("d", fake.port())]).await;

    // 入力が来る前の開始は予約にならない。
    harness.relay.send(start_of("d", None)).unwrap();
    harness.wait_event("destination_start_ignored").await;

    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("d", "held").await;
    source.preamble().await.unwrap();
    source
        .frames(0, 25, 10, 1000, Some(Duration::from_millis(2)))
        .await
        .unwrap();
    assert_eq!(harness.dest("d").state, "held");
    assert_eq!(fake.connection_count(), 0, "nothing is sent while held");
    assert_eq!(harness.dest("d").queue_bytes, 0);
    // 抱えているのは、途中から加わる配信先のために覚えておく説明と設定だけ。絵は1枚もためない。
    harness
        .eventually("no frame to be kept while held", || {
            harness.relay.snapshot_now().memory.payload_bytes < 1000
        })
        .await;

    harness.relay.send(start_of("d", None)).unwrap();
    harness.wait_dest("d", "live").await;
    source
        .frames(25, 40, 10, 1000, Some(Duration::from_millis(2)))
        .await
        .unwrap();

    harness
        .relay
        .send(Command::StopDestinations(vec!["d".to_owned()]))
        .unwrap();
    harness.wait_dest("d", "held").await;
    fake.wait_for("a clean end", PATIENCE, |s| {
        s.len() == 1 && s[0].ended_cleanly && s[0].closed
    })
    .await;
    assert_eq!(harness.input(InputId::Landscape).state, "publishing");

    source
        .frames(65, 10, 10, 1000, Some(Duration::from_millis(2)))
        .await
        .unwrap();
    let sent = source.unpublish().await.unwrap();
    let received = fake.sessions()[0].messages.clone();
    let start = assert_resumed(&received, &sent);
    assert!(start > 3, "the past must not be sent");
    assert!(
        received.len() - 3 < sent.len() - start,
        "nothing after the stop is sent"
    );
    assert_eq!(fake.connection_count(), 1);

    // 次の入力でも、勝手には送り始めない。
    harness.wait_dest("d", "idle").await;
    let mut again = publisher(&harness, KEY_LANDSCAPE).await;
    again.preamble().await.unwrap();
    harness.wait_dest("d", "held").await;
    again.frames(0, 10, 10, 1000, None).await.unwrap();
    assert_eq!(fake.connection_count(), 1);
    again.unpublish().await.unwrap();

    harness.relay.shutdown().await;
    fake.stop().await;
}

/// 配信のたびにキーが変わる配信先は、キーをもらうまで「キー待ち」。
/// もらったキーで送り、止めたら忘れる。キーは状態の写しにも出来事にも出ない。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn per_session_key_is_used_once_and_never_shown() {
    const ONE_TIME: &str = "one-time-key-7f3a91";
    let fake = FakeDestination::start().await;
    let other = FakeDestination::start().await;
    let config = splitfeed_core::DestinationConfig {
        stream_key: Secret::new(""),
        key_per_session: true,
        ..destination("late", fake.port(), InputId::Landscape)
    };
    assert_eq!(config.validate(), Ok(()));
    let harness = Harness::start(
        fast_limits(),
        vec![
            config,
            destination("fixed", other.port(), InputId::Landscape),
        ],
    )
    .await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    harness.wait_dest("late", "needs_key").await;
    // キー待ちの配信先があっても、ほかは普通に始まる。
    harness.wait_dest("fixed", "live").await;
    source.preamble().await.unwrap();
    source
        .frames(0, 25, 10, 1000, Some(Duration::from_millis(2)))
        .await
        .unwrap();

    // キーなしの開始では進まない。
    harness.relay.send(start_of("late", None)).unwrap();
    source
        .frames(25, 10, 10, 1000, Some(Duration::from_millis(2)))
        .await
        .unwrap();
    assert_eq!(harness.dest("late").state, "needs_key");
    assert_eq!(fake.connection_count(), 0);

    harness
        .relay
        .send(start_of("late", Some(ONE_TIME)))
        .unwrap();
    harness.wait_dest("late", "live").await;
    source
        .frames(35, 30, 10, 1000, Some(Duration::from_millis(2)))
        .await
        .unwrap();
    fake.wait_for("the session to carry media", PATIENCE, |s| {
        s.len() == 1 && s[0].messages.len() > 3
    })
    .await;
    assert_eq!(fake.sessions()[0].key, ONE_TIME);

    harness
        .relay
        .send(Command::StopDestinations(vec!["late".to_owned()]))
        .unwrap();
    harness.wait_dest("late", "needs_key").await;
    assert_eq!(harness.dest("fixed").state, "live");

    let shown = format!(
        "{:?}{:?}",
        harness.relay.snapshot_now(),
        harness.relay.events()
    );
    assert!(!shown.contains(ONE_TIME), "the key must never be shown");

    source.unpublish().await.unwrap();
    harness.relay.shutdown().await;
    fake.stop().await;
    other.stop().await;
}

/// キーフレームの間隔を、時刻から測って状態の写しに出す。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn keyframe_interval_is_measured_from_timestamps() {
    let harness = Harness::start(fast_limits(), vec![]).await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    source.preamble().await.unwrap();
    assert_eq!(
        harness.input(InputId::Landscape).keyframe_interval_max_ms,
        None
    );
    // 2秒ごとに3回、そのあと4秒あけて1回。
    for timestamp in [0u32, 2000, 4000, 6000, 10_000] {
        source.video(timestamp, true, 200).await.unwrap();
        source.video(timestamp + 33, false, 100).await.unwrap();
    }
    harness
        .eventually("the keyframe interval to be measured", || {
            let input = harness.input(InputId::Landscape);
            input.keyframe_interval_min_ms == Some(2000)
                && input.keyframe_interval_max_ms == Some(4000)
        })
        .await;
    source.unpublish().await.unwrap();
    harness.wait_input(InputId::Landscape, "idle").await;
    assert_eq!(
        harness.input(InputId::Landscape).keyframe_interval_max_ms,
        None,
        "forgotten when the input ends"
    );
    harness.relay.shutdown().await;
}

/// 配信のたびに変わるキーを断られたら要確認になり、新しいキーを入れればつながる。
/// 止めれば、要確認からでも開始待ち（キー待ち）に戻る。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rejected_per_session_key_can_be_replaced_or_given_up() {
    let fake = FakeDestination::start().await;
    fake.set_reject_publish(true);
    let config = splitfeed_core::DestinationConfig {
        stream_key: Secret::new(""),
        key_per_session: true,
        ..destination("d", fake.port(), InputId::Landscape)
    };
    let harness = Harness::start(fast_limits(), vec![config]).await;
    let mut source = publisher(&harness, KEY_LANDSCAPE).await;
    source.preamble().await.unwrap();
    harness.wait_dest("d", "needs_key").await;

    harness
        .relay
        .send(start_of("d", Some("wrong-key")))
        .unwrap();
    harness.wait_dest("d", "needs_attention").await;
    assert_eq!(harness.dest("d").reason, Some(ReasonCode::AuthRejected));

    harness
        .relay
        .send(Command::StopDestinations(vec!["d".to_owned()]))
        .unwrap();
    harness.wait_dest("d", "needs_key").await;

    harness
        .relay
        .send(start_of("d", Some("wrong-key")))
        .unwrap();
    harness.wait_dest("d", "needs_attention").await;
    fake.set_reject_publish(false);
    harness
        .relay
        .send(start_of("d", Some("right-key")))
        .unwrap();
    harness.wait_dest("d", "live").await;
    source.frames(0, 20, 10, 500, None).await.unwrap();
    fake.wait_for("media with the new key", PATIENCE, |s| {
        s.last()
            .is_some_and(|s| s.key == "right-key" && s.messages.len() > 3)
    })
    .await;

    source.unpublish().await.unwrap();
    harness.relay.shutdown().await;
    fake.stop().await;
}

/// まとめて置き換える命令は、1つでも正しくなければ1つも届かない。
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn upserting_many_is_all_or_nothing() {
    let harness = Harness::start(fast_limits(), vec![]).await;
    let good = destination("a", free_port(), InputId::Landscape);
    let mut bad = destination("b", free_port(), InputId::Landscape);
    bad.host = String::new();
    assert!(
        harness
            .relay
            .send(Command::UpsertDestinations(vec![good.clone(), bad]))
            .is_err()
    );
    harness
        .relay
        .send(Command::UpsertDestinations(vec![
            good,
            destination("c", free_port(), InputId::Portrait),
        ]))
        .unwrap();
    harness.wait_dest("a", "idle").await;
    harness.wait_dest("c", "idle").await;
    assert_eq!(harness.relay.snapshot_now().destinations.len(), 2);
    harness.relay.shutdown().await;
}
