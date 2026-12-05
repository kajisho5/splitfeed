//! 管理画面の窓口を、本物の心臓部につないで外から叩く。
//!
//! 仕様書の「管理UI境界」と「設定」のテスト：未認証・知らない接続元・CSRF なしの要求を断ること、
//! キーが応答・設定ファイル・診断に出ないこと、設定の変更が心臓部に届くこと。

use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use splitfeed_api::{AppState, Assets, Auth, Loaded, Service, boot};
use splitfeed_config::secrets::{self, SecretStore};
use splitfeed_config::{MemorySecrets, Store};
use splitfeed_core::{Command, Relay};
use splitfeed_testkit::destination::FakeDestination;
use splitfeed_testkit::publisher::{PublishError, Publisher};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;

const DESTINATION_KEY: &str = "sk-live-0123456789-destination-secret";

struct Page;

impl Assets for Page {
    fn get(&self, path: &str) -> Option<Cow<'static, [u8]>> {
        (path == "index.html")
            .then(|| Cow::Borrowed(&b"<!doctype html><title>SPLITFEED</title>"[..]))
    }
}

/// 置き場を、テストから中をのぞけるように共有する。
struct Shared(Arc<MemorySecrets>);

impl SecretStore for Shared {
    fn get(
        &self,
        name: &str,
    ) -> Result<Option<splitfeed_core::Secret>, splitfeed_config::SecretError> {
        self.0.get(name)
    }
    fn set(
        &self,
        name: &str,
        value: &splitfeed_core::Secret,
    ) -> Result<(), splitfeed_config::SecretError> {
        self.0.set(name, value)
    }
    fn delete(&self, name: &str) -> Result<(), splitfeed_config::SecretError> {
        self.0.delete(name)
    }
    fn persistent(&self) -> bool {
        true
    }
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct App {
    port: u16,
    ingest: std::net::SocketAddr,
    auth: Arc<Auth>,
    secrets: Arc<MemorySecrets>,
    dir: tempfile::TempDir,
    cancel: CancellationToken,
    relay: Arc<Relay>,
}

impl App {
    async fn start() -> App {
        Self::start_in(
            tempfile::tempdir().unwrap(),
            Arc::new(MemorySecrets::default()),
        )
        .await
    }

    /// 同じフォルダと同じ置き場で起動する（再起動のつもり）。
    async fn start_in(dir: tempfile::TempDir, secrets: Arc<MemorySecrets>) -> App {
        let store = Store::open(dir.path()).unwrap();
        // 初回なら、ほかのテストとぶつからないポートの設定を先に置く。
        if store.load().unwrap().is_none() {
            let mut config = splitfeed_config::ConfigFile::default();
            config.ingest.addr = format!("127.0.0.1:{}", free_port()).parse().unwrap();
            store.save(&config).unwrap();
        }
        let tls = splitfeed_core::tls::client_config(rustls::RootCertStore::empty());
        let started = boot(&store, secrets.as_ref(), tls).unwrap();
        let ingest = started.relay_config.ingest_addr;
        let relay = Arc::new(Relay::start(started.relay_config, started.destinations).unwrap());
        relay.send(Command::StartRelay).unwrap();

        let service = Arc::new(Service::new(
            Arc::clone(&relay),
            store,
            Box::new(Shared(Arc::clone(&secrets))),
            Loaded {
                config: started.config,
                keyless: started.keyless,
                notices: started.notices,
            },
            None,
            tokio::sync::watch::channel(None).1,
        ));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let auth = Arc::new(Auth::default());
        let cancel = CancellationToken::new();
        let state = AppState {
            service,
            auth: Arc::clone(&auth),
            assets: Arc::new(Page),
            port,
            shutdown: cancel.clone(),
            on_session_opened: Arc::new(|| {}),
        };
        tokio::spawn(splitfeed_api::serve(listener, state, cancel.clone()));
        App {
            port,
            ingest,
            auth,
            secrets,
            dir,
            cancel,
            relay,
        }
    }

    fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    fn origin(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// 要求を1つ送る。ヘッダーは渡したものだけを付ける（Host も含めて）。
    async fn raw(&self, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> Reply {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        let mut request = format!("{method} {path} HTTP/1.1\r\nConnection: close\r\n");
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        if !body.is_empty() || method != "GET" {
            request.push_str(&format!("Content-Length: {}\r\n", body.len()));
        }
        request.push_str("\r\n");
        request.push_str(body);
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).await.unwrap();
        Reply::parse(&String::from_utf8(bytes).unwrap())
    }

    /// 一回限りのコードで入り、合い鍵と合言葉を得る。
    async fn login(&self) -> Login {
        let code = self.auth.issue_bootstrap();
        let reply = self
            .raw(
                "POST",
                "/api/session",
                &[
                    ("Host", &self.host()),
                    ("Origin", "null"),
                    ("Content-Type", "application/x-www-form-urlencoded"),
                ],
                &format!("code={}", code.expose()),
            )
            .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        let cookie = reply.header("set-cookie").expect("a cookie");
        assert!(cookie.contains("HttpOnly"), "{cookie}");
        assert!(cookie.contains("SameSite=Strict"), "{cookie}");
        let cookie = cookie.split(';').next().unwrap().to_owned();
        let info = self
            .raw(
                "GET",
                "/api/session",
                &[("Host", &self.host()), ("Cookie", &cookie)],
                "",
            )
            .await;
        assert_eq!(info.status, 200);
        let csrf = info.json()["csrf"].as_str().unwrap().to_owned();
        Login { cookie, csrf }
    }

    async fn get(&self, login: &Login, path: &str) -> Reply {
        self.raw(
            "GET",
            path,
            &[("Host", &self.host()), ("Cookie", &login.cookie)],
            "",
        )
        .await
    }

    async fn call(&self, login: &Login, method: &str, path: &str, body: &str) -> Reply {
        self.raw(
            method,
            path,
            &[
                ("Host", &self.host()),
                ("Origin", &self.origin()),
                ("Cookie", &login.cookie),
                ("X-CSRF-Token", &login.csrf),
                ("Content-Type", "application/json"),
            ],
            body,
        )
        .await
    }

    async fn stop(self) -> (tempfile::TempDir, Arc<MemorySecrets>) {
        self.cancel.cancel();
        // 窓口の仕事が心臓部を手放すのを待ってから、心臓部を止める。
        let mut relay = self.relay;
        let relay = loop {
            match Arc::try_unwrap(relay) {
                Ok(relay) => break relay,
                Err(shared) => {
                    relay = shared;
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        };
        relay.shutdown().await;
        (self.dir, self.secrets)
    }
}

struct Login {
    cookie: String,
    csrf: String,
}

struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}

impl Reply {
    fn parse(text: &str) -> Reply {
        let (head, body) = text.split_once("\r\n\r\n").expect("a complete reply");
        let mut lines = head.lines();
        let status = lines
            .next()
            .and_then(|line| line.split(' ').nth(1))
            .and_then(|code| code.parse().ok())
            .expect("a status line");
        let headers = lines
            .filter_map(|line| line.split_once(": "))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned()))
            .collect();
        Reply {
            status,
            headers,
            body: body.to_owned(),
        }
    }

    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.body).unwrap_or_else(|_| panic!("not json: {}", self.body))
    }

    fn error(&self) -> String {
        self.json()["error"].as_str().unwrap_or_default().to_owned()
    }
}

fn destination_body(name: &str, port: u16, key: &str) -> String {
    serde_json::json!({
        "name": name,
        "enabled": true,
        "input": "landscape",
        "url": format!("rtmp://127.0.0.1:{port}/app"),
        "stream_key": key,
    })
    .to_string()
}

async fn eventually<F, Fut>(what: &str, mut ready: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !ready().await {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn strangers_are_turned_away() {
    let app = App::start().await;
    let host = app.host();

    // 認証していなくても画面のファイルは出す（開き直しの案内を出すため）。API は出さない。
    let page = app.raw("GET", "/", &[("Host", &host)], "").await;
    assert_eq!(page.status, 200);
    assert_eq!(page.header("x-frame-options"), Some("DENY"));
    assert_eq!(page.header("cache-control"), Some("no-store"));
    assert!(page.header("content-security-policy").is_some());
    for path in [
        "/api/state",
        "/api/session",
        "/api/destinations",
        "/api/diagnostics",
        "/api/events",
        "/api/nothing",
    ] {
        let reply = app.raw("GET", path, &[("Host", &host)], "").await;
        assert_eq!(
            (reply.status, reply.error().as_str()),
            (401, "unauthenticated"),
            "{path}"
        );
    }

    // 知らない Host（名前を 127.0.0.1 に向け直す攻撃）と、知らない Origin。
    let reply = app.raw("GET", "/", &[("Host", "evil.example")], "").await;
    assert_eq!((reply.status, reply.error().as_str()), (403, "bad_host"));
    let login = app.login().await;
    let reply = app
        .raw(
            "GET",
            "/api/state",
            &[
                ("Host", &host),
                ("Origin", "http://evil.example"),
                ("Cookie", &login.cookie),
            ],
            "",
        )
        .await;
    assert_eq!((reply.status, reply.error().as_str()), (403, "bad_origin"));

    // 合い鍵があっても、合言葉（CSRF）がなければ状態は変えられない。
    let no_csrf = app
        .raw(
            "POST",
            "/api/relay/stop",
            &[
                ("Host", &host),
                ("Origin", &app.origin()),
                ("Cookie", &login.cookie),
            ],
            "",
        )
        .await;
    assert_eq!(
        (no_csrf.status, no_csrf.error().as_str()),
        (403, "bad_csrf")
    );
    let wrong_csrf = app
        .raw(
            "POST",
            "/api/relay/stop",
            &[
                ("Host", &host),
                ("Origin", &app.origin()),
                ("Cookie", &login.cookie),
                ("X-CSRF-Token", "0000"),
            ],
            "",
        )
        .await;
    assert_eq!(wrong_csrf.status, 403);
    // Origin のない変更要求も断る。
    let no_origin = app
        .raw(
            "POST",
            "/api/relay/stop",
            &[
                ("Host", &host),
                ("Cookie", &login.cookie),
                ("X-CSRF-Token", &login.csrf),
            ],
            "",
        )
        .await;
    assert_eq!(
        (no_origin.status, no_origin.error().as_str()),
        (403, "bad_origin")
    );
    // 断られたので、受付は続いている。
    assert_eq!(
        app.get(&login, "/api/state").await.json()["relay"]["accepting"],
        true
    );

    // GET では何も変わらない（変更の道に GET で来ても受け付けない）。
    let reply = app.get(&login, "/api/relay/stop").await;
    assert_eq!(reply.status, 405);
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_one_time_code_works_once_and_guessing_is_slowed_down() {
    let app = App::start().await;
    let host = app.host();
    let form = [
        ("Host", host.as_str()),
        ("Origin", "null"),
        ("Content-Type", "application/x-www-form-urlencoded"),
    ];
    let code = app.auth.issue_bootstrap();
    let body = format!("code={}", code.expose());
    assert_eq!(
        app.raw("POST", "/api/session", &form, &body).await.status,
        200
    );
    let again = app.raw("POST", "/api/session", &form, &body).await;
    assert_eq!(again.status, 401);
    assert!(again.header("set-cookie").is_none());
    assert!(!again.body.contains(code.expose()));

    // よそのサイトからコードを送らせることはできない。
    let fresh = app.auth.issue_bootstrap();
    let foreign = app
        .raw(
            "POST",
            "/api/session",
            &[
                ("Host", &host),
                ("Origin", "http://evil.example"),
                ("Content-Type", "application/x-www-form-urlencoded"),
            ],
            &format!("code={}", fresh.expose()),
        )
        .await;
    assert_eq!(foreign.status, 403);

    // まちがいが続くと、正しいコードでもしばらく通らない。
    for _ in 0..4 {
        assert_eq!(
            app.raw("POST", "/api/session", &form, "code=guess")
                .await
                .status,
            401
        );
    }
    let locked = app
        .raw(
            "POST",
            "/api/session",
            &form,
            &format!("code={}", fresh.expose()),
        )
        .await;
    assert_eq!(locked.status, 429);
    assert!(locked.header("retry-after").is_some());
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn destinations_are_saved_applied_and_never_echo_the_key() {
    let app = App::start().await;
    let login = app.login().await;
    let fake = FakeDestination::start().await;

    // 入力がおかしいものは保存しない。
    for (body, field, code) in [
        (
            destination_body("", fake.port(), DESTINATION_KEY),
            "name",
            "name_invalid",
        ),
        (
            destination_body("あおぞら動画", fake.port(), ""),
            "stream_key",
            "key_required",
        ),
        (
            destination_body("あおぞら動画", fake.port(), DESTINATION_KEY)
                .replace("rtmp://", "http://"),
            "url",
            "url_scheme",
        ),
        (
            destination_body("あおぞら動画", fake.port(), DESTINATION_KEY)
                .replace("rtmp://127.0.0.1", "rtmp://user:pass@127.0.0.1"),
            "url",
            "url_credentials",
        ),
    ] {
        let reply = app.call(&login, "POST", "/api/destinations", &body).await;
        assert_eq!(reply.status, 422, "{}", reply.body);
        assert_eq!(reply.json()["field"], field);
        assert_eq!(reply.error(), code);
    }
    assert_eq!(
        app.get(&login, "/api/destinations").await.json(),
        serde_json::json!([])
    );

    // 追加する。応答にも一覧にもキーは出ない。
    let created = app
        .call(
            &login,
            "POST",
            "/api/destinations",
            &destination_body("あおぞら動画 メイン", fake.port(), DESTINATION_KEY),
        )
        .await;
    assert_eq!(created.status, 201, "{}", created.body);
    assert!(!created.body.contains(DESTINATION_KEY));
    let info = created.json();
    let id = info["id"].as_str().unwrap().to_owned();
    assert_eq!(info["has_key"], true);
    assert_eq!(info["local_address"], true);
    assert_eq!(info["url"], format!("rtmp://127.0.0.1:{}/app", fake.port()));

    // 設定ファイルにキーはなく、置き場にある。
    let on_disk = std::fs::read_to_string(app.dir.path().join("config.json")).unwrap();
    assert!(on_disk.contains("あおぞら動画 メイン"));
    assert!(!on_disk.contains(DESTINATION_KEY));
    assert_eq!(
        app.secrets
            .get(&secrets::destination_key_name(&id))
            .unwrap()
            .map(|key| key.expose().to_owned())
            .as_deref(),
        Some(DESTINATION_KEY)
    );

    // 心臓部に届いている：OBS の代わりの送り手から送ると、配信先に届く。
    let key_reply = app
        .call(
            &login,
            "POST",
            "/api/ingest/key",
            r#"{"input":"landscape"}"#,
        )
        .await;
    assert_eq!(key_reply.status, 200);
    let input_key = key_reply.json()["key"].as_str().unwrap().to_owned();
    let ingest = app.get(&login, "/api/ingest").await.json();
    assert_eq!(ingest["server_url"], format!("rtmp://{}/live", app.ingest));
    assert!(
        !ingest.to_string().contains(&input_key),
        "the key is shown only once"
    );

    let mut source = Publisher::connect(app.ingest, "live", &input_key)
        .await
        .unwrap();
    eventually("the destination to be live", || async {
        let state = app.get(&login, "/api/state").await.json();
        state["destinations"][0]["state"] == "live"
    })
    .await;
    source.preamble().await.unwrap();
    source.frames(0, 30, 10, 2000, None).await.unwrap();
    let sent = source.unpublish().await.unwrap();
    eventually("the media to arrive", || async {
        fake.sessions()
            .first()
            .is_some_and(|session| session.messages.len() == sent.len())
    })
    .await;
    assert_eq!(fake.sessions()[0].messages, sent);
    assert_eq!(fake.sessions()[0].key, DESTINATION_KEY);

    // キー欄を空にして変更すると、保存済みのキーを保つ。
    let renamed = app
        .call(
            &login,
            "PUT",
            &format!("/api/destinations/{id}"),
            &destination_body("あおぞら動画 予備", fake.port(), ""),
        )
        .await;
    assert_eq!(renamed.status, 200, "{}", renamed.body);
    assert_eq!(renamed.json()["name"], "あおぞら動画 予備");
    assert_eq!(
        app.secrets
            .get(&secrets::destination_key_name(&id))
            .unwrap()
            .unwrap()
            .expose(),
        DESTINATION_KEY
    );

    // どの応答にも、診断にも、キーは出ない。
    for path in [
        "/api/state",
        "/api/destinations",
        "/api/diagnostics",
        "/api/ingest",
        "/api/session",
    ] {
        let reply = app.get(&login, path).await;
        assert_eq!(reply.status, 200, "{path}");
        assert!(!reply.body.contains(DESTINATION_KEY), "{path}");
        assert!(!reply.body.contains(&input_key), "{path}");
    }
    let export = app
        .call(&login, "POST", "/api/diagnostics/export", "")
        .await;
    assert_eq!(export.status, 200);
    assert!(
        export
            .header("content-disposition")
            .unwrap()
            .contains("attachment")
    );
    assert!(
        export.json()["events"]
            .as_array()
            .is_some_and(|events| !events.is_empty())
    );
    for secret in [DESTINATION_KEY, input_key.as_str(), login.csrf.as_str()] {
        assert!(!export.body.contains(secret));
    }
    let token = login.cookie.split_once('=').unwrap().1;
    assert!(!export.body.contains(token));

    // 知らない ID。
    let missing = app
        .call(&login, "DELETE", "/api/destinations/d-nothing", "")
        .await;
    assert_eq!(
        (missing.status, missing.error().as_str()),
        (404, "destination_not_found")
    );
    let missing = app
        .call(&login, "POST", "/api/destinations/d-nothing/retry", "")
        .await;
    assert_eq!(missing.status, 404);

    // 削除すると、設定からも置き場からも心臓部からも消える。
    let deleted = app
        .call(&login, "DELETE", &format!("/api/destinations/{id}"), "")
        .await;
    assert_eq!(deleted.status, 204);
    assert!(
        app.secrets
            .get(&secrets::destination_key_name(&id))
            .unwrap()
            .is_none()
    );
    eventually("the destination to disappear", || async {
        let state = app.get(&login, "/api/state").await.json();
        state["destinations"].as_array().is_some_and(Vec::is_empty)
    })
    .await;
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn at_most_eight_destinations() {
    let app = App::start().await;
    let login = app.login().await;
    for index in 0..8 {
        let body = destination_body(&format!("配信先 {index}"), 1935, DESTINATION_KEY);
        assert_eq!(
            app.call(&login, "POST", "/api/destinations", &body)
                .await
                .status,
            201
        );
    }
    let ninth = app
        .call(
            &login,
            "POST",
            "/api/destinations",
            &destination_body("配信先 9", 1935, DESTINATION_KEY),
        )
        .await;
    assert_eq!(
        (ninth.status, ninth.error().as_str()),
        (409, "too_many_destinations")
    );
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn settings_and_keys_survive_a_restart() {
    let app = App::start().await;
    let login = app.login().await;
    let first_key = app
        .call(&login, "POST", "/api/ingest/key", r#"{"input":"portrait"}"#)
        .await
        .json()["key"]
        .as_str()
        .unwrap()
        .to_owned();
    let created = app
        .call(
            &login,
            "POST",
            "/api/destinations",
            &destination_body("みなと配信", 1935, DESTINATION_KEY),
        )
        .await;
    let id = created.json()["id"].as_str().unwrap().to_owned();
    let (dir, kept) = app.stop().await;

    // 同じ設定とキーで起動し直す。前の合い鍵は使えない（合い鍵は保存しない）。
    let app = App::start_in(dir, kept).await;
    let stale = app.get(&login, "/api/state").await;
    assert_eq!(stale.status, 401);
    let login = app.login().await;
    let list = app.get(&login, "/api/destinations").await.json();
    assert_eq!(list[0]["id"], id.as_str());
    assert_eq!(list[0]["has_key"], true);
    assert!(
        Publisher::connect(app.ingest, "live", &first_key)
            .await
            .is_ok()
    );
    assert!(matches!(
        Publisher::connect(app.ingest, "live", "not-the-key").await,
        Err(PublishError::Refused(_))
    ));
    let (dir, _) = app.stop().await;

    // キーの置き場が空になった場合（保存の仕組みがないOSで再起動した、など）：
    // 配信先は設定に残り、「キーがない」と分かる。勝手に消さない。
    let app = App::start_in(dir, Arc::new(MemorySecrets::default())).await;
    let login = app.login().await;
    let list = app.get(&login, "/api/destinations").await.json();
    assert_eq!(list[0]["has_key"], false);
    let state = app.get(&login, "/api/state").await.json();
    assert_eq!(state["keyless"][0]["id"], id.as_str());
    assert_eq!(state["destinations"], serde_json::json!([]));
    // キーを入れ直すと動き出す。
    let fixed = app
        .call(
            &login,
            "PUT",
            &format!("/api/destinations/{id}"),
            &destination_body("みなと配信", 1935, DESTINATION_KEY),
        )
        .await;
    assert_eq!(fixed.status, 200, "{}", fixed.body);
    eventually("the destination to reach the relay", || async {
        let state = app.get(&login, "/api/state").await.json();
        state["keyless"] == serde_json::json!([]) && state["destinations"][0]["id"] == id.as_str()
    })
    .await;
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn state_is_pushed_every_second() {
    let app = App::start().await;
    let login = app.login().await;
    let mut stream = TcpStream::connect(("127.0.0.1", app.port)).await.unwrap();
    let request = format!(
        "GET /api/events HTTP/1.1\r\nHost: {}\r\nCookie: {}\r\n\r\n",
        app.host(),
        login.cookie
    );
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut seen = String::new();
    let mut buffer = [0u8; 4096];
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    // 最初の1つはすぐ、次は1秒後に届く。
    while seen.matches("event: state").count() < 2 {
        let read = tokio::time::timeout_at(deadline, stream.read(&mut buffer))
            .await
            .expect("two state events within 10 seconds")
            .unwrap();
        assert!(read > 0, "the stream closed early: {seen}");
        seen.push_str(&String::from_utf8_lossy(&buffer[..read]));
    }
    assert!(seen.contains("text/event-stream"));
    assert!(seen.contains("\"accepting\":true"));
    assert!(seen.contains("\"pc_check\":{\"status\":\"absent\"}"));
    drop(stream);

    // 受付を止めると、状態に現れる。
    assert_eq!(
        app.call(&login, "POST", "/api/relay/stop", "").await.status,
        202
    );
    eventually("the relay to stop accepting", || async {
        app.get(&login, "/api/state").await.json()["relay"]["accepting"] == false
    })
    .await;
    assert!(Publisher::connect(app.ingest, "live", "any").await.is_err());
    assert_eq!(
        app.call(&login, "POST", "/api/relay/start", "")
            .await
            .status,
        202
    );
    eventually("the relay to accept again", || async {
        app.get(&login, "/api/state").await.json()["relay"]["accepting"] == true
    })
    .await;
    app.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn oversized_and_malformed_bodies_are_refused() {
    let app = App::start().await;
    let login = app.login().await;
    let huge = destination_body(&"あ".repeat(20_000), 1935, DESTINATION_KEY);
    let reply = app.call(&login, "POST", "/api/destinations", &huge).await;
    assert_eq!(reply.status, 413);
    let reply = app
        .call(&login, "POST", "/api/destinations", "{ not json")
        .await;
    assert!((400..500).contains(&reply.status), "{}", reply.status);
    let unknown = r#"{"name":"x","enabled":true,"input":"landscape","url":"rtmp://a.example/app","stream_key":"k","extra":1}"#;
    let reply = app.call(&login, "POST", "/api/destinations", unknown).await;
    assert!((400..500).contains(&reply.status), "{}", reply.status);
    assert_eq!(
        app.get(&login, "/api/destinations").await.json(),
        serde_json::json!([])
    );
    app.stop().await;
}
