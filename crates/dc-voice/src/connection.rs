//! A live voice connection: voice gateway + UDP media + Opus + DAVE + audio devices.

use crate::audio::{self, AudioIo, Devices, Shared, CHANNELS, FRAME};
use crate::dave::{Dave, Out};
use crate::gateway::{self, op, VoiceServer, PREFERRED_MODE};
use crate::rtp::{self, Crypto};
use davey::MediaType;
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message as Ws;

/// Opus silence frame, sent a few times when we stop talking.
const SILENCE: [u8; 3] = [0xF8, 0xFF, 0xFE];
/// Mic level that counts as speaking (~ -40 dBFS).
const VAD_THRESHOLD: f32 = 0.01;
const VAD_HANGOVER: Duration = Duration::from_millis(300);

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Connecting,
    Connected,
    Disconnected(String),
}

#[derive(Debug)]
enum Cmd {
    Mute(bool),
    Deaf(bool),
    Volume(u64, u32),
    Disconnect,
}

struct State {
    status: Status,
    /// user id → last time we heard them
    heard: HashMap<u64, Instant>,
    me_speaking: bool,
    privacy_code: Option<String>,
    started: Instant,
}

/// Cheap handle to a running voice connection.
#[derive(Clone)]
pub struct VoiceHandle {
    tx: mpsc::UnboundedSender<Cmd>,
    state: Arc<Mutex<State>>,
    me: u64,
}

impl VoiceHandle {
    pub fn set_mute(&self, on: bool) {
        let _ = self.tx.send(Cmd::Mute(on));
    }
    pub fn set_deaf(&self, on: bool) {
        let _ = self.tx.send(Cmd::Deaf(on));
    }
    /// Per-user volume in percent (100 = normal).
    pub fn set_user_volume(&self, user: u64, percent: u32) {
        let _ = self.tx.send(Cmd::Volume(user, percent));
    }
    pub fn disconnect(&self) {
        let _ = self.tx.send(Cmd::Disconnect);
    }
    pub fn status(&self) -> Status {
        self.state.lock().status.clone()
    }
    pub fn privacy_code(&self) -> Option<String> {
        self.state.lock().privacy_code.clone()
    }
    pub fn connected_for(&self) -> Duration {
        self.state.lock().started.elapsed()
    }
    /// Users heard in the last 250 ms (includes you while you talk).
    pub fn speaking(&self) -> Vec<u64> {
        let s = self.state.lock();
        let mut v: Vec<u64> = s.heard.iter().filter(|(_, t)| t.elapsed() < Duration::from_millis(250)).map(|(u, _)| *u).collect();
        if s.me_speaking {
            v.push(self.me);
        }
        v
    }
}

/// Connect to a voice server. Must be called inside a Tokio runtime.
pub fn connect(server: VoiceServer, channel_id: u64, devices: Devices, muted: bool, deafened: bool) -> VoiceHandle {
    let (tx, rx) = mpsc::unbounded_channel();
    let state = Arc::new(Mutex::new(State {
        status: Status::Connecting,
        heard: HashMap::new(),
        me_speaking: false,
        privacy_code: None,
        started: Instant::now(),
    }));
    let me = server.user_id.parse().unwrap_or(0);
    let st = state.clone();
    tokio::spawn(async move {
        let reason = match run(server, channel_id, devices, muted, deafened, rx, st.clone()).await {
            Ok(()) => "Disconnected".to_string(),
            Err(e) => e,
        };
        st.lock().status = Status::Disconnected(reason);
    });
    VoiceHandle { tx, state, me }
}

async fn run(
    server: VoiceServer,
    channel_id: u64,
    devices: Devices,
    muted: bool,
    deafened: bool,
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    state: Arc<Mutex<State>>,
) -> Result<(), String> {
    let me: u64 = server.user_id.parse().unwrap_or(0);
    let (ws, _) = tokio_tungstenite::connect_async(server.url()).await.map_err(|e| format!("voice connect: {e}"))?;
    let (mut sink, mut stream) = ws.split();

    let shared = Shared::new();
    shared.muted.store(muted, Ordering::Relaxed);
    shared.deafened.store(deafened, Ordering::Relaxed);
    let mut _audio: Option<AudioIo> = None;

    let mut dave = Dave::new(me, channel_id);
    let mut seq_ack: i64 = -1;
    let mut heartbeat = tokio::time::interval(Duration::from_secs(3600));
    let mut hello = false;
    let mut udp: Option<Arc<UdpSocket>> = None;
    let mut ssrc: u32 = 0;
    let mut crypto: Option<Crypto> = None;
    let mut ssrc_user: HashMap<u32, u64> = HashMap::new();
    let mut volumes: HashMap<u64, f32> = HashMap::new();
    let mut decoders: HashMap<u32, opus::Decoder> = HashMap::new();
    let mut encoder = opus::Encoder::new(audio::RATE, opus::Channels::Stereo, opus::Application::Voip).map_err(|e| e.to_string())?;
    let _ = encoder.set_bitrate(opus::Bitrate::Bits(64_000));
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut rtp_seq: u16 = rand::random();
    let mut rtp_ts: u32 = rand::random();
    let mut speaking = false;
    let mut last_voice = Instant::now() - VAD_HANGOVER;
    let mut silence_left = 0u8;
    let mut udp_buf = vec![0u8; 2048];

    macro_rules! send_json {
        ($v:expr) => {
            sink.send(Ws::Text($v.to_string().into())).await.map_err(|e| e.to_string())?
        };
    }
    macro_rules! send_out {
        ($outs:expr) => {
            for o in $outs {
                match o {
                    Out::Json(v) => send_json!(v),
                    Out::Binary(b) => sink.send(Ws::Binary(b.into())).await.map_err(|e| e.to_string())?,
                }
            }
        };
    }

    loop {
        let udp_recv = async {
            match &udp {
                Some(s) => s.recv(&mut udp_buf).await.ok(),
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            msg = stream.next() => {
                match msg {
                    Some(Ok(Ws::Text(t))) => {
                        let v: Value = match serde_json::from_str(&t) { Ok(v) => v, Err(_) => continue };
                        if let Some(s) = v["seq"].as_i64() { seq_ack = s; }
                        let d = &v["d"];
                        match v["op"].as_u64().unwrap_or(255) as u8 {
                            op::HELLO => {
                                let ms = d["heartbeat_interval"].as_f64().unwrap_or(13_750.0) as u64;
                                heartbeat = tokio::time::interval(Duration::from_millis(ms));
                                hello = true;
                                send_json!(server.identify(false));
                            }
                            op::READY => {
                                ssrc = d["ssrc"].as_u64().unwrap_or(0) as u32;
                                let ip = d["ip"].as_str().unwrap_or_default().to_string();
                                let port = d["port"].as_u64().unwrap_or(0) as u16;
                                let sock = UdpSocket::bind("0.0.0.0:0").await.map_err(|e| e.to_string())?;
                                sock.connect((ip.as_str(), port)).await.map_err(|e| e.to_string())?;
                                sock.send(&rtp::ip_discovery_request(ssrc)).await.map_err(|e| e.to_string())?;
                                let mut buf = [0u8; 74];
                                let n = tokio::time::timeout(Duration::from_secs(5), sock.recv(&mut buf))
                                    .await
                                    .map_err(|_| "IP discovery timed out".to_string())?
                                    .map_err(|e| e.to_string())?;
                                let (my_ip, my_port) = rtp::ip_discovery_response(&buf[..n]).ok_or("bad IP discovery reply")?;
                                udp = Some(Arc::new(sock));
                                send_json!(gateway::select_protocol(&my_ip, my_port));
                            }
                            op::SESSION_DESCRIPTION => {
                                let key: Vec<u8> = d["secret_key"].as_array().map(|a| a.iter().filter_map(|x| x.as_u64()).map(|x| x as u8).collect()).unwrap_or_default();
                                let key: [u8; 32] = key.try_into().map_err(|_| "bad voice key")?;
                                if d["mode"].as_str() != Some(PREFERRED_MODE) {
                                    return Err(format!("unsupported voice encryption {}", d["mode"]));
                                }
                                crypto = Some(Crypto::new(&key));
                                let v = d["dave_protocol_version"].as_u64().unwrap_or(0) as u16;
                                send_out!(dave.on_session_description(v));
                                _audio = Some(AudioIo::start(shared.clone(), devices.clone()));
                                let mut s = state.lock();
                                s.status = Status::Connected;
                                s.started = Instant::now();
                            }
                            op::SPEAKING => {
                                if let (Some(u), Some(s)) = (d["user_id"].as_str().and_then(|u| u.parse().ok()), d["ssrc"].as_u64()) {
                                    ssrc_user.insert(s as u32, u);
                                    if let Some(g) = volumes.get(&u) { shared.mixer.lock().set_gain(s as u32, *g); }
                                }
                            }
                            op::CLIENT_DISCONNECT => {
                                if let Some(u) = d["user_id"].as_str().and_then(|u| u.parse::<u64>().ok()) {
                                    let gone: Vec<u32> = ssrc_user.iter().filter(|(_, x)| **x == u).map(|(s, _)| *s).collect();
                                    for s in gone {
                                        ssrc_user.remove(&s);
                                        decoders.remove(&s);
                                        shared.mixer.lock().remove(s);
                                    }
                                }
                            }
                            o @ (op::DAVE_PREPARE_TRANSITION | op::DAVE_EXECUTE_TRANSITION | op::DAVE_PREPARE_EPOCH) => {
                                send_out!(dave.on_json(o, d));
                                state.lock().privacy_code = dave.privacy_code();
                            }
                            _ => {}
                        }
                    }
                    Some(Ok(Ws::Binary(b))) => {
                        if b.len() >= 3 {
                            seq_ack = u16::from_be_bytes([b[0], b[1]]) as i64;
                            send_out!(dave.on_binary(b[2], &b[3..]));
                            state.lock().privacy_code = dave.privacy_code();
                        }
                    }
                    Some(Ok(Ws::Close(f))) => {
                        let reason = f.map(|f| format!("{} {}", u16::from(f.code), f.reason)).unwrap_or_default();
                        return Err(format!("Voice server closed the connection {reason}"));
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => return Err(e.to_string()),
                    None => return Err("Voice connection lost".into()),
                }
            }
            _ = heartbeat.tick(), if hello => {
                let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
                send_json!(gateway::heartbeat(nonce, seq_ack));
            }
            _ = tick.tick(), if crypto.is_some() => {
                let Some(frame) = shared.take_frame() else { continue };
                let muted = shared.muted.load(Ordering::Relaxed) || shared.deafened.load(Ordering::Relaxed);
                if !muted && audio::rms(&frame) > VAD_THRESHOLD {
                    last_voice = Instant::now();
                }
                let talking = !muted && last_voice.elapsed() < VAD_HANGOVER;
                if talking != speaking {
                    speaking = talking;
                    state.lock().me_speaking = talking;
                    if talking {
                        send_json!(gateway::speaking(ssrc, true));
                    } else {
                        silence_left = 5;
                    }
                }
                let payload: Option<Vec<u8>> = if talking {
                    let mut out = vec![0u8; 1500];
                    match encoder.encode_float(&frame, &mut out) {
                        Ok(n) => { out.truncate(n); dave.encrypt_opus(&out) }
                        Err(_) => None,
                    }
                } else if silence_left > 0 {
                    silence_left -= 1;
                    if silence_left == 0 { send_json!(gateway::speaking(ssrc, false)); }
                    Some(SILENCE.to_vec())
                } else {
                    None
                };
                if let (Some(p), Some(c), Some(sock)) = (payload, crypto.as_mut(), &udp) {
                    let header = rtp::rtp_header(rtp_seq, rtp_ts, ssrc);
                    let pkt = c.seal(&header, &p);
                    let _ = sock.send(&pkt).await;
                    rtp_seq = rtp_seq.wrapping_add(1);
                    rtp_ts = rtp_ts.wrapping_add(FRAME as u32);
                }
            }
            got = udp_recv => {
                let Some(n) = got else { continue };
                let pkt = &udp_buf[..n];
                if n < rtp::RTP_HEADER_LEN || pkt[1] & 0x7f != rtp::OPUS_PAYLOAD_TYPE { continue; }
                let Some(c) = crypto.as_ref() else { continue };
                let their_ssrc = u32::from_be_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
                let Ok(mut plain) = c.open(pkt) else { continue };
                // Strip the RTP header extension body that rtpsize leaves encrypted.
                if pkt[0] & 0x10 != 0 {
                    let hl = Crypto::header_len(pkt);
                    let words = u16::from_be_bytes([pkt[hl - 2], pkt[hl - 1]]) as usize;
                    if plain.len() < words * 4 { continue; }
                    plain.drain(..words * 4);
                }
                let user = ssrc_user.get(&their_ssrc).copied();
                let opus_frame = match user {
                    Some(u) => match dave.decrypt(u, MediaType::AUDIO, &plain) { Some(f) => f, None => continue },
                    None if !dave.active() => plain,
                    None => continue,
                };
                if opus_frame == SILENCE { continue; }
                let dec = match decoders.entry(their_ssrc) {
                    std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                    std::collections::hash_map::Entry::Vacant(e) => match opus::Decoder::new(audio::RATE, opus::Channels::Stereo) {
                        Ok(d) => e.insert(d),
                        Err(_) => continue,
                    },
                };
                let mut pcm = vec![0f32; FRAME * CHANNELS * 6];
                if let Ok(samples) = dec.decode_float(&opus_frame, &mut pcm, false) {
                    pcm.truncate(samples * CHANNELS);
                    shared.mixer.lock().push(their_ssrc, &pcm);
                    if let Some(u) = user { state.lock().heard.insert(u, Instant::now()); }
                }
            }
            cmd = cmds.recv() => {
                match cmd {
                    None | Some(Cmd::Disconnect) => {
                        let _ = sink.send(Ws::Close(None)).await;
                        return Ok(());
                    }
                    Some(Cmd::Mute(m)) => shared.muted.store(m, Ordering::Relaxed),
                    Some(Cmd::Deaf(d)) => shared.deafened.store(d, Ordering::Relaxed),
                    Some(Cmd::Volume(u, pct)) => {
                        let g = pct as f32 / 100.0;
                        volumes.insert(u, g);
                        for (s, _) in ssrc_user.iter().filter(|(_, x)| **x == u) {
                            shared.mixer.lock().set_gain(*s, g);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mic frame → Opus → transport encryption → decrypt → Opus decode.
    #[test]
    fn media_path_roundtrip() {
        let mut enc = opus::Encoder::new(audio::RATE, opus::Channels::Stereo, opus::Application::Voip).unwrap();
        let mut dec = opus::Decoder::new(audio::RATE, opus::Channels::Stereo).unwrap();
        let key = [3u8; 32];
        let mut tx = Crypto::new(&key);
        let rx = Crypto::new(&key);
        let mut dave = Dave::new(1, 2);
        let mut heard = 0.0f32;
        for n in 0..10 {
            let frame: Vec<f32> = (0..FRAME)
                .flat_map(|i| {
                    let s = ((n * FRAME + i) as f32 * 440.0 * std::f32::consts::TAU / 48_000.0).sin() * 0.5;
                    [s, s]
                })
                .collect();
            let mut out = vec![0u8; 1500];
            let len = enc.encode_float(&frame, &mut out).unwrap();
            let payload = dave.encrypt_opus(&out[..len]).unwrap();
            let pkt = tx.seal(&rtp::rtp_header(n as u16, (n * FRAME) as u32, 9), &payload);
            let plain = rx.open(&pkt).unwrap();
            let mut pcm = vec![0f32; FRAME * CHANNELS];
            let got = dec.decode_float(&plain, &mut pcm, false).unwrap();
            assert_eq!(got, FRAME);
            heard = heard.max(audio::rms(&pcm));
        }
        assert!(heard > 0.2, "decoded audio too quiet: {heard}");
    }
}
