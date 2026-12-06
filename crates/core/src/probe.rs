//! 配信先につながるかどうかの下見。
//!
//! 名前を引く → つなぐ → 暗号の取り決め（rtmps のとき。証明書の検証は必須）→ RTMP の挨拶、
//! までを行って切る。キーは送らない。配信も始めない。

use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::io::AsyncWriteExt;
use tokio::time::{Instant, timeout_at};

use crate::model::{ReasonCode, Scheme};
use crate::session::handshake_client;
use crate::worker::open_transport;

/// 下見の結果。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Probe {
    /// 挨拶まで済んだら `None`。止まったら、その理由。
    pub failure: Option<ReasonCode>,
    /// かかった時間。
    pub elapsed_ms: u64,
}

/// 下見をする。長くても `limit` で打ち切る。
pub async fn probe(
    tls: &Arc<rustls::ClientConfig>,
    scheme: Scheme,
    host: &str,
    port: u16,
    limit: Duration,
) -> Probe {
    let started = Instant::now();
    let deadline = started + limit;
    let failure = match open_transport(tls, scheme, host, port, deadline).await {
        Err(failure) => Some(failure.code),
        Ok(mut transport) => match timeout_at(deadline, handshake_client(&mut transport)).await {
            Ok(Ok(())) => {
                // 行儀よく閉じる。閉じられなくても、下見の結果は変わらない。
                let _ = timeout_at(deadline, transport.shutdown()).await;
                None
            }
            Ok(Err(error)) => Some(crate::worker::Failure::from(error).code),
            Err(_) => Some(ReasonCode::SetupTimeout),
        },
    };
    Probe {
        failure,
        elapsed_ms: started.elapsed().as_millis() as u64,
    }
}
