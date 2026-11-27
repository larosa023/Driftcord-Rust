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
    fn path() -> PathBuf {
        data_dir().join("settings.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(data_dir());
        if let Ok(t) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(Self::path(), t);
        }
    }
}
