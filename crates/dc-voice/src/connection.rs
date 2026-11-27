//! A live voice connection: voice gateway + UDP media + Opus + DAVE + audio devices.

use crate::audio::{self, AudioIo, AudioMode, Devices, Shared, CHANNELS, FRAME};
use crate::screen::{self, Source, StreamConfig, VideoFrame};
use crate::video::{self, Depacketizer, VIDEO_CLOCK};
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
const VAD_HANGOVER: Duration = Duration::from_millis(300);

/// What a connection carries besides voice.
pub enum Media {
    /// A voice call (mic + speakers). Others' cameras go to `video` as (user, frame).
    Call { video: Option<mpsc::UnboundedSender<(u64, VideoFrame)>> },
    /// Our Go Live stream: capture `source` and send it, plus system audio.
    GoLive { source: Source, config: StreamConfig },
    /// Watching someone's stream: decoded frames go to `frames` as (user, frame).
    Watch { frames: mpsc::UnboundedSender<(u64, VideoFrame)> },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Connecting,
    Connected,
    Disconnected(String),
}

#[derive(Debug)]
enum Cmd {
    /// Start (camera index) or stop the webcam.
    Camera(Option<usize>),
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
    shared: Arc<Shared>,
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
    /// Turn the webcam on (device index) or off. The app must also set
    /// `self_video` in its voice state.
    pub fn set_camera(&self, camera: Option<usize>) {
        let _ = self.tx.send(Cmd::Camera(camera));
    }

    pub fn set_noise_suppression(&self, on: bool) {
        self.shared.noise_suppression.store(on, Ordering::Relaxed);
    }
    /// Push-to-talk key (Windows virtual-key code), or None for voice activity.
    pub fn set_push_to_talk(&self, key: Option<u32>) {
        self.shared.ptt_key.store(key.unwrap_or(0), Ordering::Relaxed);
    }
    /// Voice-activity sensitivity as an RMS level (0.001–0.1).
    pub fn set_sensitivity(&self, rms: f32) {
        self.shared.vad_threshold.store(rms.clamp(0.0005, 0.2).to_bits(), Ordering::Relaxed);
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
pub fn connect(server: VoiceServer, channel_id: u64, devices: Devices, muted: bool, deafened: bool, media: Media) -> VoiceHandle {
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
    let shared = Shared::new();
    let sh = shared.clone();
    tokio::spawn(async move {
        let reason = match run(server, channel_id, devices, muted, deafened, media, rx, st.clone(), sh).await {
            Ok(()) => "Disconnected".to_string(),
            Err(e) => e,
        };
        st.lock().status = Status::Disconnected(reason);
    });
    VoiceHandle { tx, state, shared, me }
}

async fn run(
    server: VoiceServer,
    channel_id: u64,
    devices: Devices,
    muted: bool,
    deafened: bool,
    media: Media,
    mut cmds: mpsc::UnboundedReceiver<Cmd>,
    state: Arc<Mutex<State>>,
    shared: Arc<Shared>,
) -> Result<(), String> {
    let video_enabled = true;
    let audio_mode = match &media {
        Media::Call { .. } => AudioMode::Call,
        Media::GoLive { .. } => AudioMode::Loopback,
        Media::Watch { .. } => AudioMode::ListenOnly,
    };
    // Go Live: encoded frames arrive here from the capture thread.
    let (au_tx, mut au_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let mut _capture: Option<screen::Capture> = None;
    let mut video_ssrc: u32 = 0;
    let mut rtx_ssrc: u32 = 0;
    let mut vseq: u16 = rand::random();
    let video_start = Instant::now();
    // Watch: decode on a plain thread so the network loop never stalls.
    let mut depack = Depacketizer::default();
    let mut decode_tx: Option<std::sync::mpsc::Sender<(u32, u64, Vec<u8>)>> = None;
    // Keeps the webcam running while set; dropping it stops capture.
    let mut _camera: Option<screen::Capture> = None;
    let mut need_keyframe: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut last_pli = Instant::now() - Duration::from_secs(10);
    let frames_out = match &media {
        Media::Watch { frames } => Some(frames.clone()),
        Media::Call { video } => video.clone(),
        Media::GoLive { .. } => None,
    };
    if let Some(frames) = frames_out {
        let (tx, rx) = std::sync::mpsc::channel::<(u32, u64, Vec<u8>)>();
        std::thread::Builder::new()
            .name("driftcord-decode".into())
            .spawn(move || {
                let mut decs: HashMap<u32, screen::H264Decoder> = HashMap::new();
                while let Ok((ssrc, user, au)) = rx.recv() {
                    let dec = match decs.entry(ssrc) {
                        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                        std::collections::hash_map::Entry::Vacant(e) => match screen::H264Decoder::new() {
                            Ok(d) => e.insert(d),
                            Err(_) => continue,
                        },
                    };
                    if let Some(f) = dec.decode(&au) {
                        if frames.send((user, f)).is_err() {
                            return;
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        decode_tx = Some(tx);
    }
    let me: u64 = server.user_id.parse().unwrap_or(0);
    let (ws, _) = tokio_tungstenite::connect_async(server.url()).await.map_err(|e| format!("voice connect: {e}"))?;
    let (mut sink, mut stream) = ws.split();

    shared.muted.store(muted, Ordering::Relaxed);
    let mut denoiser = audio::Denoiser::default();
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
                                let kind = if matches!(media, Media::GoLive { .. }) { "screen" } else { "video" };
                                send_json!(server.identify_as(video_enabled, kind));
                            }
                            op::READY => {
                                ssrc = d["ssrc"].as_u64().unwrap_or(0) as u32;
                                if let Some(st) = d["streams"].as_array().and_then(|a| a.first()) {
                                    video_ssrc = st["ssrc"].as_u64().unwrap_or(0) as u32;
                                    rtx_ssrc = st["rtx_ssrc"].as_u64().unwrap_or(0) as u32;
                                }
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
                                _audio = Some(AudioIo::start(shared.clone(), devices.clone(), audio_mode));
                                if let Media::GoLive { source, config } = &media {
                                    let (w, h) = (config.max_width, config.max_height);
                                    send_json!(gateway::video(ssrc, video_ssrc, rtx_ssrc, w, h, config.fps, config.bitrate));
                                    send_json!(gateway::speaking(ssrc, true));
                                    _capture = Some(screen::start(source, *config, au_tx.clone())?);
                                }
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
                            op::VIDEO => {
                                // Someone's video: map their video SSRC to them.
                                if let (Some(u), Some(vs)) = (d["user_id"].as_str().and_then(|u| u.parse().ok()), d["video_ssrc"].as_u64()) {
                                    if vs != 0 { ssrc_user.insert(vs as u32, u); }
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
                let Some(mut frame) = shared.take_frame() else { continue };
                let muted = shared.muted.load(Ordering::Relaxed) || shared.deafened.load(Ordering::Relaxed);
                // Noise suppression is for the mic only, never for Go Live system audio.
                if matches!(media, Media::Call { .. }) && shared.noise_suppression.load(Ordering::Relaxed) {
                    denoiser.process(&mut frame);
                }
                let ptt = shared.ptt_key.load(Ordering::Relaxed);
                let threshold = f32::from_bits(shared.vad_threshold.load(Ordering::Relaxed));
                let talking = if !matches!(media, Media::Call { .. }) {
                    // Go Live audio: send whenever there's sound.
                    if audio::rms(&frame) > 0.0005 { last_voice = Instant::now(); }
                    last_voice.elapsed() < VAD_HANGOVER
                } else if ptt != 0 {
                    !muted && audio::key_down(ptt)
                } else {
                    if !muted && audio::rms(&frame) > threshold {
                        last_voice = Instant::now();
                    }
                    !muted && last_voice.elapsed() < VAD_HANGOVER
                };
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
            au = au_rx.recv() => {
                let (Some(au), Some(c), Some(sock)) = (au, crypto.as_mut(), &udp) else { continue };
                let Some(frame) = dave.encrypt_video(&au) else { continue };
                let ts = (video_start.elapsed().as_secs_f64() * VIDEO_CLOCK as f64) as u32;
                for (payload, marker) in video::packetize(&frame) {
                    let header = video::video_rtp_header(vseq, ts, video_ssrc, marker);
                    let pkt = c.seal(&header, &payload);
                    let _ = sock.send(&pkt).await;
                    vseq = vseq.wrapping_add(1);
                }
            }
            got = udp_recv => {
                let Some(n) = got else { continue };
                let pkt = &udp_buf[..n];
                if n < rtp::RTP_HEADER_LEN { continue; }
                let pt = pkt[1] & 0x7f;
                if pt != rtp::OPUS_PAYLOAD_TYPE && pt != video::H264_PAYLOAD_TYPE { continue; }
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
                if pt == video::H264_PAYLOAD_TYPE {
                    let Some(dtx) = &decode_tx else { continue };
                    let seq = u16::from_be_bytes([pkt[2], pkt[3]]);
                    let ts = u32::from_be_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]);
                    let marker = pkt[1] & 0x80 != 0;
                    if let Some(au) = depack.push(their_ssrc, seq, ts, marker, &plain) {
                        let au = match user {
                            Some(u) => match dave.decrypt(u, MediaType::VIDEO, &au) { Some(f) => f, None => continue },
                            None if !dave.active() => au,
                            None => continue,
                        };
                        let fresh = !need_keyframe.contains(&their_ssrc);
                        if fresh && !video::is_keyframe(&au) {
                            // Ask the streamer for a keyframe (RTCP PLI), at most once a second.
                            if last_pli.elapsed() > Duration::from_secs(1) {
                                last_pli = Instant::now();
                                if let (Some(c), Some(sock)) = (crypto.as_mut(), &udp) {
                                    let mut h = [0u8; 8];
                                    h[0] = 0x81; h[1] = 206; h[2..4].copy_from_slice(&2u16.to_be_bytes());
                                    h[4..8].copy_from_slice(&ssrc.to_be_bytes());
                                    let pli = c.seal(&h, &their_ssrc.to_be_bytes());
                                    let _ = sock.send(&pli).await;
                                }
                            }
                            continue;
                        }
                        need_keyframe.insert(their_ssrc);
                        let _ = dtx.send((their_ssrc, user.unwrap_or(0), au));
                    }
                    continue;
                }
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
                    Some(Cmd::Camera(cam)) => {
                        let cfg = StreamConfig { max_width: 1280, max_height: 720, fps: 30, bitrate: 2_000_000 };
                        match cam {
                            Some(index) => {
                                send_json!(gateway::video(ssrc, video_ssrc, rtx_ssrc, cfg.max_width, cfg.max_height, cfg.fps, cfg.bitrate));
                                match screen::start_camera(index, cfg, au_tx.clone()) {
                                    Ok(c) => _camera = Some(c),
                                    Err(e) => tracing::warn!("camera: {e}"),
                                }
                            }
                            None => {
                                _camera = None;
                                send_json!(gateway::video(ssrc, 0, 0, 0, 0, 0, 0));
                            }
                        }
                    }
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
