//! Real-time gateway connection: identify as the desktop client, heartbeat,
//! resume after drops, and hand dispatch events to the app.

use crate::identity::SuperProperties;
use flate2::{Decompress, FlushDecompress, Status as ZStatus};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::Message as WsMessage;

pub const GATEWAY_URL: &str = "wss://gateway.discord.gg/?encoding=json&v=9&compress=zlib-stream";

/// Capability flags the official client sends (lazy user notes, versioned
/// read states, dedupe of user objects, etc.).
pub const CAPABILITIES: u64 = 161_789;

pub mod op {
    pub const DISPATCH: u8 = 0;
    pub const HEARTBEAT: u8 = 1;
    pub const IDENTIFY: u8 = 2;
    pub const PRESENCE_UPDATE: u8 = 3;
    pub const VOICE_STATE_UPDATE: u8 = 4;
    pub const RESUME: u8 = 6;
    pub const RECONNECT: u8 = 7;
    pub const REQUEST_GUILD_MEMBERS: u8 = 8;
    pub const INVALID_SESSION: u8 = 9;
    pub const HELLO: u8 = 10;
    pub const HEARTBEAT_ACK: u8 = 11;
    pub const GUILD_SUBSCRIPTIONS: u8 = 14;
    pub const STREAM_CREATE: u8 = 18;
    pub const STREAM_DELETE: u8 = 19;
    pub const STREAM_WATCH: u8 = 20;
    pub const STREAM_SET_PAUSED: u8 = 22;
}

/// Accumulates zlib-stream frames and inflates each complete message.
pub struct ZlibStream {
    buf: Vec<u8>,
    inflater: Decompress,
    out: Vec<u8>,
}

impl Default for ZlibStream {
    fn default() -> Self {
        Self { buf: Vec::new(), inflater: Decompress::new(true), out: Vec::with_capacity(64 * 1024) }
    }
}

impl ZlibStream {
    const SUFFIX: [u8; 4] = [0x00, 0x00, 0xff, 0xff];

    /// Feed a binary frame. Returns the decoded JSON text once a full message arrived.
    pub fn push(&mut self, data: &[u8]) -> Result<Option<String>, String> {
        self.buf.extend_from_slice(data);
        if self.buf.len() < 4 || self.buf[self.buf.len() - 4..] != Self::SUFFIX {
            return Ok(None);
        }
        self.out.clear();
        let mut input = &self.buf[..];
        let mut chunk = [0u8; 32 * 1024];
        loop {
            let before_in = self.inflater.total_in();
            let before_out = self.inflater.total_out();
            let st = self
                .inflater
                .decompress(input, &mut chunk, FlushDecompress::Sync)
                .map_err(|e| e.to_string())?;
            let used = (self.inflater.total_in() - before_in) as usize;
            let made = (self.inflater.total_out() - before_out) as usize;
            self.out.extend_from_slice(&chunk[..made]);
            input = &input[used..];
            if input.is_empty() && made < chunk.len() {
                break;
            }
            if st == ZStatus::StreamEnd || (used == 0 && made == 0) {
                break;
            }
        }
        self.buf.clear();
        String::from_utf8(std::mem::take(&mut self.out)).map(Some).map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone)]
pub enum GatewayEvent {
    /// A dispatch (op 0) event, e.g. `MESSAGE_CREATE`.
    Dispatch { name: String, data: Value },
    /// Connection lost; the client is reconnecting.
    Reconnecting,
    /// Token rejected or other unrecoverable close. The client has stopped.
    Fatal { code: u16, reason: String },
}

#[derive(Debug, Clone)]
pub enum GatewayCommand {
    Raw(Value),
    VoiceState { guild_id: Option<String>, channel_id: Option<String>, self_mute: bool, self_deaf: bool, self_video: bool },
    Presence { status: String },
    Close,
}

/// Cheap handle used to send commands to the running gateway task.
#[derive(Clone)]
pub struct GatewayHandle {
    tx: mpsc::UnboundedSender<GatewayCommand>,
}

impl GatewayHandle {
    pub fn send(&self, cmd: GatewayCommand) {
        let _ = self.tx.send(cmd);
    }
    pub fn voice_state(&self, guild: Option<String>, channel: Option<String>, mute: bool, deaf: bool) {
        self.send(GatewayCommand::VoiceState { guild_id: guild, channel_id: channel, self_mute: mute, self_deaf: deaf, self_video: false });
    }
    /// Set online status and an optional custom status line.
    pub fn set_presence(&self, status: &str, custom: Option<&str>) {
        let activities = match custom.filter(|c| !c.trim().is_empty()) {
            Some(text) => json!([{ "type": 4, "name": "Custom Status", "state": text }]),
            None => json!([]),
        };
        self.send(GatewayCommand::Raw(json!({
            "op": op::PRESENCE_UPDATE,
            "d": { "status": status, "since": 0, "activities": activities, "afk": false }
        })));
    }

    /// Subscribe to a server's member list for `channel` (rows 0–99).
    pub fn subscribe_members(&self, guild: &str, channel: &str) {
        let mut channels = serde_json::Map::new();
        channels.insert(channel.to_string(), json!([[0, 99]]));
        self.send(GatewayCommand::Raw(json!({
            "op": op::GUILD_SUBSCRIPTIONS,
            "d": { "guild_id": guild, "typing": true, "activities": true, "threads": true, "channels": channels }
        })));
    }
    pub fn close(&self) {
        self.send(GatewayCommand::Close);
    }
}

fn is_fatal(code: u16) -> bool {
    matches!(code, 4004 | 4010 | 4011 | 4012 | 4013 | 4014)
}

fn can_resume(code: u16) -> bool {
    !matches!(code, 1000 | 4007 | 4009) && !is_fatal(code)
}

#[derive(Default)]
struct Session {
    id: Option<String>,
    seq: Option<u64>,
    resume_url: Option<String>,
}

/// Start the gateway. Events stream out of the returned receiver until `Fatal`
/// or until [`GatewayHandle::close`] is called.
pub fn connect(token: String, props: SuperProperties) -> (GatewayHandle, mpsc::UnboundedReceiver<GatewayEvent>) {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
    let (ev_tx, ev_rx) = mpsc::unbounded_channel();
    tokio::spawn(run(token, props, cmd_rx, ev_tx));
    (GatewayHandle { tx: cmd_tx }, ev_rx)
}

async fn run(
    token: String,
    props: SuperProperties,
    mut cmds: mpsc::UnboundedReceiver<GatewayCommand>,
    events: mpsc::UnboundedSender<GatewayEvent>,
) {
    let mut session = Session::default();
    let mut backoff = Duration::from_secs(1);
    loop {
        match connection(&token, &props, &mut session, &mut cmds, &events).await {
            Ended::Closed => return,
            Ended::Fatal(code, reason) => {
                let _ = events.send(GatewayEvent::Fatal { code, reason });
                return;
            }
            Ended::Drop { resumable } => {
                if !resumable {
                    session = Session::default();
                }
                let _ = events.send(GatewayEvent::Reconnecting);
                tokio::time::sleep(backoff).await;
                backoff = (backoff * 2).min(Duration::from_secs(30));
            }
        }
        if events.is_closed() {
            return;
        }
    }
}

enum Ended {
    Closed,
    Fatal(u16, String),
    Drop { resumable: bool },
}

async fn connection(
    token: &str,
    props: &SuperProperties,
    session: &mut Session,
    cmds: &mut mpsc::UnboundedReceiver<GatewayCommand>,
    events: &mpsc::UnboundedSender<GatewayEvent>,
) -> Ended {
    let url = match &session.resume_url {
        Some(u) if session.id.is_some() => format!("{u}/?encoding=json&v=9&compress=zlib-stream"),
        _ => GATEWAY_URL.to_string(),
    };
    let (ws, _) = match tokio_tungstenite::connect_async(&url).await {
        Ok(x) => x,
        Err(e) => {
            tracing::warn!("gateway connect failed: {e}");
            return Ended::Drop { resumable: true };
        }
    };
    let (mut sink, mut stream) = ws.split();
    let mut z = ZlibStream::default();
    let mut heartbeat = tokio::time::interval(Duration::from_secs(3600));
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut acked = true;
    let mut hello = false;

    loop {
        tokio::select! {
            msg = stream.next() => {
                let text = match msg {
                    Some(Ok(WsMessage::Binary(b))) => match z.push(&b) {
                        Ok(Some(t)) => t,
                        Ok(None) => continue,
                        Err(e) => { tracing::warn!("inflate: {e}"); return Ended::Drop { resumable: false }; }
                    },
                    Some(Ok(WsMessage::Text(t))) => t.to_string(),
                    Some(Ok(WsMessage::Close(frame))) => {
                        let (code, reason) = frame.map(|f| (u16::from(f.code), f.reason.to_string())).unwrap_or((1006, String::new()));
                        if is_fatal(code) { return Ended::Fatal(code, reason); }
                        return Ended::Drop { resumable: can_resume(code) };
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => { tracing::warn!("gateway read: {e}"); return Ended::Drop { resumable: true }; }
                    None => return Ended::Drop { resumable: true },
                };
                let v: Value = match serde_json::from_str(&text) { Ok(v) => v, Err(_) => continue };
                if let Some(s) = v["s"].as_u64() { session.seq = Some(s); }
                match v["op"].as_u64().unwrap_or(255) as u8 {
                    op::HELLO => {
                        let ms = v["d"]["heartbeat_interval"].as_u64().unwrap_or(41_250);
                        // First beat at a random point in the interval, as the docs ask.
                        let jitter = Duration::from_millis((ms as f64 * rand::random::<f64>()) as u64);
                        heartbeat = tokio::time::interval_at(tokio::time::Instant::now() + jitter, Duration::from_millis(ms));
                        hello = true;
                        let first = match (&session.id, session.seq) {
                            (Some(id), Some(seq)) => json!({ "op": op::RESUME, "d": { "token": token, "session_id": id, "seq": seq } }),
                            _ => identify(token, props),
                        };
                        if sink.send(WsMessage::Text(first.to_string().into())).await.is_err() {
                            return Ended::Drop { resumable: true };
                        }
                    }
                    op::HEARTBEAT => {
                        let _ = sink.send(WsMessage::Text(json!({ "op": op::HEARTBEAT, "d": session.seq }).to_string().into())).await;
                    }
                    op::HEARTBEAT_ACK => acked = true,
                    op::RECONNECT => return Ended::Drop { resumable: true },
                    op::INVALID_SESSION => {
                        let resumable = v["d"].as_bool().unwrap_or(false);
                        tokio::time::sleep(Duration::from_millis(1000 + (rand::random::<u64>() % 4000))).await;
                        return Ended::Drop { resumable };
                    }
                    op::DISPATCH => {
                        let name = v["t"].as_str().unwrap_or_default().to_string();
                        if name == "READY" {
                            session.id = v["d"]["session_id"].as_str().map(String::from);
                            session.resume_url = v["d"]["resume_gateway_url"].as_str().map(String::from);
                        }
                        let data = match v { Value::Object(mut m) => m.remove("d").unwrap_or(Value::Null), _ => Value::Null };
                        if events.send(GatewayEvent::Dispatch { name, data }).is_err() {
                            return Ended::Closed;
                        }
                    }
                    _ => {}
                }
            }
            _ = heartbeat.tick(), if hello => {
                if !acked {
                    // Zombied connection: drop and resume.
                    let _ = sink.send(WsMessage::Close(Some(tokio_tungstenite::tungstenite::protocol::CloseFrame { code: CloseCode::Library(4000), reason: "zombie".into() }))).await;
                    return Ended::Drop { resumable: true };
                }
                acked = false;
                if sink.send(WsMessage::Text(json!({ "op": op::HEARTBEAT, "d": session.seq }).to_string().into())).await.is_err() {
                    return Ended::Drop { resumable: true };
                }
            }
            cmd = cmds.recv() => {
                let payload = match cmd {
                    None | Some(GatewayCommand::Close) => {
                        let _ = sink.send(WsMessage::Close(None)).await;
                        return Ended::Closed;
                    }
                    Some(GatewayCommand::Raw(v)) => v,
                    Some(GatewayCommand::VoiceState { guild_id, channel_id, self_mute, self_deaf, self_video }) => json!({
                        "op": op::VOICE_STATE_UPDATE,
                        "d": { "guild_id": guild_id, "channel_id": channel_id, "self_mute": self_mute, "self_deaf": self_deaf, "self_video": self_video, "flags": 2 }
                    }),
                    Some(GatewayCommand::Presence { status }) => json!({
                        "op": op::PRESENCE_UPDATE,
                        "d": { "status": status, "since": 0, "activities": [], "afk": false }
                    }),
                };
                if sink.send(WsMessage::Text(payload.to_string().into())).await.is_err() {
                    return Ended::Drop { resumable: true };
                }
            }
        }
    }
}

fn identify(token: &str, props: &SuperProperties) -> Value {
    json!({
        "op": op::IDENTIFY,
        "d": {
            "token": token,
            "capabilities": CAPABILITIES,
            "properties": props,
            "presence": { "status": "unknown", "since": 0, "activities": [], "afk": false },
            "compress": false,
            "client_state": { "guild_versions": {} }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compress, Compression, FlushCompress};

    fn compress_sync(c: &mut Compress, s: &str) -> Vec<u8> {
        let mut out = vec![0u8; s.len() + 256];
        let before = c.total_out();
        c.compress(s.as_bytes(), &mut out, FlushCompress::Sync).unwrap();
        out.truncate((c.total_out() - before) as usize);
        out
    }

    #[test]
    fn zlib_stream_decodes_split_and_consecutive_messages() {
        let mut c = Compress::new(Compression::default(), true);
        let a = compress_sync(&mut c, r#"{"op":10,"d":{"heartbeat_interval":41250}}"#);
        let b = compress_sync(&mut c, r#"{"op":11}"#);
        let mut z = ZlibStream::default();
        let (p1, p2) = a.split_at(a.len() / 2);
        assert_eq!(z.push(p1).unwrap(), None);
        let first = z.push(p2).unwrap().unwrap();
        assert!(first.contains("heartbeat_interval"));
        assert_eq!(z.push(&b).unwrap().unwrap(), r#"{"op":11}"#);
    }

    #[test]
    fn close_code_rules() {
        assert!(is_fatal(4004));
        assert!(!can_resume(4009));
        assert!(can_resume(1006));
    }

    #[test]
    fn identify_has_desktop_props() {
        let v = identify("t", &SuperProperties::desktop(1, "en-US"));
        assert_eq!(v["op"], 2);
        assert_eq!(v["d"]["properties"]["browser"], "Discord Client");
    }
}
