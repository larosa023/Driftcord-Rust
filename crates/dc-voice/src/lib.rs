//! Voice: voice gateway, UDP/RTP transport encryption, DAVE end-to-end
//! encryption, Opus, and audio devices.

pub mod audio;
pub mod connection;
pub mod dave;
pub mod gateway;
pub mod rtp;
pub mod screen;
pub mod video;

pub use connection::{connect, Media, Status, VoiceHandle};
pub use gateway::VoiceServer;
