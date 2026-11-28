//! App settings saved to %APPDATA%\Driftcord-Rust.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("Driftcord-Rust")
}

pub fn themes_dir() -> PathBuf {
    data_dir().join("themes")
}

pub fn plugins_file() -> PathBuf {
    data_dir().join("plugins.json")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default)]
    pub accent: Option<String>,
    #[serde(default = "default_true")]
    pub auto_update: bool,
    #[serde(default = "default_scale")]
    pub ui_scale: f32,
    #[serde(default)]
    pub compact: bool,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default)]
    pub start_with_windows: bool,
    #[serde(default = "default_true")]
    pub noise_suppression: bool,
    /// Push-to-talk key (Windows virtual-key code); None = voice activity.
    #[serde(default)]
    pub ptt_key: Option<u32>,
    #[serde(default = "default_sensitivity")]
    pub sensitivity: f32,
    #[serde(default)]
    pub user_volumes: std::collections::HashMap<String, u32>,
    /// Last window position and size: [x, y, width, height], and maximized.
    #[serde(default)]
    pub window: Option<[f32; 4]>,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub pinned_dms: Vec<String>,
    #[serde(default)]
    pub camera: usize,
    #[serde(default)]
    pub developer_mode: bool,
    #[serde(default = "default_true")]
    pub desktop_notifications: bool,
    #[serde(default = "default_true")]
    pub sounds: bool,
    /// online / idle / dnd / invisible
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub custom_status: String,
    // ── Chat ──
    #[serde(default)]
    pub time_24h: bool,
    #[serde(default = "default_true")]
    pub show_embeds: bool,
    #[serde(default = "default_true")]
    pub inline_media: bool,
    #[serde(default = "default_true")]
    pub show_reactions: bool,
    #[serde(default)]
    pub reveal_spoilers: bool,
    #[serde(default = "default_true")]
    pub convert_emoticons: bool,
    #[serde(default = "default_true")]
    pub animate_emoji: bool,
    #[serde(default = "default_true")]
    pub role_colors: bool,
    #[serde(default = "default_true")]
    pub show_typing: bool,
    /// Chat text size in px (12–20).
    #[serde(default = "default_chat_size")]
    pub chat_font_size: f32,
    /// Gap between message groups in px.
    #[serde(default = "default_spacing")]
    pub message_spacing: f32,
    // ── Accessibility ──
    #[serde(default)]
    pub reduce_motion: bool,
    #[serde(default)]
    pub underline_links: bool,
    // ── Streamer mode ──
    #[serde(default)]
    pub streamer_mode: bool,
    // ── Notifications ──
    #[serde(default = "default_true")]
    pub message_sound: bool,
    #[serde(default = "default_true")]
    pub voice_sounds: bool,
    #[serde(default)]
    pub notify_all_dms_only: bool,
    // ── Layout ──
    #[serde(default = "default_true")]
    pub show_member_list: bool,
    #[serde(default)]
    pub hide_muted_channels: bool,
    /// server id → last channel id (KeepCurrentChannel plugin)
    #[serde(default)]
    pub last_channels: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub last_guild: Option<String>,
    #[serde(default)]
    pub input_device: Option<String>,
    #[serde(default)]
    pub output_device: Option<String>,
}

fn default_theme() -> String {
    "drift".into()
}
fn default_true() -> bool {
    true
}
fn default_status() -> String {
    "online".into()
}
fn default_chat_size() -> f32 {
    15.0
}
fn default_spacing() -> f32 {
    16.0
}
fn default_sensitivity() -> f32 {
    0.01
}
fn default_scale() -> f32 {
    1.0
}

impl Default for Settings {
    fn default() -> Self {
        serde_json::from_str("{}").expect("defaults")
    }
}

impl Settings {
    pub(crate) fn path() -> PathBuf {
        data_dir().join("settings.json")
    }

    fn cache() -> &'static parking_lot::RwLock<Settings> {
        static CACHE: std::sync::OnceLock<parking_lot::RwLock<Settings>> = std::sync::OnceLock::new();
        CACHE.get_or_init(|| {
            let s = std::fs::read_to_string(Settings::path())
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default();
            parking_lot::RwLock::new(s)
        })
    }

    /// Current settings (read from disk once, then kept in memory).
    pub fn load() -> Self {
        Self::cache().read().clone()
    }

    /// Change settings in place and save.
    pub fn update(f: impl FnOnce(&mut Settings)) {
        let mut s = Self::load();
        f(&mut s);
        s.save();
    }

    /// Read one value without cloning everything.
    pub fn with<R>(f: impl FnOnce(&Settings) -> R) -> R {
        f(&Self::cache().read())
    }

    pub fn save(&self) {
        *Self::cache().write() = self.clone();
        let _ = std::fs::create_dir_all(data_dir());
        if let Ok(t) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(Self::path(), t);
        }
    }
}
