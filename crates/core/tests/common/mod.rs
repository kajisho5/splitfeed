//! 結合テストで共通に使う補助。
#![allow(dead_code)]

use std::net::{SocketAddr, TcpListener};
use std::time::{Duration, Instant};

use splitfeed_core::snapshot::{DestinationView, InputView};
use splitfeed_core::{
    Command, DestinationConfig, InputConfig, InputId, Limits, Relay, RelayConfig, Scheme, Secret,
    StartPolicy,
};
use splitfeed_testkit::Recorded;
use splitfeed_testkit::destination::FakeDestination;

pub const APP: &str = "live";
pub const KEY_LANDSCAPE: &str = "test-key-landscape";
pub const KEY_PORTRAIT: &str = "test-key-portrait";
/// 待つときの上限。遅い CI でも足りる長さ。
pub const PATIENCE: Duration = Duration::from_secs(20);

/// いま空いているポートを1つ選ぶ。
pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("local address")
        .port()
}

/// テスト用の短い待ち時間。仕様の初期値とは別に、範囲の中でいちばん短い値を使う。
pub fn fast_limits() -> Limits {
    Limits {
        connect_timeout: Duration::from_secs(2),
        write_timeout: Duration::from_secs(1),
        backoff_base: Duration::from_millis(100),
        backoff_max: Duration::from_secs(1),
        drain_timeout: Duration::from_secs(2),
        input_reconnect_grace: Duration::from_millis(1500),
        ..Limits::default()
    }
}

pub fn destination(id: &str, port: u16, input: InputId) -> DestinationConfig {
    DestinationConfig {
        id: id.to_owned(),
        name: format!("配信先 {id}"),
        enabled: true,
        input,
        scheme: Scheme::Rtmp,
        host: "127.0.0.1".to_owned(),
        port,
        app: "app".to_owned(),
        stream_key: Secret::new(format!("destination-key-{id}")),
        start: StartPolicy::WithInput,
        key_per_session: false,
    }
}

/// 空きを好きに変えられる、作り物のディスク。
pub struct TestDisk(pub std::sync::atomic::AtomicU64);

impl splitfeed_core::record::DiskSpace for TestDisk {
    fn free_bytes(&self, _dir: &std::path::Path) -> Option<u64> {
        Some(self.0.load(std::sync::atomic::Ordering::Relaxed))
    }
}

pub struct Harness {
    pub relay: Relay,
    pub ingest: SocketAddr,
    /// 録画を置く場所の空き。初めは十分にある。
    pub disk: std::sync::Arc<TestDisk>,
}

impl Harness {
    pub async fn start(limits: Limits, destinations: Vec<DestinationConfig>) -> Self {
        Self::start_with_roots(limits, destinations, rustls::RootCertStore::empty()).await
    }

    pub async fn start_with_roots(
        limits: Limits,
        destinations: Vec<DestinationConfig>,
        roots: rustls::RootCertStore,
    ) -> Self {
        let ingest: SocketAddr = format!("127.0.0.1:{}", free_port())
            .parse()
            .expect("address");
        let disk = std::sync::Arc::new(TestDisk(std::sync::atomic::AtomicU64::new(u64::MAX)));
        let config = RelayConfig {
            ingest_addr: ingest,
            app_name: APP.to_owned(),
            inputs: vec![
                InputConfig {
                    id: InputId::Landscape,
                    key: Secret::new(KEY_LANDSCAPE),
                },
                InputConfig {
                    id: InputId::Portrait,
                    key: Secret::new(KEY_PORTRAIT),
                },
            ],
            limits,
            tls: splitfeed_core::tls::client_config(roots),
            disk: disk.clone(),
        };
        let relay = Relay::start(config, destinations).expect("valid config");
        relay.send(Command::StartRelay).expect("send");
        let harness = Self {
            relay,
            ingest,
            disk,
        };
        harness
            .eventually("the relay to accept inputs", || {
                harness.relay.snapshot_now().relay.accepting
            })
            .await;
        harness
    }

    /// 条件を満たすまで待つ。間に合わなければ、状態の写しと出来事を付けて止まる。
    pub async fn eventually(&self, what: &str, ready: impl Fn() -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !ready() {
            if Instant::now() >= deadline {
                panic!(
                    "timed out waiting for {what}\nsnapshot: {:#?}\nevents: {:#?}",
                    self.relay.snapshot_now(),
                    self.relay.events()
                );
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    pub fn dest(&self, id: &str) -> DestinationView {
        self.relay
            .snapshot_now()
            .destinations
            .into_iter()
            .find(|d| d.id == id)
            .unwrap_or_else(|| panic!("destination {id} is not in the snapshot"))
    }

    pub fn input(&self, id: InputId) -> InputView {
        self.relay
            .snapshot_now()
            .inputs
            .into_iter()
            .find(|i| i.id == id)
            .expect("input in snapshot")
    }

    pub async fn wait_dest(&self, id: &str, state: &str) {
        self.eventually(&format!("destination {id} to be {state}"), || {
            // 足した直後は、まだ状態の写しに載っていないことがある。
            self.relay
                .snapshot_now()
                .destinations
                .iter()
                .any(|d| d.id == id && d.state == state)
        })
        .await;
    }

    /// 決まった名前の出来事が記録されるまで待って、最初の1件を返す。
    pub async fn wait_event(&self, code: &str) -> splitfeed_core::events::Event {
        self.eventually(&format!("the event {code}"), || self.has_event(code))
            .await;
        self.relay
            .events()
            .into_iter()
            .find(|e| e.code == code)
            .expect("just observed")
    }

    pub async fn wait_input(&self, id: InputId, state: &str) {
        self.eventually(&format!("input {id:?} to be {state}"), || {
            self.input(id).state == state
        })
        .await;
    }

    pub fn has_event(&self, code: &str) -> bool {
        self.relay.events().iter().any(|e| e.code == code)
    }
}

/// 偽の配信先が、決まった数のメッセージを受け取り終えるまで待つ。
pub async fn wait_messages(fake: &FakeDestination, session: usize, count: usize) {
    fake.wait_for(
        &format!("{count} messages in session {session}"),
        PATIENCE,
        |s| s.get(session).is_some_and(|s| s.messages.len() >= count),
    )
    .await;
}

/// 途中から入った配信先が受け取ったものが、正しい形かどうかを確かめる。
///
/// 正しい形：説明 → 映像の設定 → 音声の設定 → キーフレーム → 以後は送り手の並びと同じ（抜けなし）。
/// 送り手の並びの中で、流れ始めた位置を返す。
pub fn assert_resumed(received: &[Recorded], sent: &[Recorded]) -> usize {
    assert!(
        received.len() > 3,
        "received only {} messages",
        received.len()
    );
    assert_eq!(received[0], sent[0], "stream description first");
    assert_eq!(received[1], sent[1], "video setup second");
    assert_eq!(received[2], sent[2], "audio setup third");
    let first = &received[3];
    assert!(first.is_h264_keyframe(), "media must start at a keyframe");
    let start = sent
        .iter()
        .position(|m| m == first)
        .expect("the first media message was sent by the publisher");
    assert!(start >= 3);
    let tail = &received[3..];
    assert!(sent.len() >= start + tail.len());
    assert_eq!(
        tail,
        &sent[start..start + tail.len()],
        "no gaps after the keyframe"
    );
    start
}
