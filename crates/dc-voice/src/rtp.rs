//! UDP IP discovery, RTP framing and `aead_xchacha20_poly1305_rtpsize`.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};

pub const OPUS_PAYLOAD_TYPE: u8 = 0x78;
pub const RTP_HEADER_LEN: usize = 12;

/// 74-byte IP discovery request.
pub fn ip_discovery_request(ssrc: u32) -> [u8; 74] {
    let mut p = [0u8; 74];
    p[0..2].copy_from_slice(&1u16.to_be_bytes());
    p[2..4].copy_from_slice(&70u16.to_be_bytes());
    p[4..8].copy_from_slice(&ssrc.to_be_bytes());
    p
}

/// Parse the response into (external ip, port).
pub fn ip_discovery_response(p: &[u8]) -> Option<(String, u16)> {
    if p.len() < 74 || u16::from_be_bytes([p[0], p[1]]) != 2 {
        return None;
    }
    let addr = &p[8..72];
    let end = addr.iter().position(|b| *b == 0).unwrap_or(addr.len());
    let ip = std::str::from_utf8(&addr[..end]).ok()?.to_string();
    let port = u16::from_be_bytes([p[72], p[73]]);
    Some((ip, port))
}

pub fn rtp_header(seq: u16, timestamp: u32, ssrc: u32) -> [u8; RTP_HEADER_LEN] {
    let mut h = [0u8; RTP_HEADER_LEN];
    h[0] = 0x80;
    h[1] = OPUS_PAYLOAD_TYPE;
    h[2..4].copy_from_slice(&seq.to_be_bytes());
    h[4..8].copy_from_slice(&timestamp.to_be_bytes());
    h[8..12].copy_from_slice(&ssrc.to_be_bytes());
    h
}

/// Transport encryption for one connection.
pub struct Crypto {
    cipher: XChaCha20Poly1305,
    counter: u32,
}

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("packet too short")]
    Short,
    #[error("decryption failed")]
    Auth,
}

impl Crypto {
    pub fn new(secret_key: &[u8; 32]) -> Self {
        Self { cipher: XChaCha20Poly1305::new(secret_key.into()), counter: 0 }
    }

    fn nonce(counter: u32) -> XNonce {
        let mut n = [0u8; 24];
        n[..4].copy_from_slice(&counter.to_be_bytes());
        n.into()
    }

    /// Length of the unencrypted part of an RTP packet in rtpsize modes:
    /// the fixed header, CSRCs, and the 4-byte extension header if present.
    pub fn header_len(packet: &[u8]) -> usize {
        let cc = (packet[0] & 0x0f) as usize;
        let ext = packet[0] & 0x10 != 0;
        RTP_HEADER_LEN + cc * 4 + if ext { 4 } else { 0 }
    }

    /// header || ciphertext+tag || 4-byte nonce counter
    pub fn seal(&mut self, header: &[u8], payload: &[u8]) -> Vec<u8> {
        let counter = self.counter;
        self.counter = self.counter.wrapping_add(1);
        let ct = self
            .cipher
            .encrypt(&Self::nonce(counter), Payload { msg: payload, aad: header })
            .expect("encryption cannot fail");
        let mut out = Vec::with_capacity(header.len() + ct.len() + 4);
        out.extend_from_slice(header);
        out.extend_from_slice(&ct);
        out.extend_from_slice(&counter.to_be_bytes());
        out
    }

    /// Returns the decrypted payload (still including any RTP extension body).
    pub fn open(&self, packet: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if packet.len() < RTP_HEADER_LEN + 4 + 16 {
            return Err(CryptoError::Short);
        }
        let hl = Self::header_len(packet);
        if packet.len() < hl + 4 + 16 {
            return Err(CryptoError::Short);
        }
        let (body, n) = packet.split_at(packet.len() - 4);
        let counter = u32::from_be_bytes([n[0], n[1], n[2], n[3]]);
        self.cipher
            .decrypt(&Self::nonce(counter), Payload { msg: &body[hl..], aad: &body[..hl] })
            .map_err(|_| CryptoError::Auth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ip_discovery_roundtrip() {
        let req = ip_discovery_request(42);
        assert_eq!(&req[4..8], &42u32.to_be_bytes());
        let mut resp = req;
        resp[1] = 2;
        resp[8..17].copy_from_slice(b"203.0.113");
        resp[72..74].copy_from_slice(&50000u16.to_be_bytes());
        assert_eq!(ip_discovery_response(&resp), Some(("203.0.113".into(), 50000)));
    }

    #[test]
    fn seal_open_roundtrip() {
        let key = [7u8; 32];
        let mut tx = Crypto::new(&key);
        let rx = Crypto::new(&key);
        let h = rtp_header(1, 960, 99);
        let pkt = tx.seal(&h, b"opus-frame");
        assert_eq!(rx.open(&pkt).unwrap(), b"opus-frame");
        let mut bad = pkt.clone();
        bad[RTP_HEADER_LEN] ^= 1;
        assert!(rx.open(&bad).is_err());
        // Counter advances per packet.
        let pkt2 = tx.seal(&h, b"x");
        assert_eq!(&pkt2[pkt2.len() - 4..], &1u32.to_be_bytes());
    }
}
