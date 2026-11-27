//! Voice gateway (v8) payloads.

use serde_json::{json, Value};

pub const VOICE_GATEWAY_VERSION: u8 = 8;

pub mod op {
    pub const IDENTIFY: u8 = 0;
    pub const SELECT_PROTOCOL: u8 = 1;
    pub const READY: u8 = 2;
    pub const HEARTBEAT: u8 = 3;
    pub const SESSION_DESCRIPTION: u8 = 4;
    pub const SPEAKING: u8 = 5;
    pub const HEARTBEAT_ACK: u8 = 6;
    pub const RESUME: u8 = 7;
    pub const HELLO: u8 = 8;
    pub const RESUMED: u8 = 9;
    pub const VIDEO: u8 = 12;
    pub const CLIENTS_CONNECT: u8 = 11;
    pub const CLIENT_DISCONNECT: u8 = 13;
    // DAVE (end-to-end encryption)
    pub const DAVE_PREPARE_TRANSITION: u8 = 21;
    pub const DAVE_EXECUTE_TRANSITION: u8 = 22;
    pub const DAVE_TRANSITION_READY: u8 = 23;
    pub const DAVE_PREPARE_EPOCH: u8 = 24;
    pub const DAVE_MLS_EXTERNAL_SENDER: u8 = 25;
    pub const DAVE_MLS_KEY_PACKAGE: u8 = 26;
    pub const DAVE_MLS_PROPOSALS: u8 = 27;
    pub const DAVE_MLS_COMMIT_WELCOME: u8 = 28;
    pub const DAVE_MLS_ANNOUNCE_COMMIT_TRANSITION: u8 = 29;
    pub const DAVE_MLS_WELCOME: u8 = 30;
    pub const DAVE_MLS_INVALID_COMMIT_WELCOME: u8 = 31;
}

/// Highest DAVE protocol version we speak.
pub const DAVE_PROTOCOL_VERSION: u16 = 1;

/// Everything needed to open a voice connection, gathered from the main
/// gateway's VOICE_STATE_UPDATE (session id) and VOICE_SERVER_UPDATE.
#[derive(Debug, Clone)]
pub struct VoiceServer {
    pub server_id: String,
    pub user_id: String,
    pub session_id: String,
    pub token: String,
    pub endpoint: String,
}

impl VoiceServer {
    pub fn url(&self) -> String {
        format!("wss://{}/?v={VOICE_GATEWAY_VERSION}", self.endpoint.trim_start_matches("wss://"))
    }

    pub fn identify(&self, video: bool) -> Value {
        self.identify_as(video, "video")
    }

    /// `kind` is "video" for cameras in a call, "screen" for Go Live.
    pub fn identify_as(&self, video: bool, kind: &str) -> Value {
        let mut d = json!({
            "server_id": self.server_id,
            "user_id": self.user_id,
            "session_id": self.session_id,
            "token": self.token,
            "video": video,
            "max_dave_protocol_version": DAVE_PROTOCOL_VERSION,
        });
        if video {
            d["streams"] = json!([{ "type": kind, "rid": "100", "quality": 100 }]);
        }
        json!({ "op": op::IDENTIFY, "d": d })
    }

    pub fn resume(&self, seq_ack: i64) -> Value {
        json!({ "op": op::RESUME, "d": {
            "server_id": self.server_id,
            "session_id": self.session_id,
            "token": self.token,
            "seq_ack": seq_ack,
        }})
    }
}

pub const PREFERRED_MODE: &str = "aead_xchacha20_poly1305_rtpsize";

pub fn select_protocol(ip: &str, port: u16) -> Value {
    json!({ "op": op::SELECT_PROTOCOL, "d": {
        "protocol": "udp",
        "data": { "address": ip, "port": port, "mode": PREFERRED_MODE },
        "codecs": [
            { "name": "opus", "type": "audio", "priority": 1000, "payload_type": 120 },
            { "name": "H264", "type": "video", "priority": 1000, "payload_type": 101, "rtx_payload_type": 102, "encode": true, "decode": true },
        ]
    }})
}

/// Announce our Go Live video stream (op 12).
pub fn video(audio_ssrc: u32, video_ssrc: u32, rtx_ssrc: u32, width: u32, height: u32, fps: u32, bitrate: u32) -> Value {
    let active = video_ssrc != 0;
    json!({ "op": op::VIDEO, "d": {
        "audio_ssrc": audio_ssrc,
        "video_ssrc": video_ssrc,
        "rtx_ssrc": rtx_ssrc,
        "streams": [{
            "type": "video", "rid": "100", "ssrc": video_ssrc, "rtx_ssrc": rtx_ssrc, "active": active, "quality": 100,
            "max_bitrate": bitrate, "max_framerate": fps,
            "max_resolution": { "type": "fixed", "width": width, "height": height }
        }]
    }})
}

pub fn heartbeat(nonce: u64, seq_ack: i64) -> Value {
    json!({ "op": op::HEARTBEAT, "d": { "t": nonce, "seq_ack": seq_ack } })
}

pub fn speaking(ssrc: u32, on: bool) -> Value {
    json!({ "op": op::SPEAKING, "d": { "speaking": if on { 1 } else { 0 }, "delay": 0, "ssrc": ssrc } })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identify_advertises_dave() {
        let s = VoiceServer { server_id: "1".into(), user_id: "2".into(), session_id: "s".into(), token: "t".into(), endpoint: "c-ord.discord.media:443".into() };
        assert_eq!(s.url(), "wss://c-ord.discord.media:443/?v=8");
        assert_eq!(s.identify(false)["d"]["max_dave_protocol_version"], 1);
    }
}
