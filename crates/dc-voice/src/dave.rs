//! DAVE (Discord Audio & Video End-to-end encryption) message handling on the
//! voice gateway. Wraps `davey::DaveSession` and turns gateway messages into
//! replies to send back.

use crate::gateway::op;
use davey::{DaveSession, MediaType, ProposalsOperationType};
use serde_json::{json, Value};
use std::num::NonZeroU16;

/// Something to send on the voice websocket.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Json(Value),
    /// Binary frame: `[opcode][payload]`.
    Binary(Vec<u8>),
}

fn binary(opcode: u8, payload: &[u8]) -> Out {
    let mut v = Vec::with_capacity(payload.len() + 1);
    v.push(opcode);
    v.extend_from_slice(payload);
    Out::Binary(v)
}

pub struct Dave {
    user_id: u64,
    channel_id: u64,
    protocol_version: u16,
    session: Option<DaveSession>,
}

impl Dave {
    pub fn new(user_id: u64, channel_id: u64) -> Self {
        Self { user_id, channel_id, protocol_version: 0, session: None }
    }

    /// True when media must be end-to-end encrypted.
    pub fn active(&self) -> bool {
        self.protocol_version > 0
    }

    pub fn ready(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.is_ready())
    }

    pub fn privacy_code(&self) -> Option<String> {
        self.session.as_ref().and_then(|s| s.voice_privacy_code().map(String::from)).filter(|c| !c.is_empty())
    }

    fn ensure_session(&mut self, version: u16) -> Vec<Out> {
        self.protocol_version = version;
        let Some(v) = NonZeroU16::new(version) else {
            self.session = None;
            return vec![];
        };
        let r = match &mut self.session {
            Some(s) => s.reinit(v, self.user_id, self.channel_id, None).map_err(|e| e.to_string()),
            None => DaveSession::new(v, self.user_id, self.channel_id, None)
                .map(|s| self.session = Some(s))
                .map_err(|e| e.to_string()),
        };
        if let Err(e) = r {
            tracing::warn!("DAVE init failed: {e}");
        }
        vec![]
    }

    fn key_package(&mut self) -> Vec<Out> {
        match self.session.as_mut().map(|s| s.create_key_package()) {
            Some(Ok(kp)) => vec![binary(op::DAVE_MLS_KEY_PACKAGE, &kp)],
            Some(Err(e)) => {
                tracing::warn!("DAVE key package failed: {e}");
                vec![]
            }
            None => vec![],
        }
    }

    fn invalid(&mut self, transition_id: u16) -> Vec<Out> {
        let mut out = vec![Out::Json(json!({ "op": op::DAVE_MLS_INVALID_COMMIT_WELCOME, "d": { "transition_id": transition_id } }))];
        if let Some(s) = &mut self.session {
            let _ = s.reset();
        }
        let v = self.protocol_version;
        out.extend(self.ensure_session(v));
        out.extend(self.key_package());
        out
    }

    fn ready_for(&self, transition_id: u16) -> Vec<Out> {
        if transition_id == 0 {
            return vec![];
        }
        vec![Out::Json(json!({ "op": op::DAVE_TRANSITION_READY, "d": { "transition_id": transition_id } }))]
    }

    /// `dave_protocol_version` from SESSION_DESCRIPTION (op 4).
    pub fn on_session_description(&mut self, version: u16) -> Vec<Out> {
        self.ensure_session(version)
    }

    /// JSON opcodes 21, 22, 24.
    pub fn on_json(&mut self, opcode: u8, d: &Value) -> Vec<Out> {
        let tid = d["transition_id"].as_u64().unwrap_or(0) as u16;
        match opcode {
            op::DAVE_PREPARE_TRANSITION => {
                let v = d["protocol_version"].as_u64().unwrap_or(0) as u16;
                if let Some(s) = &mut self.session {
                    if let Err(e) = s.prepare_transition(tid, v) {
                        tracing::warn!("DAVE prepare transition: {e}");
                    }
                }
                if v == 0 && tid == 0 {
                    self.protocol_version = 0;
                }
                self.ready_for(tid)
            }
            op::DAVE_EXECUTE_TRANSITION => {
                if let Some(s) = &mut self.session {
                    let _ = s.execute_transition(tid);
                }
                vec![]
            }
            op::DAVE_PREPARE_EPOCH => {
                let v = d["protocol_version"].as_u64().unwrap_or(0) as u16;
                let epoch = d["epoch"].as_u64().unwrap_or(0);
                if epoch == 1 {
                    let mut out = self.ensure_session(v);
                    out.extend(self.key_package());
                    out
                } else {
                    vec![]
                }
            }
            _ => vec![],
        }
    }

    /// Binary opcodes 25, 27, 29, 30 (payload after seq and opcode).
    pub fn on_binary(&mut self, opcode: u8, payload: &[u8]) -> Vec<Out> {
        let Some(s) = self.session.as_mut() else { return vec![] };
        match opcode {
            op::DAVE_MLS_EXTERNAL_SENDER => {
                if let Err(e) = s.set_external_sender(payload) {
                    tracing::warn!("DAVE external sender: {e}");
                    return vec![];
                }
                self.key_package()
            }
            op::DAVE_MLS_PROPOSALS => {
                let Some((&kind, proposals)) = payload.split_first() else { return vec![] };
                let kind = if kind == 1 { ProposalsOperationType::REVOKE } else { ProposalsOperationType::APPEND };
                match s.process_proposals(kind, proposals, None) {
                    Ok(Some(cw)) => {
                        let mut p = cw.commit;
                        if let Some(w) = cw.welcome {
                            p.extend_from_slice(&w);
                        }
                        vec![binary(op::DAVE_MLS_COMMIT_WELCOME, &p)]
                    }
                    Ok(None) => vec![],
                    Err(e) => {
                        tracing::warn!("DAVE proposals: {e}");
                        vec![]
                    }
                }
            }
            op::DAVE_MLS_ANNOUNCE_COMMIT_TRANSITION | op::DAVE_MLS_WELCOME => {
                if payload.len() < 2 {
                    return vec![];
                }
                let tid = u16::from_be_bytes([payload[0], payload[1]]);
                let body = &payload[2..];
                let ok = if opcode == op::DAVE_MLS_WELCOME {
                    s.process_welcome(body, None).map(|_| true).map_err(|e| e.to_string())
                } else {
                    s.process_commit(body).map_err(|e| e.to_string())
                };
                match ok {
                    Ok(true) => {
                        let v = self.protocol_version;
                        if let Err(e) = self.session.as_mut().unwrap().prepare_transition(tid, v) {
                            tracing::warn!("DAVE transition: {e}");
                        }
                        self.ready_for(tid)
                    }
                    Ok(false) => vec![],
                    Err(e) => {
                        tracing::warn!("DAVE commit/welcome rejected: {e}");
                        self.invalid(tid)
                    }
                }
            }
            _ => vec![],
        }
    }

    /// Encrypt an outgoing Opus frame (or pass it through when DAVE is off).
    pub fn encrypt_opus(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        if !self.active() {
            return Some(frame.to_vec());
        }
        self.session.as_mut()?.encrypt_opus(frame).ok().map(|c| c.into_owned())
    }

    /// Encrypt an outgoing H.264 access unit (Annex-B).
    pub fn encrypt_video(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        if !self.active() {
            return Some(frame.to_vec());
        }
        self.session.as_mut()?.encrypt(MediaType::VIDEO, davey::Codec::H264, frame).ok().map(|c| c.into_owned())
    }

    /// Decrypt an incoming frame from `user_id`.
    pub fn decrypt(&mut self, user_id: u64, media: MediaType, frame: &[u8]) -> Option<Vec<u8>> {
        if !self.active() {
            return Some(frame.to_vec());
        }
        let s = self.session.as_mut()?;
        match s.decrypt(user_id, media, frame) {
            Ok(v) => Some(v),
            // During transitions unencrypted frames can still arrive.
            Err(_) if s.can_passthrough(user_id) => Some(frame.to_vec()),
            Err(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_passes_media_through() {
        let mut d = Dave::new(1, 2);
        assert!(!d.active());
        assert_eq!(d.encrypt_opus(b"abc").unwrap(), b"abc");
        assert_eq!(d.decrypt(5, MediaType::AUDIO, b"xyz").unwrap(), b"xyz");
    }

    #[test]
    fn epoch_one_sends_key_package() {
        let mut d = Dave::new(1, 2);
        d.on_session_description(1);
        let out = d.on_json(op::DAVE_PREPARE_EPOCH, &json!({ "protocol_version": 1, "epoch": 1 }));
        assert!(matches!(&out[..], [Out::Binary(b)] if b[0] == op::DAVE_MLS_KEY_PACKAGE && b.len() > 1));
    }

    #[test]
    fn transition_ready_only_for_nonzero_ids() {
        let mut d = Dave::new(1, 2);
        d.on_session_description(1);
        assert!(d.on_json(op::DAVE_PREPARE_TRANSITION, &json!({ "transition_id": 0, "protocol_version": 1 })).is_empty());
        let out = d.on_json(op::DAVE_PREPARE_TRANSITION, &json!({ "transition_id": 7, "protocol_version": 1 }));
        assert_eq!(out, vec![Out::Json(json!({ "op": op::DAVE_TRANSITION_READY, "d": { "transition_id": 7 } }))]);
    }
}
