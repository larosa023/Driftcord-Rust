//! Built-in plugins. Ids match Vencord's plugin names.
//!
//! Plugins whose whole job is a UI behavior (e.g. MessageClickActions) have no
//! hooks here; the app checks `registry.is_enabled(id)` where the behavior lives.

use crate::{Category, Decorations, EventCtx, Meta, OptionKind, Outgoing, Plugin, PluginOption};
use parking_lot::RwLock;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;

pub fn all() -> Vec<Arc<dyn Plugin>> {
    vec![
        Arc::new(ClearUrls),
        Arc::new(SilentTyping),
        Arc::new(NoReplyMention),
        Arc::new(Unindent),
        Arc::new(TextReplace::default()),
        Arc::new(MessageLogger::default()),
        Arc::new(NoBlockedMessages),
        Arc::new(VolumeBooster::default()),
        Arc::new(SendTimestamps),
        Arc::new(AnonymiseFileNames),
        Arc::new(SilentMessageToggle),
        Arc::new(UiFlag(meta("ReadAllNotificationsButton", "Read All Notifications Button", "Adds a button above the server list that marks everything as read.", Category::Utility, false))),
        Arc::new(UiFlag(meta("TypingTweaks", "Typing Tweaks", "Shows the avatars of who's typing.", Category::Appearance, false))),
        Arc::new(Translate::default()),
        Arc::new(UiFlag(meta("TypingIndicator", "Typing Indicator", "Shows a typing dot next to channels where someone is typing.", Category::Appearance, false))),
        Arc::new(UiFlag(meta("MessageLinkEmbeds", "Message Link Embeds", "Shows a preview of linked Discord messages.", Category::Chat, false))),
        Arc::new(UiFlag(meta("ServerListIndicators", "Server List Indicators", "Shows how many friends are online under the Home button.", Category::Appearance, false))),
        Arc::new(UiFlag(meta("KeepCurrentChannel", "Keep Current Channel", "Reopens the server and channel you were last in when Driftcord starts.", Category::Utility, true))),
        Arc::new(UiFlag(meta("BetterSessions", "Better Sessions", "Lists your logged-in devices in Settings → Devices and lets you log them out.", Category::Privacy, true))),
        Arc::new(UiFlag(meta("MessageClickActions", "Message Click Actions", "Double-click your own message to edit it, hold Backspace and click to delete.", Category::Chat, true))),
        Arc::new(UiFlag(meta("ShowHiddenChannels", "Show Hidden Channels", "List channels you can't view (greyed out) so you know they exist.", Category::Utility, false))),
        Arc::new(UiFlag(meta("PlatformIndicators", "Platform Indicators", "Show whether people are on desktop, web or mobile.", Category::Appearance, false))),
        Arc::new(UiFlag(meta("CallTimer", "Call Timer", "Show how long you've been in a voice call.", Category::Voice, false))),
        Arc::new(UiFlag(meta("ReverseImageSearch", "Reverse Image Search", "Search images on Google, Yandex or TinEye from the image viewer.", Category::Utility, false))),
        Arc::new(UiFlag(meta("ImageZoom", "Image Zoom", "Click an image in the viewer to zoom in to full size.", Category::Utility, false))),
        Arc::new(UiFlag(meta("PinDMs", "Pin DMs", "Pin direct messages to the top of the DM list.", Category::Utility, false))),
        Arc::new(UiFlag(meta("FriendsSince", "Friends Since", "Show when you became friends on profiles.", Category::Appearance, false))),
        Arc::new(UiFlag(meta("ShowMeYourName", "Show Me Your Name", "Show usernames next to display names.", Category::Appearance, false))),
        Arc::new(UiFlag(meta("CopyUserURLs", "Copy User URLs", "Adds a 'Copy profile link' button to profile cards.", Category::Utility, false))),
        Arc::new(UiFlag(meta("ViewRaw", "View Raw", "Adds a { } button to messages to view and copy their raw content.", Category::Utility, false))),
        Arc::new(UiFlag(meta("NoTypingAnimation", "No Typing Animation", "Stops the bouncing dots in the typing indicator to save CPU.", Category::Appearance, false))),
    ]
}

fn meta(id: &'static str, name: &'static str, description: &'static str, category: Category, default_enabled: bool) -> Meta {
    Meta { id, name, description, category, default_enabled }
}

/// A plugin that only toggles app UI behavior.
pub struct UiFlag(pub Meta);
impl Plugin for UiFlag {
    fn meta(&self) -> Meta {
        self.0.clone()
    }
}

// ── ClearURLs ───────────────────────────────────────────────────────────────

pub struct ClearUrls;

const TRACKING: &[&str] = &[
    "utm_source", "utm_medium", "utm_campaign", "utm_term", "utm_content", "utm_id",
    "fbclid", "gclid", "dclid", "msclkid", "mc_eid", "mc_cid", "igshid", "si", "ref_src",
    "ref_url", "yclid", "_hsenc", "_hsmi", "spm", "share_id", "feature",
];

pub fn clean_url(raw: &str) -> String {
    let Ok(mut u) = url::Url::parse(raw) else { return raw.to_string() };
    let host = u.host_str().unwrap_or_default().to_string();
    let keep: Vec<(String, String)> = u
        .query_pairs()
        .filter(|(k, _)| {
            let k = k.as_ref();
            // YouTube's `si` / `feature` are tracking; elsewhere `feature` may matter.
            if k == "feature" && !host.contains("youtu") {
                return true;
            }
            !TRACKING.contains(&k) && !k.starts_with("utm_")
        })
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    if keep.is_empty() {
        u.set_query(None);
    } else {
        u.query_pairs_mut().clear().extend_pairs(keep);
    }
    u.to_string()
}

impl Plugin for ClearUrls {
    fn meta(&self) -> Meta {
        meta("ClearURLs", "Clear URLs", "Removes tracking parameters from links you send.", Category::Privacy, false)
    }
    fn on_send(&self, msg: &mut Outgoing) -> bool {
        let re = regex::Regex::new(r"https?://[^\s<>]+").unwrap();
        msg.content = re.replace_all(&msg.content, |c: &regex::Captures| clean_url(&c[0])).into_owned();
        true
    }
}

// ── SilentTyping ────────────────────────────────────────────────────────────

pub struct SilentTyping;
impl Plugin for SilentTyping {
    fn meta(&self) -> Meta {
        meta("SilentTyping", "Silent Typing", "Others don't see that you're typing.", Category::Privacy, false)
    }
    fn allow_typing(&self) -> bool {
        false
    }
}

// ── NoReplyMention ──────────────────────────────────────────────────────────

pub struct NoReplyMention;
impl Plugin for NoReplyMention {
    fn meta(&self) -> Meta {
        meta("NoReplyMention", "No Reply Mention", "Replies don't ping the person by default.", Category::Chat, false)
    }
    fn on_send(&self, msg: &mut Outgoing) -> bool {
        if msg.reply_to.is_some() {
            msg.reply_mention = false;
        }
        true
    }
}

// ── Unindent ────────────────────────────────────────────────────────────────

pub struct Unindent;

pub fn unindent_code_blocks(text: &str) -> String {
    let re = regex::Regex::new(r"(?s)```([^\n`]*)\n(.*?)```").unwrap();
    re.replace_all(text, |c: &regex::Captures| {
        let body = &c[2];
        let min = body
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| l.len() - l.trim_start().len())
            .min()
            .unwrap_or(0);
        let fixed: Vec<&str> = body.lines().map(|l| if l.len() >= min { &l[min..] } else { l.trim_start() }).collect();
        format!("```{}\n{}\n```", &c[1], fixed.join("\n").trim_end())
    })
    .into_owned()
}

impl Plugin for Unindent {
    fn meta(&self) -> Meta {
        meta("Unindent", "Unindent", "Removes extra indentation from code blocks you send.", Category::Chat, false)
    }
    fn on_send(&self, msg: &mut Outgoing) -> bool {
        msg.content = unindent_code_blocks(&msg.content);
        true
    }
}

// ── TextReplace ─────────────────────────────────────────────────────────────

#[derive(Default)]
pub struct TextReplace {
    /// (find, replace, is_regex)
    rules: RwLock<Vec<(String, String, bool)>>,
}

impl Plugin for TextReplace {
    fn meta(&self) -> Meta {
        meta("TextReplace", "Text Replace", "Find-and-replace rules applied to messages you send.", Category::Chat, false)
    }
    fn on_send(&self, msg: &mut Outgoing) -> bool {
        for (find, replace, is_regex) in self.rules.read().iter() {
            if find.is_empty() {
                continue;
            }
            if *is_regex {
                if let Ok(re) = regex::Regex::new(find) {
                    msg.content = re.replace_all(&msg.content, replace.as_str()).into_owned();
                }
            } else {
                msg.content = msg.content.replace(find.as_str(), replace);
            }
        }
        true
    }
    fn options(&self) -> Vec<PluginOption> {
        vec![PluginOption {
            key: "rules",
            label: "Rules",
            note: "One per line: find => replace. Start a line with re: for a regex, e.g. re:(\\d+)c => $1°C",
            kind: OptionKind::Text { default: "", multiline: true },
        }]
    }
    fn settings(&self) -> Value {
        let r = self.rules.read();
        let text: Vec<String> = r.iter().map(|(f, t, re)| format!("{}{f} => {t}", if *re { "re:" } else { "" })).collect();
        json!({
            "rules": text.join("\n"),
            "stringRules": r.iter().filter(|x| !x.2).map(|(f, t, _)| json!({ "find": f, "replace": t })).collect::<Vec<_>>(),
            "regexRules": r.iter().filter(|x| x.2).map(|(f, t, _)| json!({ "find": f, "replace": t })).collect::<Vec<_>>(),
        })
    }
    /// Accepts our `rules` text or Vencord's TextReplace settings.
    fn set_settings(&self, v: &Value) {
        let mut out = Vec::new();
        if let Some(text) = v["rules"].as_str() {
            for line in text.lines() {
                let (re, line) = match line.strip_prefix("re:") {
                    Some(rest) => (true, rest),
                    None => (false, line),
                };
                if let Some((f, t)) = line.split_once("=>") {
                    let f = f.trim();
                    if !f.is_empty() {
                        out.push((f.to_string(), t.trim().to_string(), re));
                    }
                }
            }
        } else {
            for (key, is_regex) in [("stringRules", false), ("regexRules", true)] {
                for r in v[key].as_array().into_iter().flatten() {
                    let f = r["find"].as_str().unwrap_or_default().to_string();
                    let t = r["replace"].as_str().unwrap_or_default().to_string();
                    if !f.is_empty() {
                        out.push((f, t, is_regex));
                    }
                }
            }
        }
        *self.rules.write() = out;
    }
}

// ── MessageLogger ───────────────────────────────────────────────────────────

/// Keeps deleted messages visible (marked deleted) and remembers edits.
#[derive(Default)]
pub struct MessageLogger {
    opts: RwLock<Value>,
    deleted: RwLock<std::collections::HashSet<dc_core::Snowflake>>,
    edits: RwLock<HashMap<dc_core::Snowflake, Vec<String>>>,
    /// Last known content, so we can record what an edit replaced.
    last: RwLock<HashMap<dc_core::Snowflake, String>>,
}

impl Plugin for MessageLogger {
    fn meta(&self) -> Meta {
        meta("MessageLogger", "Message Logger", "Keeps deleted messages visible and shows edit history.", Category::Chat, false)
    }
    fn options(&self) -> Vec<PluginOption> {
        vec![
            PluginOption { key: "logDeletes", label: "Keep deleted messages", note: "", kind: OptionKind::Bool(true) },
            PluginOption { key: "logEdits", label: "Show edit history", note: "", kind: OptionKind::Bool(true) },
            PluginOption { key: "ignoreSelf", label: "Ignore my own messages", note: "", kind: OptionKind::Bool(false) },
        ]
    }
    fn settings(&self) -> Value {
        self.opts.read().clone()
    }
    fn set_settings(&self, v: &Value) {
        *self.opts.write() = v.clone();
    }
    fn on_event(&self, name: &str, data: &mut Value, _ctx: &EventCtx) -> bool {
        let opt = |k: &str, d: bool| self.opts.read()[k].as_bool().unwrap_or(d);
        let id = || serde_json::from_value::<dc_core::Snowflake>(data["id"].clone()).ok();
        if !opt("logDeletes", true) && name.starts_with("MESSAGE_DELETE") {
            return true;
        }
        match name {
            "MESSAGE_CREATE" => {
                if let (Some(id), Some(c)) = (id(), data["content"].as_str()) {
                    self.last.write().insert(id, c.to_string());
                }
                true
            }
            "MESSAGE_UPDATE" => {
                if let (Some(id), Some(new)) = (id(), data["content"].as_str()) {
                    let mut last = self.last.write();
                    if let Some(old) = last.insert(id, new.to_string()) {
                        if old != new {
                            self.edits.write().entry(id).or_default().push(old);
                        }
                    }
                }
                true
            }
            "MESSAGE_DELETE" => {
                if let Some(id) = id() {
                    self.deleted.write().insert(id);
                }
                false // keep it in the store
            }
            "MESSAGE_DELETE_BULK" => {
                for v in data["ids"].as_array().into_iter().flatten() {
                    if let Ok(id) = serde_json::from_value(v.clone()) {
                        self.deleted.write().insert(id);
                    }
                }
                false
            }
            _ => true,
        }
    }
    fn decorate(&self, msg: &dc_core::Message, ctx: &EventCtx, out: &mut Decorations) {
        let opt = |k: &str, d: bool| self.opts.read()[k].as_bool().unwrap_or(d);
        if opt("ignoreSelf", false) && ctx.me == Some(msg.author.id) {
            return;
        }
        out.deleted |= self.deleted.read().contains(&msg.id);
        if opt("logEdits", true) {
            if let Some(h) = self.edits.read().get(&msg.id) {
                out.edit_history = h.clone();
            }
        }
    }
}

// ── NoBlockedMessages ───────────────────────────────────────────────────────

pub struct NoBlockedMessages;
impl Plugin for NoBlockedMessages {
    fn meta(&self) -> Meta {
        meta("NoBlockedMessages", "No Blocked Messages", "Hides messages from blocked users entirely.", Category::Chat, false)
    }
    fn decorate(&self, msg: &dc_core::Message, ctx: &EventCtx, out: &mut Decorations) {
        if ctx.blocked.contains(&msg.author.id) {
            out.hidden = true;
        }
    }
}

// ── VolumeBooster ───────────────────────────────────────────────────────────

#[derive(Default)]
pub struct VolumeBooster {
    max: RwLock<Option<u32>>,
}
impl Plugin for VolumeBooster {
    fn meta(&self) -> Meta {
        meta("VolumeBooster", "Volume Booster", "Lets you turn people up past 200%.", Category::Voice, false)
    }
    fn options(&self) -> Vec<PluginOption> {
        vec![PluginOption { key: "max", label: "Maximum volume", note: "", kind: OptionKind::Choice(vec![("300", "300%"), ("500", "500%"), ("1000", "1000%")], "500") }]
    }
    fn settings(&self) -> Value {
        match *self.max.read() {
            Some(m) => json!({ "max": m.to_string() }),
            None => Value::Null,
        }
    }
    fn set_settings(&self, v: &Value) {
        *self.max.write() = v["max"].as_str().and_then(|m| m.parse().ok());
    }
    fn max_user_volume(&self) -> Option<u32> {
        Some(self.max.read().unwrap_or(500))
    }
}

// ── Translate ───────────────────────────────────────────────────────────────

#[derive(Default)]
pub struct Translate {
    target: RwLock<Option<String>>,
}

impl Plugin for Translate {
    fn meta(&self) -> Meta {
        meta("Translate", "Translate", "Adds Translate to message menus (Google Translate).", Category::Utility, false)
    }
    fn options(&self) -> Vec<PluginOption> {
        vec![PluginOption {
            key: "target",
            label: "Translate into",
            note: "",
            kind: OptionKind::Choice(
                vec![("en", "English"), ("es", "Spanish"), ("fr", "French"), ("de", "German"), ("it", "Italian"), ("pt", "Portuguese"), ("ru", "Russian"), ("ja", "Japanese"), ("ko", "Korean"), ("zh-CN", "Chinese")],
                "en",
            ),
        }]
    }
    fn settings(&self) -> Value {
        match self.target.read().as_ref() {
            Some(t) => json!({ "target": t }),
            None => Value::Null,
        }
    }
    fn set_settings(&self, v: &Value) {
        *self.target.write() = v["target"].as_str().map(String::from);
    }
}

// ── SendTimestamps ──────────────────────────────────────────────────────────

pub struct SendTimestamps;

/// Turn `[3:30pm]` / `[15:30]` into Discord timestamps (today, local time).
pub fn convert_timestamps(text: &str) -> String {
    use chrono::{Local, NaiveTime, TimeZone};
    let re = regex::Regex::new(r"(?i)\[(\d{1,2}):(\d{2})\s*(am|pm)?\]").unwrap();
    re.replace_all(text, |c: &regex::Captures| {
        let mut h: u32 = c[1].parse().unwrap_or(0);
        let m: u32 = c[2].parse().unwrap_or(0);
        match c.get(3).map(|x| x.as_str().to_ascii_lowercase()) {
            Some(ref p) if p == "pm" && h < 12 => h += 12,
            Some(ref p) if p == "am" && h == 12 => h = 0,
            _ => {}
        }
        let Some(t) = NaiveTime::from_hms_opt(h, m, 0) else { return c[0].to_string() };
        let today = Local::now().date_naive().and_time(t);
        match Local.from_local_datetime(&today).single() {
            Some(dt) => format!("<t:{}:t>", dt.timestamp()),
            None => c[0].to_string(),
        }
    })
    .into_owned()
}

impl Plugin for SendTimestamps {
    fn meta(&self) -> Meta {
        meta("SendTimestamps", "Send Timestamps", "Type [3:30pm] to send a time everyone sees in their own time zone.", Category::Chat, false)
    }
    fn on_send(&self, msg: &mut Outgoing) -> bool {
        msg.content = convert_timestamps(&msg.content);
        true
    }
}

// ── AnonymiseFileNames ──────────────────────────────────────────────────────

pub struct AnonymiseFileNames;
impl Plugin for AnonymiseFileNames {
    fn meta(&self) -> Meta {
        meta("AnonymiseFileNames", "Anonymise File Names", "Uploads get random file names (keeps the extension).", Category::Privacy, false)
    }
    fn upload_name(&self, name: &str) -> Option<String> {
        use rand::Rng;
        let ext = name.rsplit_once('.').map(|(_, e)| format!(".{e}")).unwrap_or_default();
        let id: String = rand::thread_rng().sample_iter(&rand::distributions::Alphanumeric).take(8).map(char::from).collect();
        Some(format!("{id}{ext}"))
    }
}

// ── SilentMessageToggle ─────────────────────────────────────────────────────

pub struct SilentMessageToggle;
impl Plugin for SilentMessageToggle {
    fn meta(&self) -> Meta {
        meta("SilentMessageToggle", "Silent Messages", "Sends your messages as @silent so they don't push notifications.", Category::Chat, false)
    }
    fn on_send(&self, msg: &mut Outgoing) -> bool {
        msg.silent = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clears_tracking() {
        assert_eq!(clean_url("https://youtu.be/abc?si=xyz"), "https://youtu.be/abc");
        assert_eq!(
            clean_url("https://shop.example.com/p?id=5&utm_source=x&fbclid=y"),
            "https://shop.example.com/p?id=5"
        );
        let mut m = Outgoing { content: "look https://a.com/x?utm_campaign=q ok".into(), ..Default::default() };
        ClearUrls.on_send(&mut m);
        assert_eq!(m.content, "look https://a.com/x ok");
    }

    #[test]
    fn timestamps_and_file_names() {
        let out = convert_timestamps("meet at [3:30pm] ok");
        assert!(out.starts_with("meet at <t:") && out.ends_with(":t> ok"), "{out}");
        assert_eq!(convert_timestamps("[99:99]"), "[99:99]");
        let n = AnonymiseFileNames.upload_name("secret photo.png").unwrap();
        assert!(n.ends_with(".png") && n.len() == 12);
    }

    #[test]
    fn unindents() {
        let s = "```rs\n    fn a() {\n        b();\n    }\n```";
        assert_eq!(unindent_code_blocks(s), "```rs\nfn a() {\n    b();\n}\n```");
    }

    #[test]
    fn text_replace_vencord_settings() {
        let p = TextReplace::default();
        p.set_settings(&json!({ "stringRules": [{ "find": "brb", "replace": "be right back" }], "regexRules": [{ "find": "(\\d+)c", "replace": "${1}°C" }] }));
        let mut m = Outgoing { content: "brb, it's 20c".into(), ..Default::default() };
        p.on_send(&mut m);
        assert_eq!(m.content, "be right back, it's 20°C");
    }

    #[test]
    fn logger_keeps_deleted_and_edits() {
        let p = MessageLogger::default();
        let ctx = EventCtx::default();
        p.on_event("MESSAGE_CREATE", &mut json!({ "id": "5", "content": "first" }), &ctx);
        p.on_event("MESSAGE_UPDATE", &mut json!({ "id": "5", "content": "second" }), &ctx);
        assert!(!p.on_event("MESSAGE_DELETE", &mut json!({ "id": "5", "channel_id": "1" }), &ctx));
        let msg = dc_core::Message { id: dc_core::Snowflake(5), ..Default::default() };
        let mut d = Decorations::default();
        p.decorate(&msg, &ctx, &mut d);
        assert!(d.deleted);
        assert_eq!(d.edit_history, vec!["first".to_string()]);
    }
}
