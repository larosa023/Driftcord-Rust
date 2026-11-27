//! H.264 over RTP (RFC 6184): packetizing encoded frames for Go Live and
//! reassembling them when watching.

use crate::rtp::RTP_HEADER_LEN;
use std::collections::HashMap;

pub const H264_PAYLOAD_TYPE: u8 = 101;
/// Keep packets under typical path MTU after encryption overhead.
pub const MAX_PAYLOAD: usize = 1100;
pub const VIDEO_CLOCK: u32 = 90_000;

/// Split an Annex-B byte stream into NAL units (without start codes).
pub fn split_nals(stream: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= stream.len() {
        if stream[i] == 0 && stream[i + 1] == 0 && stream[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (k, &s) in starts.iter().enumerate() {
        let mut e = starts.get(k + 1).map(|n| n - 3).unwrap_or(stream.len());
        // A 4-byte start code leaves a trailing zero on the previous NAL.
        while e > s && k + 1 < starts.len() && stream[e - 1] == 0 {
            e -= 1;
        }
        if e > s {
            out.push(&stream[s..e]);
        }
    }
    out
}

pub fn video_rtp_header(seq: u16, ts: u32, ssrc: u32, marker: bool) -> [u8; RTP_HEADER_LEN] {
    let mut h = [0u8; RTP_HEADER_LEN];
    h[0] = 0x80;
    h[1] = H264_PAYLOAD_TYPE | if marker { 0x80 } else { 0 };
    h[2..4].copy_from_slice(&seq.to_be_bytes());
    h[4..8].copy_from_slice(&ts.to_be_bytes());
    h[8..12].copy_from_slice(&ssrc.to_be_bytes());
    h
}

/// RTP payloads for one access unit, with the marker flag for each.
pub fn packetize(access_unit: &[u8]) -> Vec<(Vec<u8>, bool)> {
    let nals = split_nals(access_unit);
    let mut out = Vec::new();
    let count = nals.len();
    for (i, nal) in nals.into_iter().enumerate() {
        let last_nal = i + 1 == count;
        if nal.len() <= MAX_PAYLOAD {
            out.push((nal.to_vec(), last_nal));
            continue;
        }
        // FU-A
        let header = nal[0];
        let indicator = (header & 0xE0) | 28;
        let kind = header & 0x1F;
        let body = &nal[1..];
        let chunks: Vec<&[u8]> = body.chunks(MAX_PAYLOAD - 2).collect();
        let n = chunks.len();
        for (j, chunk) in chunks.into_iter().enumerate() {
            let mut fu = kind;
            if j == 0 {
                fu |= 0x80;
            }
            if j + 1 == n {
                fu |= 0x40;
            }
            let mut p = Vec::with_capacity(chunk.len() + 2);
            p.push(indicator);
            p.push(fu);
            p.extend_from_slice(chunk);
            out.push((p, last_nal && j + 1 == n));
        }
    }
    out
}

/// Reassembles access units per sender (SSRC).
#[derive(Default)]
pub struct Depacketizer {
    streams: HashMap<u32, Partial>,
}

#[derive(Default)]
struct Partial {
    ts: Option<u32>,
    data: Vec<u8>,
    fu: Option<Vec<u8>>,
    last_seq: Option<u16>,
    broken: bool,
}

impl Depacketizer {
    /// Feed one RTP payload. Returns a complete Annex-B access unit on the
    /// packet carrying the marker bit (if nothing was lost).
    pub fn push(&mut self, ssrc: u32, seq: u16, ts: u32, marker: bool, payload: &[u8]) -> Option<Vec<u8>> {
        let p = self.streams.entry(ssrc).or_default();
        if p.ts != Some(ts) {
            p.ts = Some(ts);
            p.data.clear();
            p.fu = None;
            p.broken = false;
        } else if p.last_seq.is_some_and(|l| l.wrapping_add(1) != seq) {
            p.broken = true;
        }
        p.last_seq = Some(seq);
        if payload.is_empty() {
            return None;
        }
        match payload[0] & 0x1F {
            1..=23 => {
                p.data.extend_from_slice(&[0, 0, 0, 1]);
                p.data.extend_from_slice(payload);
            }
            24 => {
                // STAP-A: [size u16][nal]...
                let mut i = 1;
                while i + 2 <= payload.len() {
                    let len = u16::from_be_bytes([payload[i], payload[i + 1]]) as usize;
                    i += 2;
                    if i + len > payload.len() {
                        p.broken = true;
                        break;
                    }
                    p.data.extend_from_slice(&[0, 0, 0, 1]);
                    p.data.extend_from_slice(&payload[i..i + len]);
                    i += len;
                }
            }
            28 if payload.len() >= 2 => {
                let fu = payload[1];
                if fu & 0x80 != 0 {
                    let mut nal = vec![(payload[0] & 0xE0) | (fu & 0x1F)];
                    nal.extend_from_slice(&payload[2..]);
                    p.fu = Some(nal);
                } else if let Some(nal) = p.fu.as_mut() {
                    nal.extend_from_slice(&payload[2..]);
                } else {
                    p.broken = true;
                }
                if fu & 0x40 != 0 {
                    if let Some(nal) = p.fu.take() {
                        p.data.extend_from_slice(&[0, 0, 0, 1]);
                        p.data.extend_from_slice(&nal);
                    }
                }
            }
            _ => {}
        }
        if marker {
            let done = std::mem::take(&mut p.data);
            p.ts = None;
            if !p.broken && !done.is_empty() {
                return Some(done);
            }
        }
        None
    }

    pub fn remove(&mut self, ssrc: u32) {
        self.streams.remove(&ssrc);
    }
}

/// Does this access unit contain a keyframe (IDR)?
pub fn is_keyframe(access_unit: &[u8]) -> bool {
    split_nals(access_unit).iter().any(|n| n[0] & 0x1F == 5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn au(sizes: &[(u8, usize)]) -> Vec<u8> {
        let mut v = Vec::new();
        for (kind, len) in sizes {
            v.extend_from_slice(&[0, 0, 0, 1, 0x60 | kind]);
            v.extend((0..*len).map(|i| (i % 251) as u8 + 1));
        }
        v
    }

    #[test]
    fn splits_three_and_four_byte_start_codes() {
        let s = [0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3];
        let n = split_nals(&s);
        assert_eq!(n, vec![&[0x67, 1, 2][..], &[0x68, 3][..]]);
    }

    #[test]
    fn packetize_roundtrip_with_fragmentation() {
        let frame = au(&[(7, 20), (8, 4), (5, 5000)]);
        let pkts = packetize(&frame);
        assert!(pkts.len() > 3);
        assert!(pkts.last().unwrap().1);
        assert!(pkts[..pkts.len() - 1].iter().all(|(_, m)| !m));
        assert!(pkts.iter().all(|(p, _)| p.len() <= MAX_PAYLOAD));
        let mut d = Depacketizer::default();
        let mut got = None;
        for (i, (p, m)) in pkts.iter().enumerate() {
            got = d.push(7, i as u16, 1000, *m, p);
        }
        assert_eq!(got.unwrap(), frame);
        assert!(is_keyframe(&frame));
    }

    #[test]
    fn lost_packet_drops_frame() {
        let frame = au(&[(5, 5000)]);
        let pkts = packetize(&frame);
        let mut d = Depacketizer::default();
        let mut got = None;
        for (i, (p, m)) in pkts.iter().enumerate() {
            if i == 1 {
                continue;
            }
            got = d.push(7, i as u16, 1000, *m, p);
        }
        assert!(got.is_none());
    }
}
