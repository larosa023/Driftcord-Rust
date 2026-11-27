//! Native plugins. Vencord plugins can't run here (they patch Discord's web
//! code), so each one is re-implemented in Rust behind [`Plugin`].
//!
//! Every plugin is off by default unless marked otherwise, can be toggled
//! individually, and a master switch turns them all off at once.

pub mod plugins;
pub mod vencord;

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Category {
    Chat,
    Privacy,
    Appearance,
    Voice,
    Utility,
}

#[derive(Debug, Clone, Serialize)]
pub struct Meta {
    /// Matches the Vencord plugin name so settings import lines up.
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub category: Category,
    pub default_enabled: bool,
}

/// Context handed to send hooks.
#[derive(Debug, Clone, Default)]
pub struct Outgoing {
    pub content: String,
    pub reply_to: Option<dc_core::Snowflake>,
    /// Ping the author of the message being replied to.
    pub reply_mention: bool,
    /// Send as @silent (no push notifications).
    pub silent: bool,
}

/// Extra rendering hints plugins attach to a message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Decorations {
    pub hidden: bool,
    pub deleted: bool,
    /// Previous versions of an edited message, oldest first.
    pub edit_history: Vec<String>,
    pub badges: Vec<String>,
}

pub trait Plugin: Send + Sync {
    fn meta(&self) -> Meta;

    /// Inspect/modify an incoming gateway event. Return `false` to swallow it.
    fn on_event(&self, _name: &str, _data: &mut Value, _ctx: &EventCtx) -> bool {
        true
    }
    /// Change an outgoing message. Return `false` to cancel sending.
    fn on_send(&self, _msg: &mut Outgoing) -> bool {
        true
    }
    /// Whether "user is typing" should be sent.
    fn allow_typing(&self) -> bool {
        true
    }
    fn decorate(&self, _msg: &dc_core::Message, _ctx: &EventCtx, _out: &mut Decorations) {}
    /// Rename an uploaded file before sending.
    fn upload_name(&self, name: &str) -> Option<String> {
        let _ = name;
        None
    }
    /// Max per-user volume in percent (voice plugins raise it).
    fn max_user_volume(&self) -> Option<u32> {
        None
    }
    fn settings(&self) -> Value {
        Value::Null
    }
    fn set_settings(&self, _v: &Value) {}
}

/// Read-only facts plugins may need.
#[derive(Debug, Clone, Default)]
pub struct EventCtx {
    pub blocked: HashSet<dc_core::Snowflake>,
    pub me: Option<dc_core::Snowflake>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default = "yes")]
    pub master: bool,
    #[serde(default)]
    pub enabled: HashMap<String, bool>,
    #[serde(default)]
    pub settings: HashMap<String, Value>,
}

fn yes() -> bool {
    true
}

pub struct Registry {
    plugins: Vec<Arc<dyn Plugin>>,
    saved: RwLock<Saved>,
    ctx: RwLock<EventCtx>,
    path: Option<PathBuf>,
}

impl Registry {
    pub fn new(path: Option<PathBuf>) -> Arc<Self> {
        let saved: Saved = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Saved { master: true, ..Default::default() });
        let plugins = plugins::all();
        for p in &plugins {
            if let Some(s) = saved.settings.get(p.meta().id) {
                p.set_settings(s);
            }
        }
        Arc::new(Self { plugins, saved: RwLock::new(saved), ctx: RwLock::default(), path })
    }

    pub fn list(&self) -> Vec<(Meta, bool)> {
        self.plugins.iter().map(|p| (p.meta(), self.is_enabled(p.meta().id))).collect()
    }

    pub fn master(&self) -> bool {
        self.saved.read().master
    }

    pub fn set_master(&self, on: bool) {
        self.saved.write().master = on;
        self.save();
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        let s = self.saved.read();
        if !s.master {
            return false;
        }
        match s.enabled.get(id) {
            Some(v) => *v,
            None => self.plugins.iter().any(|p| p.meta().id == id && p.meta().default_enabled),
        }
    }

    pub fn set_enabled(&self, id: &str, on: bool) {
        self.saved.write().enabled.insert(id.to_string(), on);
        self.save();
    }

    pub fn set_settings(&self, id: &str, v: Value) {
        if let Some(p) = self.plugins.iter().find(|p| p.meta().id == id) {
            p.set_settings(&v);
        }
        self.saved.write().settings.insert(id.to_string(), v);
        self.save();
    }

    pub fn set_context(&self, ctx: EventCtx) {
        *self.ctx.write() = ctx;
    }

    fn active(&self) -> impl Iterator<Item = &Arc<dyn Plugin>> {
        self.plugins.iter().filter(|p| self.is_enabled(p.meta().id))
    }

    pub fn before_send(&self, msg: &mut Outgoing) -> bool {
        self.active().all(|p| p.on_send(msg))
    }

    pub fn allow_typing(&self) -> bool {
        self.active().all(|p| p.allow_typing())
    }

    pub fn decorate(&self, msg: &dc_core::Message) -> Decorations {
        let ctx = self.ctx.read().clone();
        let mut d = Decorations::default();
        for p in self.active() {
            p.decorate(msg, &ctx, &mut d);
        }
        d
    }

    pub fn upload_name(&self, name: &str) -> String {
        self.active().find_map(|p| p.upload_name(name)).unwrap_or_else(|| name.to_string())
    }

    pub fn max_user_volume(&self) -> u32 {
        self.active().filter_map(|p| p.max_user_volume()).max().unwrap_or(200)
    }

    /// Import a Vencord/Equicord `settings.json`. Returns how many plugins matched.
    pub fn import_vencord(&self, json: &str) -> Result<usize, String> {
        let found = vencord::parse_settings(json)?;
        let mut n = 0;
        for (id, on, settings) in found {
            if self.plugins.iter().any(|p| p.meta().id == id) {
                self.saved.write().enabled.insert(id.clone(), on);
                if let Some(s) = settings {
                    self.set_settings(&id, s);
                }
                n += 1;
            }
        }
        self.save();
        Ok(n)
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        let mut s = self.saved.read().clone();
        for p in &self.plugins {
            let v = p.settings();
            if !v.is_null() {
                s.settings.insert(p.meta().id.to_string(), v);
            }
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(text) = serde_json::to_string_pretty(&s) {
            let _ = std::fs::write(path, text);
        }
    }
}

impl dc_core::EventFilter for Registry {
    fn on_event(&self, name: &str, data: &mut Value) -> bool {
        let ctx = self.ctx.read().clone();
        self.active().all(|p| p.on_event(name, data, &ctx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_switch_disables_everything() {
        let r = Registry::new(None);
        r.set_enabled("ClearURLs", true);
        assert!(r.is_enabled("ClearURLs"));
        r.set_master(false);
        assert!(!r.is_enabled("ClearURLs"));
        assert!(!r.is_enabled("MessageClickActions"));
    }

    #[test]
    fn defaults_match_meta() {
        let r = Registry::new(None);
        assert!(r.is_enabled("MessageClickActions"));
        assert!(!r.is_enabled("SilentTyping"));
    }

    #[test]
    fn persists_toggles() {
        let path = std::env::temp_dir().join(format!("dc-plugins-{}.json", std::process::id()));
        {
            let r = Registry::new(Some(path.clone()));
            r.set_enabled("SilentTyping", true);
        }
        let r = Registry::new(Some(path.clone()));
        assert!(r.is_enabled("SilentTyping"));
        assert!(!r.allow_typing());
        std::fs::remove_file(path).ok();
    }
}
