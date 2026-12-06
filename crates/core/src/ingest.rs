//! 入力受付。OBS などからの RTMP を同じPCの中（ループバック）で受ける。
//!
//! 入力は最大2本（横型・縦型）。どちらの入力かは、送られてきたキーで決まる。
//! キーが合わない入力や、すでに使われている入力へのもう1本は、その接続だけ断る。

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Instant, SystemTime};

use bytes::Bytes;
use splitfeed_rtmp::RtmpError;
use splitfeed_rtmp::amf0::Value;
use splitfeed_rtmp::chunk::DecoderLimits;
use splitfeed_rtmp::message::{self, Command, type_id};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{Duration, timeout};
use tokio_util::sync::CancellationToken;

use crate::budget::Payload;
use crate::events::unix_ms;
use crate::fanout::Slot;
use crate::media::{Detail, MediaMessage, MessageKind};
use crate::relay::Ctx;
use crate::session::{
    CSID_CONTROL, Framed, SEND_CHUNK_SIZE, SessionError, WINDOW_ACK_SIZE, handshake_server,
};

/// 挨拶から配信開始の命令までにかけてよい時間。
const SETUP_TIMEOUT: Duration = Duration::from_secs(10);
/// 同時に扱う接続の上限（配信開始前のものを含む）。
const MAX_CONNECTIONS: usize = 16;
/// 配信を終えた送り手が接続を閉じるのを待つ時間。
const UNPUBLISH_CLOSE_WAIT: Duration = Duration::from_secs(1);
/// OBS に知らせる、こちら側のストリーム番号。
const STREAM_ID: u32 = 1;

pub(crate) async fn run(listener: TcpListener, ctx: Arc<Ctx>, cancel: CancellationToken) {
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            Some(finished) = connections.join_next(), if !connections.is_empty() => {
                if let Err(error) = finished {
                    ctx.events.record("input_task_failed", None, None, error.to_string());
                }
            }
            accepted = listener.accept() => match accepted {
                Ok((stream, peer)) => {
                    if !peer.ip().is_loopback() {
                        ctx.events.record("input_refused", None, None, "not a loopback peer");
                    } else if connections.len() >= MAX_CONNECTIONS {
                        ctx.events.record("input_refused", None, None, "too many connections");
                    } else {
                        connections.spawn(connection(stream, Arc::clone(&ctx), cancel.clone()));
                    }
                }
                Err(error) => {
                    ctx.events.record("input_accept_failed", None, None, error.to_string());
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            },
        }
    }
    drop(listener);
    while let Some(finished) = connections.join_next().await {
        if let Err(error) = finished {
            ctx.events
                .record("input_task_failed", None, None, error.to_string());
        }
    }
}

/// 配信開始の命令まで進んだ接続。
struct Candidate {
    framed: Framed<TcpStream>,
    key: String,
}

async fn connection(stream: TcpStream, ctx: Arc<Ctx>, cancel: CancellationToken) {
    let setup = tokio::select! {
        _ = cancel.cancelled() => return,
        result = timeout(SETUP_TIMEOUT, negotiate(stream, &ctx)) => result,
    };
    let Candidate { mut framed, key } = match setup {
        Ok(Ok(Some(candidate))) => candidate,
        Ok(Ok(None)) => return,
        Ok(Err(error)) => {
            ctx.events
                .record("input_setup_failed", None, None, error.to_string());
            return;
        }
        Err(_) => {
            ctx.events
                .record("input_setup_failed", None, None, "timed out");
            return;
        }
    };

    let Some(input) = ctx.input_for_key(&key) else {
        ctx.events.record(
            "input_refused",
            None,
            None,
            "the key does not match any input",
        );
        refuse(&mut framed, &ctx, "The stream key does not match.").await;
        return;
    };
    let slot = ctx.fanout.slot(input);
    if slot.begin_session().is_err() {
        ctx.events.record(
            "input_refused",
            Some(input),
            None,
            "this input is already publishing",
        );
        refuse(&mut framed, &ctx, "This input is already publishing.").await;
        return;
    }
    ctx.events.record("input_started", Some(input), None, "");

    let reason = tokio::select! {
        _ = cancel.cancelled() => "relay_stopped",
        reason = publish(&mut framed, slot, &ctx) => reason,
    };
    ctx.events.record("input_lost", Some(input), None, reason);
    let epoch = slot.input_lost(reason);
    if reason == "publisher_unpublished" {
        // 送り手は、終わりの知らせをいくつか続けて送ってから閉じる。残りを受け取ってから閉じる。
        tokio::select! {
            _ = cancel.cancelled() => {}
            () = framed.close_gracefully(UNPUBLISH_CLOSE_WAIT) => {}
        }
    }
    drop(framed);

    // 同じ入力の入り直しを待つ。そのあいだ、配信先との接続は保つ。
    tokio::select! {
        _ = cancel.cancelled() => {}
        _ = tokio::time::sleep(ctx.config.limits.input_reconnect_grace) => {
            if slot.expire_grace(epoch) {
                ctx.events.record(
                    "input_ended",
                    Some(input),
                    None,
                    "the input did not come back in time",
                );
            }
        }
    }
}

/// 断る理由を OBS に知らせる。接続はこのあと捨てるので、知らせられなくても記録だけ残す。
async fn refuse(framed: &mut Framed<TcpStream>, ctx: &Ctx, description: &str) {
    let status = Command::new(
        "onStatus",
        0.0,
        vec![
            Value::Null,
            Value::object([
                ("level", Value::string("error")),
                ("code", Value::string("NetStream.Publish.BadName")),
                ("description", Value::string(description)),
            ]),
        ],
    );
    match timeout(
        Duration::from_secs(1),
        framed.send_command(STREAM_ID, &status),
    )
    .await
    {
        Ok(Ok(())) => {}
        Ok(Err(error)) => {
            ctx.events
                .record("input_refusal_not_delivered", None, None, error.to_string());
        }
        Err(_) => {
            ctx.events
                .record("input_refusal_not_delivered", None, None, "timed out");
        }
    }
}

fn result(transaction_id: f64, values: Vec<Value>) -> Command {
    Command::new("_result", transaction_id, values)
}

/// 挨拶から配信開始の命令（publish）までを進める。
/// 相手が途中でやめた、またはアプリ名が違って断ったときは `None`。
async fn negotiate(mut stream: TcpStream, ctx: &Ctx) -> Result<Option<Candidate>, SessionError> {
    handshake_server(&mut stream).await?;
    let mut framed = Framed::new(
        stream,
        DecoderLimits {
            max_message_size: ctx.config.limits.max_message_size,
            ..DecoderLimits::default()
        },
    );
    let mut connected = false;
    loop {
        let Some(message) = framed.read_message().await? else {
            return Ok(None);
        };
        framed.ack_if_due().await?;
        if !matches!(
            message.type_id,
            type_id::COMMAND_AMF0 | type_id::COMMAND_AMF3
        ) {
            continue;
        }
        let command = Command::decode(message.type_id, &message.payload)?;
        match (command.name.as_str(), connected) {
            ("connect", false) => {
                let app = command
                    .args
                    .first()
                    .and_then(|object| object.get("app"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if app.trim_end_matches('/') != ctx.config.app_name {
                    ctx.events
                        .record("input_refused", None, None, "the app name does not match");
                    let rejection = Command::new(
                        "_error",
                        command.transaction_id,
                        vec![
                            Value::Null,
                            Value::object([
                                ("level", Value::string("error")),
                                ("code", Value::string("NetConnection.Connect.Rejected")),
                                ("description", Value::string("Unknown application.")),
                            ]),
                        ],
                    );
                    framed.send_command(0, &rejection).await?;
                    return Ok(None);
                }
                framed
                    .send_control_u32(type_id::WINDOW_ACK_SIZE, WINDOW_ACK_SIZE)
                    .await?;
                framed
                    .send(
                        CSID_CONTROL,
                        type_id::SET_PEER_BANDWIDTH,
                        0,
                        0,
                        &message::set_peer_bandwidth(WINDOW_ACK_SIZE, 2),
                    )
                    .await?;
                framed.set_send_chunk_size(SEND_CHUNK_SIZE).await?;
                let accepted = result(
                    command.transaction_id,
                    vec![
                        Value::object([
                            ("fmsVer", Value::string("FMS/3,0,1,123")),
                            ("capabilities", Value::Number(31.0)),
                        ]),
                        Value::object([
                            ("level", Value::string("status")),
                            ("code", Value::string("NetConnection.Connect.Success")),
                            ("description", Value::string("Connection succeeded.")),
                            ("objectEncoding", Value::Number(0.0)),
                        ]),
                    ],
                );
                framed.send_command(0, &accepted).await?;
                connected = true;
            }
            ("releaseStream" | "FCPublish", true) => {
                let reply = result(command.transaction_id, vec![Value::Null, Value::Undefined]);
                framed.send_command(0, &reply).await?;
            }
            ("createStream", true) => {
                let reply = result(
                    command.transaction_id,
                    vec![Value::Null, Value::Number(f64::from(STREAM_ID))],
                );
                framed.send_command(0, &reply).await?;
            }
            ("publish", true) => {
                let key = command
                    .args
                    .get(1)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                framed
                    .send(
                        CSID_CONTROL,
                        type_id::USER_CONTROL,
                        0,
                        0,
                        &message::user_control_stream_begin(STREAM_ID),
                    )
                    .await?;
                return Ok(Some(Candidate { framed, key }));
            }
            ("deleteStream" | "closeStream" | "FCUnpublish", _) => return Ok(None),
            ("connect", true) => {
                return Err(RtmpError::Malformed("command sequence (connect sent twice)").into());
            }
            (_, false) => {
                return Err(RtmpError::Malformed("command sequence (expected connect)").into());
            }
            _ => {}
        }
    }
}

/// 配信中の入力を読み続け、分配へ渡す。終わった理由を返す。
async fn publish(framed: &mut Framed<TcpStream>, slot: &Slot, ctx: &Ctx) -> &'static str {
    let input = slot.id();
    let started = Command::new(
        "onStatus",
        0.0,
        vec![
            Value::Null,
            Value::object([
                ("level", Value::string("status")),
                ("code", Value::string("NetStream.Publish.Start")),
                ("description", Value::string("Publishing.")),
            ]),
        ],
    );
    if let Err(error) = framed.send_command(STREAM_ID, &started).await {
        ctx.events
            .record("input_io_error", Some(input), None, error.to_string());
        return "input_io_error";
    }

    loop {
        let message = match framed.read_message().await {
            Ok(Some(message)) => message,
            Ok(None) => return "publisher_closed",
            Err(SessionError::Io(error)) => {
                ctx.events
                    .record("input_io_error", Some(input), None, error.to_string());
                return "input_io_error";
            }
            Err(SessionError::Protocol(error)) => {
                let (code, reason) = match error {
                    RtmpError::MessageTooLarge { .. } => {
                        ("input_message_too_large", "message_too_large")
                    }
                    _ => ("input_malformed", "malformed_input"),
                };
                ctx.events.record(
                    code,
                    Some(input),
                    None,
                    format!("{error} (after {} bytes)", framed.received_bytes()),
                );
                return reason;
            }
        };
        if let Err(error) = framed.ack_if_due().await {
            ctx.events
                .record("input_io_error", Some(input), None, error.to_string());
            return "input_io_error";
        }

        let (kind, detail) = match message.type_id {
            type_id::VIDEO => match message::inspect_video(&message.payload) {
                Some(info) => (MessageKind::Video, Detail::Video(info)),
                None => {
                    slot.counters
                        .ignored_messages
                        .fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            },
            type_id::AUDIO => match message::inspect_audio(&message.payload) {
                Some(info) => (MessageKind::Audio, Detail::Audio(info)),
                None => {
                    slot.counters
                        .ignored_messages
                        .fetch_add(1, Ordering::Relaxed);
                    continue;
                }
            },
            type_id::DATA_AMF0 => (
                MessageKind::Metadata,
                Detail::Metadata {
                    describes_stream: message::is_metadata(&message.payload),
                },
            ),
            type_id::COMMAND_AMF0 | type_id::COMMAND_AMF3 => {
                match Command::decode(message.type_id, &message.payload) {
                    Ok(command)
                        if matches!(
                            command.name.as_str(),
                            "FCUnpublish" | "deleteStream" | "closeStream"
                        ) =>
                    {
                        return "publisher_unpublished";
                    }
                    Ok(_) => continue,
                    Err(error) => {
                        ctx.events.record(
                            "input_malformed",
                            Some(input),
                            None,
                            format!("{error} (after {} bytes)", framed.received_bytes()),
                        );
                        return "malformed_input";
                    }
                }
            }
            _ => {
                // 中継しない種別（共有オブジェクト、まとめ送りなど）。
                slot.counters
                    .ignored_messages
                    .fetch_add(1, Ordering::Relaxed);
                continue;
            }
        };

        let len = message.payload.len() as u64;
        let Some(payload) = charge(ctx, message.payload).await else {
            ctx.events.record(
                "global_memory_budget_exhausted",
                Some(input),
                None,
                "ended the input instead of exceeding the memory budget",
            );
            return "global_memory_budget_exhausted";
        };
        let seq = slot.counters.messages.fetch_add(1, Ordering::Relaxed);
        slot.counters
            .received_bytes
            .fetch_add(len, Ordering::Relaxed);
        slot.counters
            .last_message_unix_ms
            .store(unix_ms(SystemTime::now()), Ordering::Relaxed);
        let (is_keyframe, is_sequence_header) = match detail {
            Detail::Video(info) => (info.is_keyframe, info.is_sequence_header),
            Detail::Audio(info) => (false, info.is_sequence_header),
            Detail::Metadata { .. } => (false, false),
        };
        slot.publish(
            Arc::new(MediaMessage {
                kind,
                seq,
                timestamp_ms: message.timestamp,
                arrived_at: Instant::now(),
                is_keyframe,
                is_sequence_header,
                payload,
            }),
            detail,
        );
    }
}

/// 全体のメモリ予算に数える。収まらなければ、滞留がいちばん長い配信先から切って空ける。
/// それでも空かなければ、送信中の分が手放されるのを書き込みの待ち時間だけ待つ。
/// 待っているあいだは入力を読まない（OBS 側へ「待って」が伝わる）。
async fn charge(ctx: &Ctx, mut bytes: Bytes) -> Option<Payload> {
    loop {
        match ctx.budget.try_charge(bytes) {
            Ok(payload) => return Some(payload),
            Err(returned) => bytes = returned,
        }
        match ctx.fanout.shed_oldest(Instant::now()) {
            Some(destination) => ctx.events.record(
                "destination_shed_for_budget",
                None,
                Some(&destination),
                "dropped the longest-waiting queue to free memory",
            ),
            None => break,
        }
    }
    let deadline = tokio::time::Instant::now() + ctx.config.limits.write_timeout;
    ctx.budget.charge_until(bytes, deadline).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{InputConfig, InputId, Limits, RelayConfig, Secret};

    fn ctx(budget: u64) -> Ctx {
        Ctx::new(RelayConfig {
            ingest_addr: "127.0.0.1:1935".parse().unwrap(),
            app_name: "live".into(),
            inputs: vec![InputConfig {
                id: InputId::Landscape,
                key: Secret::new("k"),
            }],
            limits: Limits {
                global_budget_bytes: budget,
                queue_max_bytes: budget,
                max_message_size: budget as u32,
                write_timeout: Duration::from_secs(1),
                ..Limits::default()
            },
            tls: crate::tls::client_config(rustls::RootCertStore::empty()),
            disk: std::sync::Arc::new(crate::record::UnknownDisk),
        })
    }

    /// 空けられるものが何もなく、待っても空かないなら、上限を超えずにあきらめる。
    #[tokio::test]
    async fn gives_up_instead_of_exceeding_the_budget() {
        let ctx = ctx(1000);
        let held = ctx.budget.try_charge(Bytes::from(vec![0u8; 900])).unwrap();
        let started = Instant::now();
        assert!(charge(&ctx, Bytes::from(vec![0u8; 200])).await.is_none());
        assert!(started.elapsed() >= Duration::from_secs(1));
        assert_eq!(ctx.budget.used(), 900);
        drop(held);
    }

    /// 送信中の分が手放されたら、続けられる。
    #[tokio::test]
    async fn continues_once_memory_is_released() {
        let ctx = Arc::new(ctx(1000));
        let held = ctx.budget.try_charge(Bytes::from(vec![0u8; 900])).unwrap();
        let waiting = {
            let ctx = Arc::clone(&ctx);
            tokio::spawn(async move { charge(&ctx, Bytes::from(vec![0u8; 200])).await.is_some() })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(held);
        assert!(waiting.await.unwrap());
    }
}
