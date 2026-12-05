//! RTMP の通信。[`splitfeed_rtmp`] の解析を、実際の接続（TCP または TLS）につなぐ。
//!
//! 入力受付（OBS から受ける側）と送信係（配信先へ送る側）の両方がこれを使う。

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use splitfeed_rtmp::RtmpError;
use splitfeed_rtmp::chunk::{ChunkDecoder, ChunkEncoder, DecoderLimits, RawMessage};
use splitfeed_rtmp::handshake;
use splitfeed_rtmp::message::{Command, type_id};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

/// 制御メッセージ用のチャンクストリーム番号。
pub const CSID_CONTROL: u32 = 2;
/// 命令用。
pub const CSID_COMMAND: u32 = 3;
/// 音声用。
pub const CSID_AUDIO: u32 = 4;
/// データメッセージ用。
pub const CSID_DATA: u32 = 5;
/// 映像用。
pub const CSID_VIDEO: u32 = 6;

/// こちらから送るときのチャンクの大きさ。
pub const SEND_CHUNK_SIZE: u32 = 4096;
/// 相手に求める「確認応答の間隔」。
pub const WINDOW_ACK_SIZE: u32 = 2_500_000;

const READ_BUFFER: usize = 64 * 1024;

#[derive(Debug, Error)]
pub enum SessionError {
    #[error("i/o error: {0}")]
    Io(#[from] io::Error),
    #[error("protocol error: {0}")]
    Protocol(#[from] RtmpError),
}

/// 配信先への接続。素の TCP か、TLS で包んだもの。
pub enum Transport {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for Transport {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Transport::Plain(stream) => Pin::new(stream).poll_read(cx, buf),
            Transport::Tls(stream) => Pin::new(stream.as_mut()).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Transport {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Transport::Plain(stream) => Pin::new(stream).poll_write(cx, buf),
            Transport::Tls(stream) => Pin::new(stream.as_mut()).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Transport::Plain(stream) => Pin::new(stream).poll_flush(cx),
            Transport::Tls(stream) => Pin::new(stream.as_mut()).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Transport::Plain(stream) => Pin::new(stream).poll_shutdown(cx),
            Transport::Tls(stream) => Pin::new(stream.as_mut()).poll_shutdown(cx),
        }
    }
}

fn random_block() -> [u8; handshake::RANDOM_SIZE] {
    let mut random = [0u8; handshake::RANDOM_SIZE];
    rand::fill(&mut random[..]);
    random
}

/// 受ける側の挨拶。
pub async fn handshake_server<S>(io: &mut S) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut hello = [0u8; handshake::HELLO_SIZE];
    io.read_exact(&mut hello).await?;
    let peer = handshake::peer_block(&hello)?;
    io.write_all(&handshake::hello(0, &random_block())).await?;
    io.write_all(peer).await?;
    io.flush().await?;
    let mut echo = [0u8; handshake::BLOCK_SIZE];
    io.read_exact(&mut echo).await?;
    Ok(())
}

/// つなぐ側の挨拶。
pub async fn handshake_client<S>(io: &mut S) -> Result<(), SessionError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    io.write_all(&handshake::hello(0, &random_block())).await?;
    io.flush().await?;
    let mut hello = [0u8; handshake::HELLO_SIZE];
    io.read_exact(&mut hello).await?;
    let peer = *handshake::peer_block(&hello)?;
    let mut echo = [0u8; handshake::BLOCK_SIZE];
    io.read_exact(&mut echo).await?;
    io.write_all(&peer).await?;
    io.flush().await?;
    Ok(())
}

/// 挨拶が済んだ接続の上で、メッセージを読み書きする。
pub struct Framed<S> {
    io: S,
    decoder: ChunkDecoder,
    encoder: ChunkEncoder,
    read_buf: Vec<u8>,
    write_buf: Vec<u8>,
    /// 相手が求めている確認応答の間隔。
    ack_window: u32,
    received: u64,
    acked: u64,
}

impl<S> Framed<S>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    pub fn new(io: S, limits: DecoderLimits) -> Self {
        Self {
            io,
            decoder: ChunkDecoder::new(limits),
            encoder: ChunkEncoder::new(),
            read_buf: vec![0u8; READ_BUFFER],
            write_buf: Vec::with_capacity(READ_BUFFER),
            ack_window: WINDOW_ACK_SIZE,
            received: 0,
            acked: 0,
        }
    }

    /// これまでに受け取ったバイト数（挨拶を除く）。
    pub fn received_bytes(&self) -> u64 {
        self.received
    }

    /// 次のメッセージを読む。相手が接続を閉じたら `None`。
    ///
    /// チャンクの大きさの変更・中断・確認応答の間隔は、ここで処理して呼び出し側には返さない。
    /// 途中で取りやめても（`select!` で別の枝が先に進んでも）受け取ったバイトは失われない。
    pub async fn read_message(&mut self) -> Result<Option<RawMessage>, SessionError> {
        loop {
            while let Some(message) = self.decoder.next_message()? {
                match message.type_id {
                    type_id::SET_CHUNK_SIZE => {
                        let size = splitfeed_rtmp::message::decode_u32(&message.payload)?;
                        self.decoder.set_chunk_size(size)?;
                    }
                    type_id::ABORT => {
                        let csid = splitfeed_rtmp::message::decode_u32(&message.payload)?;
                        self.decoder.abort(csid);
                    }
                    type_id::WINDOW_ACK_SIZE => {
                        let window = splitfeed_rtmp::message::decode_u32(&message.payload)?;
                        if window > 0 {
                            self.ack_window = window;
                        }
                    }
                    type_id::ACKNOWLEDGEMENT => {}
                    _ => return Ok(Some(message)),
                }
            }
            let n = self.io.read(&mut self.read_buf).await?;
            if n == 0 {
                return Ok(None);
            }
            self.received += n as u64;
            self.decoder.push(&self.read_buf[..n]);
        }
    }

    /// 受け取った量が相手の求める間隔に達していたら、確認応答を送る。
    pub async fn ack_if_due(&mut self) -> io::Result<()> {
        if self.received - self.acked < u64::from(self.ack_window) {
            return Ok(());
        }
        self.acked = self.received;
        // 通し番号は 32 ビットで一周する。
        let sequence = (self.received as u32).to_be_bytes();
        self.send(CSID_CONTROL, type_id::ACKNOWLEDGEMENT, 0, 0, &sequence)
            .await
    }

    /// メッセージを1つ送る。
    pub async fn send(
        &mut self,
        chunk_stream_id: u32,
        message_type: u8,
        stream_id: u32,
        timestamp: u32,
        payload: &[u8],
    ) -> io::Result<()> {
        self.write_buf.clear();
        self.encoder.encode(
            &mut self.write_buf,
            chunk_stream_id,
            message_type,
            stream_id,
            timestamp,
            payload,
        );
        self.io.write_all(&self.write_buf).await?;
        self.io.flush().await
    }

    pub async fn send_command(&mut self, stream_id: u32, command: &Command) -> io::Result<()> {
        self.send(
            CSID_COMMAND,
            type_id::COMMAND_AMF0,
            stream_id,
            0,
            &command.encode(),
        )
        .await
    }

    /// 4バイトの数値1つだけの制御メッセージを送る。
    pub async fn send_control_u32(&mut self, message_type: u8, value: u32) -> io::Result<()> {
        self.send(CSID_CONTROL, message_type, 0, 0, &value.to_be_bytes())
            .await
    }

    /// こちらから送るチャンクの大きさを変え、相手に知らせる。
    pub async fn set_send_chunk_size(&mut self, size: u32) -> Result<(), SessionError> {
        self.send_control_u32(type_id::SET_CHUNK_SIZE, size).await?;
        self.encoder.set_chunk_size(size)?;
        Ok(())
    }

    /// 書き込み側を閉じる。
    pub async fn shutdown(&mut self) -> io::Result<()> {
        self.io.shutdown().await
    }

    /// 行儀よく閉じる：書き込み側を閉じ、相手が閉じるまで（長くても `limit`）届いたものを読み捨てる。
    ///
    /// 読んでいないデータを残したまま接続を手放すと、OS はそれを「切断（リセット）」として相手に
    /// 伝えることがある。配信を終えた送り手が、終わりの挨拶の途中でエラーを見ることになる。
    pub async fn close_gracefully(&mut self, limit: std::time::Duration) {
        let drain = async {
            if self.io.shutdown().await.is_err() {
                return;
            }
            // 相手が閉じる（0バイト）か、読めなくなるまで。中身は使わない。
            while matches!(self.io.read(&mut self.read_buf).await, Ok(count) if count > 0) {}
        };
        // 時間内に相手が閉じなくても、待ち続けない。
        let _ = tokio::time::timeout(limit, drain).await;
    }
}
