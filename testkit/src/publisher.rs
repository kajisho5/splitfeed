//! 作り物の送り手。OBS の代わりに入力へつなぎ、決まった中身の映像・音声を送る。
//!
//! 中継は映像・音声の中身を読まないので、中身は本物の符号化データでなくてよい。
//! 先頭の数バイト（種別・キーフレームの印）だけ本物と同じ形にしてある。

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use bytes::Bytes;
use splitfeed_core::session::{
    CSID_AUDIO, CSID_DATA, CSID_VIDEO, Framed, SessionError, handshake_client,
};
use splitfeed_rtmp::amf0::{self, Value};
use splitfeed_rtmp::chunk::DecoderLimits;
use splitfeed_rtmp::message::{Command, type_id};
use tokio::net::TcpStream;

use crate::Recorded;

#[derive(Debug)]
pub enum PublishError {
    /// 断られた。相手が返した状態の名前。
    Refused(String),
    Session(SessionError),
    /// 返事の途中で接続が閉じた。
    Closed,
}

impl From<SessionError> for PublishError {
    fn from(error: SessionError) -> Self {
        PublishError::Session(error)
    }
}

impl From<std::io::Error> for PublishError {
    fn from(error: std::io::Error) -> Self {
        PublishError::Session(SessionError::Io(error))
    }
}

pub struct Publisher {
    framed: Framed<TcpStream>,
    stream_id: u32,
    /// 送ったメッセージの控え（送った順）。
    pub sent: Vec<Recorded>,
    /// 各メッセージを送り終えた時刻。
    pub sent_at: Vec<Instant>,
    counter: u64,
}

impl Publisher {
    /// つないで、配信開始まで進める。
    pub async fn connect(addr: SocketAddr, app: &str, key: &str) -> Result<Self, PublishError> {
        let mut stream = TcpStream::connect(addr).await?;
        handshake_client(&mut stream).await?;
        let mut framed = Framed::new(stream, DecoderLimits::default());
        framed.set_send_chunk_size(4096).await?;

        let connect = Command::new(
            "connect",
            1.0,
            vec![Value::object([
                ("app", Value::string(app)),
                ("type", Value::string("nonprivate")),
                ("tcUrl", Value::String(format!("rtmp://{addr}/{app}"))),
            ])],
        );
        framed.send_command(0, &connect).await?;
        expect_result(&mut framed, 1.0).await?;

        for (name, id) in [("releaseStream", 2.0), ("FCPublish", 3.0)] {
            let command = Command::new(name, id, vec![Value::Null, Value::string(key)]);
            framed.send_command(0, &command).await?;
        }
        framed
            .send_command(0, &Command::new("createStream", 4.0, vec![Value::Null]))
            .await?;
        let created = expect_result(&mut framed, 4.0).await?;
        let stream_id = created
            .args
            .iter()
            .find_map(Value::as_f64)
            .expect("createStream returns a stream id") as u32;

        let publish = Command::new(
            "publish",
            5.0,
            vec![Value::Null, Value::string(key), Value::string("live")],
        );
        framed.send_command(stream_id, &publish).await?;
        loop {
            let command = next_command(&mut framed).await?;
            if command.name != "onStatus" {
                continue;
            }
            let code = command.status_code().unwrap_or_default().to_owned();
            if code == "NetStream.Publish.Start" {
                break;
            }
            return Err(PublishError::Refused(code));
        }
        Ok(Self {
            framed,
            stream_id,
            sent: Vec::new(),
            sent_at: Vec::new(),
            counter: 0,
        })
    }

    /// 好きな中身のメッセージを1つ送る。
    pub async fn send(
        &mut self,
        message_type: u8,
        timestamp: u32,
        payload: Vec<u8>,
    ) -> std::io::Result<()> {
        let chunk_stream = match message_type {
            type_id::VIDEO => CSID_VIDEO,
            type_id::AUDIO => CSID_AUDIO,
            _ => CSID_DATA,
        };
        self.framed
            .send(
                chunk_stream,
                message_type,
                self.stream_id,
                timestamp,
                &payload,
            )
            .await?;
        self.sent.push(Recorded {
            type_id: message_type,
            timestamp,
            payload: Bytes::from(payload),
        });
        self.sent_at.push(Instant::now());
        Ok(())
    }

    fn filler(&mut self, head: &[u8], size: usize) -> Vec<u8> {
        self.counter += 1;
        let mut state = self.counter.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        let mut payload = Vec::with_capacity(head.len() + size);
        payload.extend_from_slice(head);
        payload.extend((0..size).map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as u8
        }));
        payload
    }

    /// ストリームの説明（onMetaData）。
    pub async fn metadata(&mut self) -> std::io::Result<()> {
        let mut payload = Vec::new();
        amf0::encode(&Value::string("@setDataFrame"), &mut payload);
        amf0::encode(&Value::string("onMetaData"), &mut payload);
        amf0::encode(
            &Value::EcmaArray(vec![
                ("width".into(), Value::Number(1920.0)),
                ("height".into(), Value::Number(1080.0)),
                ("framerate".into(), Value::Number(30.0)),
                ("videodatarate".into(), Value::Number(6000.0)),
            ]),
            &mut payload,
        );
        self.send(type_id::DATA_AMF0, 0, payload).await
    }

    /// H.264 の設定（シーケンスヘッダー）。
    pub async fn video_header(&mut self, timestamp: u32) -> std::io::Result<()> {
        let payload = self.filler(&[0x17, 0x00, 0, 0, 0], 40);
        self.send(type_id::VIDEO, timestamp, payload).await
    }

    /// AAC の設定（シーケンスヘッダー）。
    pub async fn audio_header(&mut self, timestamp: u32) -> std::io::Result<()> {
        self.send(type_id::AUDIO, timestamp, vec![0xaf, 0x00, 0x12, 0x10])
            .await
    }

    /// H.264 の絵1枚。
    pub async fn video(
        &mut self,
        timestamp: u32,
        keyframe: bool,
        size: usize,
    ) -> std::io::Result<()> {
        let first = if keyframe { 0x17 } else { 0x27 };
        let payload = self.filler(&[first, 0x01, 0, 0, 0], size);
        self.send(type_id::VIDEO, timestamp, payload).await
    }

    /// Enhanced RTMP の書き方の HEVC の絵1枚（キーフレームの見分けを確認できていない方式）。
    pub async fn hevc_video(
        &mut self,
        timestamp: u32,
        keyframe: bool,
        size: usize,
    ) -> std::io::Result<()> {
        let first = if keyframe { 0x91 } else { 0xa1 };
        let payload = self.filler(&[first, b'h', b'v', b'c', b'1'], size);
        self.send(type_id::VIDEO, timestamp, payload).await
    }

    /// AAC の音声1つ。
    pub async fn audio(&mut self, timestamp: u32, size: usize) -> std::io::Result<()> {
        let payload = self.filler(&[0xaf, 0x01], size);
        self.send(type_id::AUDIO, timestamp, payload).await
    }

    /// 説明と設定を送る（ストリームの先頭）。
    pub async fn preamble(&mut self) -> std::io::Result<()> {
        self.metadata().await?;
        self.video_header(0).await?;
        self.audio_header(0).await
    }

    /// 絵と音声を交互に送る。`first_frame` 番目から `frames` 枚。
    /// `gop` 枚ごとにキーフレーム。`pace` があれば1枚ごとに待つ。
    pub async fn frames(
        &mut self,
        first_frame: u32,
        frames: u32,
        gop: u32,
        video_size: usize,
        pace: Option<Duration>,
    ) -> std::io::Result<()> {
        for frame in first_frame..first_frame + frames {
            let timestamp = frame * 33;
            self.video(timestamp, frame % gop == 0, video_size).await?;
            self.audio(timestamp, 200).await?;
            if let Some(pace) = pace {
                tokio::time::sleep(pace).await;
            }
        }
        Ok(())
    }

    /// 配信の終了を知らせて閉じる。
    pub async fn unpublish(mut self) -> std::io::Result<Vec<Recorded>> {
        let command = Command::new(
            "deleteStream",
            6.0,
            vec![Value::Null, Value::Number(f64::from(self.stream_id))],
        );
        self.framed.send_command(0, &command).await?;
        self.framed.shutdown().await?;
        Ok(self.sent)
    }
}

impl Publisher {
    /// ffmpeg や OBS のように終わる：`FCUnpublish`、少し置いて `deleteStream`、`closeStream` を送り、
    /// 相手が閉じるのを待つ。相手が行儀よく閉じれば `Ok`、切断（リセット）されたら `Err`。
    pub async fn unpublish_in_steps(mut self, pause: std::time::Duration) -> std::io::Result<()> {
        let first = Command::new(
            "FCUnpublish",
            5.0,
            vec![Value::Null, Value::String("stream".to_owned())],
        );
        self.framed.send_command(0, &first).await?;
        tokio::time::sleep(pause).await;
        let second = Command::new(
            "deleteStream",
            6.0,
            vec![Value::Null, Value::Number(f64::from(self.stream_id))],
        );
        self.framed.send_command(0, &second).await?;
        // 切断（リセット）は、2つ目の知らせが相手に届いたあとで返ってくる。OS によっては、
        // 読むだけでは気づけない（Linux は「閉じられた」としか返さない）ので、もう1つ送って確かめる。
        tokio::time::sleep(pause).await;
        let third = Command::new("closeStream", 0.0, vec![Value::Null]);
        self.framed.send_command(self.stream_id, &third).await?;
        loop {
            match self.framed.read_message().await {
                Ok(Some(_)) => {}
                Ok(None) => return Ok(()),
                Err(error) => return Err(std::io::Error::other(error.to_string())),
            }
        }
    }
}

async fn next_command(framed: &mut Framed<TcpStream>) -> Result<Command, PublishError> {
    loop {
        let Some(message) = framed.read_message().await? else {
            return Err(PublishError::Closed);
        };
        if matches!(
            message.type_id,
            type_id::COMMAND_AMF0 | type_id::COMMAND_AMF3
        ) {
            return Ok(
                Command::decode(message.type_id, &message.payload).map_err(SessionError::from)?
            );
        }
    }
}

async fn expect_result(framed: &mut Framed<TcpStream>, id: f64) -> Result<Command, PublishError> {
    loop {
        let command = next_command(framed).await?;
        if command.transaction_id != id {
            continue;
        }
        match command.name.as_str() {
            "_result" => return Ok(command),
            "_error" => {
                return Err(PublishError::Refused(
                    command.status_code().unwrap_or_default().to_owned(),
                ));
            }
            _ => {}
        }
    }
}
