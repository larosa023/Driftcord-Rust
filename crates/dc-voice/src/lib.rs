//! Voice transport. This crate owns the wire formats: voice gateway opcodes,
//! UDP IP discovery, RTP packets and transport encryption. Audio capture/
//! playback (WASAPI + Opus), DAVE end-to-end encryption (`davey`) and video
//! sit on top of these.

pub mod gateway;
pub mod rtp;

pub use gateway::*;
pub use rtp::*;
