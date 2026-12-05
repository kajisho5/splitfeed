//! 偽の配信先。RTMP の配信を受け付け、受け取ったメッセージをそのまま記録する。

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use splitfeed_core::session::{CSID_CONTROL, Framed, SessionError, handshake_server};
use splitfeed_rtmp::amf0::Value;
use splitfeed_rtmp::chunk::DecoderLimits;
use splitfeed_rtmp::message::{self, Command, type_id};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use tokio_util::sync::CancellationToken;

use crate::Recorded;

/// 1回の接続で受け取ったもの。
#[derive(Debug, Clone, Default)]
pub struct Session {
    pub app: String,
    pub key: String,
    pub messages: Vec<Recorded>,
    /// 各メッセージを受け取り終えた時刻。
    pub arrived: Vec<Instant>,
    /// 配信の終了（FCUnpublish か deleteStream）を知らされたかどうか。
    pub ended_cleanly: bool,
    /// 接続が閉じたかどうか。
    pub closed: bool,
}

#[derive(Default)]
struct State {
    sessions: Mutex<Vec<Session>>,
    connections: AtomicU64,
    stall: AtomicBool,
    reject_publish: AtomicBool,
    reject_connect: AtomicBool,
    kick: Notify,
}

pub struct FakeDestination {
    addr: SocketAddr,
    state: Arc<State>,
    cancel: CancellationToken,
    task: JoinHandle<()>,
}

impl FakeDestination {
    /// 空いているポートで待ち受ける。
    pub async fn start() -> Self {
        Self::start_with("127.0.0.1:0".parse().expect("address"), None).await
    }

    /// 決まった場所で待ち受ける。
    pub async fn start_on(addr: SocketAddr) -> Self {
        Self::start_with(addr, None).await
    }

    /// TLS（RTMPS）で待ち受ける。
    pub async fn start_tls(acceptor: TlsAcceptor) -> Self {
        Self::start_with("127.0.0.1:0".parse().expect("address"), Some(acceptor)).await
    }

    async fn start_with(addr: SocketAddr, tls: Option<TlsAcceptor>) -> Self {
        let listener = TcpListener::bind(addr)
            .await
            .expect("bind fake destination");
        let addr = listener.local_addr().expect("local address");
        let state = Arc::new(State::default());
        let cancel = CancellationToken::new();
        let task = tokio::spawn(accept_loop(
            listener,
            tls,
            Arc::clone(&state),
            cancel.clone(),
        ));
        Self {
            addr,
            state,
            cancel,
            task,
        }
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// 読むのを止める（遅い配信先のまね）。`false` で再開。
    pub fn set_stall(&self, stall: bool) {
        self.state.stall.store(stall, Ordering::SeqCst);
    }

    /// 配信開始の命令を、キーの拒否として断る。
    pub fn set_reject_publish(&self, reject: bool) {
        self.state.reject_publish.store(reject, Ordering::SeqCst);
    }

    /// 接続の命令（アプリ名）を断る。
    pub fn set_reject_connect(&self, reject: bool) {
        self.state.reject_connect.store(reject, Ordering::SeqCst);
    }

    /// いまつながっている接続を、何も言わずに切る。
    pub fn disconnect_all(&self) {
        self.state.kick.notify_waiters();
    }

    /// これまでに受け付けた接続の数。
    pub fn connection_count(&self) -> u64 {
        self.state.connections.load(Ordering::SeqCst)
    }

    /// 配信開始まで進んだ接続ごとの記録（古い順）。
    pub fn sessions(&self) -> Vec<Session> {
        self.state.sessions.lock().expect("sessions lock").clone()
    }

    /// 条件を満たすまで待つ。間に合わなければ、そのときの記録の要約を付けて止まる。
    pub async fn wait_for(&self, what: &str, limit: Duration, ready: impl Fn(&[Session]) -> bool) {
        let deadline = Instant::now() + limit;
        loop {
            {
                let sessions = self.state.sessions.lock().expect("sessions lock");
                if ready(&sessions) {
                    return;
                }
                if Instant::now() >= deadline {
                    let summary: Vec<String> = sessions
                        .iter()
                        .map(|s| {
                            format!(
                                "{} messages, clean={}, closed={}",
                                s.messages.len(),
                                s.ended_cleanly,
                                s.closed
                            )
                        })
                        .collect();
                    panic!("timed out waiting for {what}; sessions: {summary:?}");
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    /// 止める。つながっている接続も閉じる。
    pub async fn stop(self) {
        self.cancel.cancel();
        self.task.await.expect("fake destination task");
    }
}

async fn accept_loop(
    listener: TcpListener,
    tls: Option<TlsAcceptor>,
    state: Arc<State>,
    cancel: CancellationToken,
) {
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            accepted = listener.accept() => {
                let (stream, _) = accepted.expect("accept");
                state.connections.fetch_add(1, Ordering::SeqCst);
                let state = Arc::clone(&state);
                let cancel = cancel.clone();
                let tls = tls.clone();
                tasks.spawn(async move {
                    let served = async {
                        match tls {
                            // 証明書を信用されなかったときは、ここで握手が失敗する。
                            Some(acceptor) => match acceptor.accept(stream).await {
                                Ok(stream) => serve(stream, &state).await,
                                Err(error) => Err(SessionError::Io(error)),
                            },
                            None => serve(stream, &state).await,
                        }
                    };
                    tokio::select! {
                        _ = cancel.cancelled() => {}
                        _ = state.kick.notified() => {}
                        // 相手が切った・壊れたものを送ってきた、はテストの題材なので結果は捨てる。
                        _ = served => {}
                    }
                });
            }
        }
    }
    drop(listener);
    tasks.shutdown().await;
}

/// 記録の中の、自分の接続の番号。接続が終わったら「閉じた」印を付ける。
struct Recording<'a> {
    state: &'a State,
    index: usize,
}

impl Recording<'_> {
    fn with(&self, change: impl FnOnce(&mut Session)) {
        change(&mut self.state.sessions.lock().expect("sessions lock")[self.index]);
    }
}

impl Drop for Recording<'_> {
    fn drop(&mut self) {
        self.with(|session| session.closed = true);
    }
}

async fn serve<S>(mut stream: S, state: &State) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    handshake_server(&mut stream).await?;
    let mut framed = Framed::new(stream, DecoderLimits::default());
    let mut app = String::new();
    let mut recording: Option<Recording<'_>> = None;
    loop {
        while state.stall.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let Some(message) = framed.read_message().await? else {
            return Ok(());
        };
        framed.ack_if_due().await?;
        match message.type_id {
            type_id::COMMAND_AMF0 | type_id::COMMAND_AMF3 => {
                let command = Command::decode(message.type_id, &message.payload)?;
                match command.name.as_str() {
                    "connect" => {
                        app = command
                            .args
                            .first()
                            .and_then(|object| object.get("app"))
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        if state.reject_connect.load(Ordering::SeqCst) {
                            let rejection = Command::new(
                                "_error",
                                command.transaction_id,
                                vec![
                                    Value::Null,
                                    Value::object([
                                        ("level", Value::string("error")),
                                        ("code", Value::string("NetConnection.Connect.Rejected")),
                                    ]),
                                ],
                            );
                            framed.send_command(0, &rejection).await?;
                            return Ok(());
                        }
                        framed
                            .send_control_u32(type_id::WINDOW_ACK_SIZE, 2_500_000)
                            .await?;
                        framed
                            .send(
                                CSID_CONTROL,
                                type_id::SET_PEER_BANDWIDTH,
                                0,
                                0,
                                &message::set_peer_bandwidth(2_500_000, 2),
                            )
                            .await?;
                        let accepted = Command::new(
                            "_result",
                            command.transaction_id,
                            vec![
                                Value::object([("fmsVer", Value::string("FMS/3,0,1,123"))]),
                                Value::object([
                                    ("level", Value::string("status")),
                                    ("code", Value::string("NetConnection.Connect.Success")),
                                ]),
                            ],
                        );
                        framed.send_command(0, &accepted).await?;
                    }
                    "createStream" => {
                        let reply = Command::new(
                            "_result",
                            command.transaction_id,
                            vec![Value::Null, Value::Number(1.0)],
                        );
                        framed.send_command(0, &reply).await?;
                    }
                    "publish" => {
                        let key = command
                            .args
                            .get(1)
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned();
                        let rejected = state.reject_publish.load(Ordering::SeqCst);
                        let (level, code) = if rejected {
                            ("error", "NetStream.Publish.BadName")
                        } else {
                            ("status", "NetStream.Publish.Start")
                        };
                        let status = Command::new(
                            "onStatus",
                            0.0,
                            vec![
                                Value::Null,
                                Value::object([
                                    ("level", Value::string(level)),
                                    ("code", Value::string(code)),
                                    // 本物の配信先には、説明文にキーを書いて返すものがある。
                                    ("description", Value::String(format!("stream {key}"))),
                                ]),
                            ],
                        );
                        framed.send_command(1, &status).await?;
                        if rejected {
                            return Ok(());
                        }
                        let mut sessions = state.sessions.lock().expect("sessions lock");
                        sessions.push(Session {
                            app: app.clone(),
                            key,
                            ..Session::default()
                        });
                        recording = Some(Recording {
                            state,
                            index: sessions.len() - 1,
                        });
                    }
                    "FCUnpublish" | "deleteStream" => {
                        if let Some(recording) = &recording {
                            recording.with(|session| session.ended_cleanly = true);
                        }
                    }
                    _ => {}
                }
            }
            type_id::AUDIO | type_id::VIDEO | type_id::DATA_AMF0 => {
                if let Some(recording) = &recording {
                    recording.with(|session| {
                        session.messages.push(Recorded {
                            type_id: message.type_id,
                            timestamp: message.timestamp,
                            payload: message.payload.clone(),
                        });
                        session.arrived.push(Instant::now());
                    });
                }
            }
            _ => {}
        }
    }
}
