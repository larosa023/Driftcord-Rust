//! HTTP API client. Respects per-route and global rate limits so the account
//! never looks like it's hammering the API.

use crate::identity::{user_agent, SuperProperties};
use crate::model::*;
use parking_lot::Mutex;
use reqwest::{header, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const API_BASE: &str = "https://discord.com/api/v9";

#[derive(Debug, thiserror::Error)]
pub enum RestError {
    #[error("network error: {0}")]
    Http(#[from] reqwest::Error),
    #[error("Discord returned {status}: {body}")]
    Api { status: u16, body: Value },
    #[error("bad response: {0}")]
    Decode(#[from] serde_json::Error),
}

impl RestError {
    /// Discord's JSON error body, if any.
    pub fn body(&self) -> Option<&Value> {
        match self {
            RestError::Api { body, .. } => Some(body),
            _ => None,
        }
    }
}

/// Tracks when each bucket may be used again.
#[derive(Default)]
struct Limits {
    /// route key -> bucket id (learned from `X-RateLimit-Bucket`)
    route_bucket: HashMap<String, String>,
    /// bucket id (or route key before learned) -> blocked until
    until: HashMap<String, Instant>,
    global_until: Option<Instant>,
}

impl Limits {
    fn wait_for(&self, route: &str) -> Option<Duration> {
        let now = Instant::now();
        let key = self.route_bucket.get(route).map(String::as_str).unwrap_or(route);
        let mut wait = self.until.get(key).copied();
        if let Some(g) = self.global_until {
            wait = Some(wait.map_or(g, |w| w.max(g)));
        }
        wait.filter(|w| *w > now).map(|w| w - now)
    }
}

/// Collapses IDs in a path so e.g. all messages in one channel share a limit,
/// while keeping the "major" parameters (channel/guild/webhook) distinct.
pub fn route_key(method: &Method, path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    out.push_str(method.as_str());
    out.push(' ');
    let mut prev = "";
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        out.push('/');
        let is_id = seg.chars().all(|c| c.is_ascii_digit());
        let major = matches!(prev, "channels" | "guilds" | "webhooks");
        if is_id && !major {
            out.push_str(":id");
        } else if prev == "reactions" {
            out.push_str(":emoji");
        } else {
            out.push_str(seg);
        }
        prev = seg;
    }
    out
}

#[derive(Clone)]
pub struct Rest {
    http: reqwest::Client,
    token: Arc<Mutex<Option<String>>>,
    props: Arc<SuperProperties>,
    limits: Arc<Mutex<Limits>>,
    locale: String,
}

impl Rest {
    pub fn new(props: SuperProperties) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(user_agent())
            .build()
            .expect("http client");
        let locale = props.system_locale.clone();
        Self {
            http,
            token: Arc::new(Mutex::new(None)),
            props: Arc::new(props),
            limits: Arc::default(),
            locale,
        }
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }
    pub fn props(&self) -> &SuperProperties {
        &self.props
    }
    pub fn set_token(&self, token: Option<String>) {
        *self.token.lock() = token;
    }
    pub fn token(&self) -> Option<String> {
        self.token.lock().clone()
    }

    fn builder(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut rb = self
            .http
            .request(method, format!("{API_BASE}{path}"))
            .header("X-Super-Properties", self.props.header())
            .header("X-Discord-Locale", &self.locale)
            .header("X-Discord-Timezone", "America/New_York")
            .header(header::ACCEPT_LANGUAGE, &self.locale)
            .header(header::ORIGIN, "https://discord.com")
            .header(header::REFERER, "https://discord.com/channels/@me");
        if let Some(t) = self.token.lock().as_ref() {
            rb = rb.header(header::AUTHORIZATION, t);
        }
        rb
    }

    /// Send a request, waiting out rate limits and retrying 429s (up to 3 times).
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        build: impl Fn(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<Value, RestError> {
        let route = route_key(&method, path);
        for attempt in 0..4 {
            let wait = self.limits.lock().wait_for(&route);
            if let Some(w) = wait {
                tokio::time::sleep(w).await;
            }
            let resp = build(self.builder(method.clone(), path)).send().await?;
            let status = resp.status();
            self.record_limits(&route, resp.headers());

            if status == StatusCode::TOO_MANY_REQUESTS && attempt < 3 {
                let body: Value = resp.json().await.unwrap_or_default();
                let secs = body["retry_after"].as_f64().unwrap_or(1.0);
                let until = Instant::now() + Duration::from_secs_f64(secs);
                let mut l = self.limits.lock();
                if body["global"].as_bool().unwrap_or(false) {
                    l.global_until = Some(until);
                } else {
                    let key = l.route_bucket.get(&route).cloned().unwrap_or_else(|| route.clone());
                    l.until.insert(key, until);
                }
                continue;
            }

            let bytes = resp.bytes().await?;
            let body: Value = if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into()))
            };
            if !status.is_success() {
                return Err(RestError::Api { status: status.as_u16(), body });
            }
            return Ok(body);
        }
        unreachable!("loop returns on final attempt")
    }

    fn record_limits(&self, route: &str, h: &header::HeaderMap) {
        let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok());
        let mut l = self.limits.lock();
        if let Some(bucket) = get("x-ratelimit-bucket") {
            l.route_bucket.insert(route.to_string(), bucket.to_string());
        }
        let remaining = get("x-ratelimit-remaining").and_then(|v| v.parse::<u32>().ok());
        let reset_after = get("x-ratelimit-reset-after").and_then(|v| v.parse::<f64>().ok());
        if let (Some(0), Some(after)) = (remaining, reset_after) {
            let key = l.route_bucket.get(route).cloned().unwrap_or_else(|| route.to_string());
            l.until.insert(key, Instant::now() + Duration::from_secs_f64(after));
        }
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, RestError> {
        let v = self.send(Method::GET, path, |b| b).await?;
        Ok(serde_json::from_value(v)?)
    }

    pub async fn post_json<B: Serialize, T: DeserializeOwned>(&self, path: &str, body: &B) -> Result<T, RestError> {
        let v = self.send(Method::POST, path, |b| b.json(body)).await?;
        Ok(serde_json::from_value(v)?)
    }

    // ── Common endpoints ────────────────────────────────────────────────────

    pub async fn me(&self) -> Result<User, RestError> {
        self.get("/users/@me").await
    }

    /// Up to 100 messages before `before` (newest first, as Discord returns them).
    pub async fn messages(&self, channel: Snowflake, before: Option<Snowflake>, limit: u8) -> Result<Vec<Message>, RestError> {
        let mut path = format!("/channels/{channel}/messages?limit={}", limit.clamp(1, 100));
        if let Some(b) = before {
            path.push_str(&format!("&before={b}"));
        }
        self.get(&path).await
    }

    pub async fn send_message(&self, channel: Snowflake, content: &str, reply_to: Option<Snowflake>) -> Result<Message, RestError> {
        self.send_message_with(channel, content, reply_to, true, false).await
    }

    /// `ping_reply`: mention the replied-to author. `silent`: @silent (no push).
    pub async fn send_message_with(
        &self,
        channel: Snowflake,
        content: &str,
        reply_to: Option<Snowflake>,
        ping_reply: bool,
        silent: bool,
    ) -> Result<Message, RestError> {
        let mut body = json!({
            "content": content,
            "nonce": nonce(),
            "tts": false,
            "flags": if silent { 1 << 12 } else { 0 },
        });
        if let Some(r) = reply_to {
            body["message_reference"] = json!({ "message_id": r, "channel_id": channel });
            body["allowed_mentions"] = json!({ "parse": ["users", "roles", "everyone"], "replied_user": ping_reply });
        }
        self.post_json(&format!("/channels/{channel}/messages"), &body).await
    }

    pub async fn send_files(
        &self,
        channel: Snowflake,
        content: &str,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<Message, RestError> {
        let attachments: Vec<Value> = files
            .iter()
            .enumerate()
            .map(|(i, (name, _))| json!({ "id": i, "filename": name }))
            .collect();
        let payload = json!({ "content": content, "nonce": nonce(), "attachments": attachments }).to_string();
        let v = self
            .send(Method::POST, &format!("/channels/{channel}/messages"), |b| {
                let mut form = reqwest::multipart::Form::new().text("payload_json", payload.clone());
                for (i, (name, data)) in files.iter().enumerate() {
                    form = form.part(
                        format!("files[{i}]"),
                        reqwest::multipart::Part::bytes(data.clone()).file_name(name.clone()),
                    );
                }
                b.multipart(form)
            })
            .await?;
        Ok(serde_json::from_value(v)?)
    }

    pub async fn edit_message(&self, channel: Snowflake, message: Snowflake, content: &str) -> Result<Message, RestError> {
        let v = self
            .send(Method::PATCH, &format!("/channels/{channel}/messages/{message}"), |b| {
                b.json(&json!({ "content": content }))
            })
            .await?;
        Ok(serde_json::from_value(v)?)
    }

    pub async fn delete_message(&self, channel: Snowflake, message: Snowflake) -> Result<(), RestError> {
        self.send(Method::DELETE, &format!("/channels/{channel}/messages/{message}"), |b| b).await?;
        Ok(())
    }

    pub async fn react(&self, channel: Snowflake, message: Snowflake, emoji: &Emoji, add: bool) -> Result<(), RestError> {
        let key = url::form_urlencoded::byte_serialize(emoji.reaction_key().as_bytes()).collect::<String>();
        let path = format!("/channels/{channel}/messages/{message}/reactions/{key}/@me");
        let m = if add { Method::PUT } else { Method::DELETE };
        self.send(m, &path, |b| b).await?;
        Ok(())
    }

    pub async fn typing(&self, channel: Snowflake) -> Result<(), RestError> {
        self.send(Method::POST, &format!("/channels/{channel}/typing"), |b| b).await?;
        Ok(())
    }

    /// Mark a message as read.
    /// Mark many channels read at once.
    pub async fn bulk_ack(&self, pairs: &[(Snowflake, Snowflake)]) -> Result<(), RestError> {
        let read_states: Vec<Value> = pairs.iter().map(|(c, m)| json!({ "channel_id": c, "message_id": m, "read_state_type": 0 })).collect();
        self.send(Method::POST, "/read-states/ack-bulk", |b| b.json(&json!({ "read_states": read_states }))).await?;
        Ok(())
    }

    pub async fn ack(&self, channel: Snowflake, message: Snowflake) -> Result<(), RestError> {
        self.send(Method::POST, &format!("/channels/{channel}/messages/{message}/ack"), |b| {
            b.json(&json!({ "token": null }))
        })
        .await?;
        Ok(())
    }

    pub async fn set_pinned(&self, channel: Snowflake, message: Snowflake, pinned: bool) -> Result<(), RestError> {
        let m = if pinned { Method::PUT } else { Method::DELETE };
        self.send(m, &format!("/channels/{channel}/pins/{message}"), |b| b).await?;
        Ok(())
    }

    /// Devices logged in to your account.
    pub async fn sessions(&self) -> Result<Vec<Value>, RestError> {
        let v: Value = self.get("/auth/sessions").await?;
        Ok(v["user_sessions"].as_array().cloned().unwrap_or_default())
    }

    pub async fn logout_sessions(&self, id_hashes: &[String]) -> Result<(), RestError> {
        self.send(Method::POST, "/auth/sessions/logout", |b| b.json(&json!({ "session_id_hashes": id_hashes }))).await?;
        Ok(())
    }

    /// Fetch one message by id (for link previews).
    pub async fn message(&self, channel: Snowflake, id: Snowflake) -> Result<Option<Message>, RestError> {
        let v: Vec<Message> = self.get(&format!("/channels/{channel}/messages?limit=1&around={id}")).await?;
        Ok(v.into_iter().find(|m| m.id == id))
    }

    /// Recent messages that mention you.
    pub async fn mentions(&self) -> Result<Vec<Message>, RestError> {
        self.get("/users/@me/mentions?limit=25&roles=true&everyone=true").await
    }

    /// Change your display name and/or About Me.
    pub async fn update_profile(&self, display_name: Option<&str>, bio: Option<&str>) -> Result<(), RestError> {
        if let Some(n) = display_name {
            self.send(Method::PATCH, "/users/@me", |b| b.json(&json!({ "global_name": n }))).await?;
        }
        if let Some(bio) = bio {
            self.send(Method::PATCH, "/users/@me/profile", |b| b.json(&json!({ "bio": bio }))).await?;
        }
        Ok(())
    }

    pub async fn pins(&self, channel: Snowflake) -> Result<Vec<Message>, RestError> {
        self.get(&format!("/channels/{channel}/pins")).await
    }

    /// Search messages in a server (or a DM when `guild` is None, using `channel`).
    pub async fn search(&self, guild: Option<Snowflake>, channel: Snowflake, query: &str) -> Result<Vec<Message>, RestError> {
        let q = url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
        let path = match guild {
            Some(g) => format!("/guilds/{g}/messages/search?content={q}"),
            None => format!("/channels/{channel}/messages/search?content={q}"),
        };
        let v: Value = self.get(&path).await?;
        // Results come as [[hit, context...], ...]; take the hit.
        Ok(v["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|group| group.as_array().and_then(|g| g.first()).cloned())
            .filter_map(|m| serde_json::from_value(m).ok())
            .collect())
    }

    pub async fn search_guild(&self, guild: Snowflake, query: &str) -> Result<Value, RestError> {
        let q = url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
        self.get(&format!("/guilds/{guild}/messages/search?content={q}")).await
    }

    pub async fn send_sticker(&self, channel: Snowflake, sticker: Snowflake) -> Result<Message, RestError> {
        self.post_json(&format!("/channels/{channel}/messages"), &json!({ "sticker_ids": [sticker], "nonce": nonce() })).await
    }

    /// Discord's built-in GIF search (Tenor). Empty query = trending.
    pub async fn gifs(&self, query: &str) -> Result<Vec<Value>, RestError> {
        if query.trim().is_empty() {
            let v: Value = self.get("/gifs/trending?provider=tenor&locale=en-US&media_format=mp4").await?;
            return Ok(v["gifs"].as_array().cloned().unwrap_or_default());
        }
        let q = url::form_urlencoded::byte_serialize(query.as_bytes()).collect::<String>();
        self.get(&format!("/gifs/search?q={q}&media_format=mp4&provider=tenor&locale=en-US")).await
    }

    pub async fn vote(&self, channel: Snowflake, message: Snowflake, answers: &[u32]) -> Result<(), RestError> {
        self.send(Method::PUT, &format!("/channels/{channel}/polls/{message}/answers/@me"), |b| {
            b.json(&json!({ "answer_ids": answers.iter().map(|a| a.to_string()).collect::<Vec<_>>() }))
        })
        .await?;
        Ok(())
    }

    /// Mute or unmute a server (`channel` None) or a channel in it.
    pub async fn set_muted(&self, guild: Snowflake, channel: Option<Snowflake>, muted: bool) -> Result<(), RestError> {
        let body = match channel {
            Some(c) => json!({ "channel_overrides": { c.to_string(): { "muted": muted } } }),
            None => json!({ "muted": muted }),
        };
        self.send(Method::PATCH, &format!("/users/@me/guilds/{guild}/settings"), |b| b.json(&body)).await?;
        Ok(())
    }

    /// Slash commands usable in a channel.
    pub async fn command_index(&self, guild: Option<Snowflake>) -> Result<Vec<Value>, RestError> {
        let path = match guild {
            Some(g) => format!("/guilds/{g}/application-command-index"),
            None => "/users/@me/application-command-index".to_string(),
        };
        let v: Value = self.get(&path).await?;
        Ok(v["application_commands"].as_array().cloned().unwrap_or_default())
    }

    /// Run a slash command (`command` is an entry from [`Rest::command_index`]).
    pub async fn run_command(
        &self,
        command: &Value,
        options: Vec<Value>,
        guild: Option<Snowflake>,
        channel: Snowflake,
        session_id: &str,
    ) -> Result<(), RestError> {
        let body = json!({
            "type": 2,
            "application_id": command["application_id"],
            "guild_id": guild,
            "channel_id": channel,
            "session_id": session_id,
            "nonce": nonce(),
            "data": {
                "version": command["version"],
                "id": command["id"],
                "name": command["name"],
                "type": command["type"].as_u64().unwrap_or(1),
                "options": options,
                "application_command": command,
                "attachments": [],
            }
        });
        let payload = body.to_string();
        self.send(Method::POST, "/interactions", |b| b.multipart(reqwest::multipart::Form::new().text("payload_json", payload.clone())))
            .await?;
        Ok(())
    }

    /// Accept a friend request / send one (`PUT`), or remove/decline/unblock (`DELETE`).
    pub async fn set_relationship(&self, user: Snowflake, add: bool) -> Result<(), RestError> {
        let path = format!("/users/@me/relationships/{user}");
        if add {
            self.send(Method::PUT, &path, |b| b.json(&json!({}))).await?;
        } else {
            self.send(Method::DELETE, &path, |b| b).await?;
        }
        Ok(())
    }

    pub async fn profile(&self, user: Snowflake, guild: Option<Snowflake>) -> Result<Value, RestError> {
        let mut path = format!("/users/{user}/profile?with_mutual_guilds=false&with_mutual_friends=false");
        if let Some(g) = guild {
            path.push_str(&format!("&guild_id={g}"));
        }
        self.get(&path).await
    }

    /// Ring the other people in a DM / group DM call.
    pub async fn ring(&self, channel: Snowflake) -> Result<(), RestError> {
        self.send(Method::POST, &format!("/channels/{channel}/call/ring"), |b| b.json(&json!({ "recipients": null })))
            .await?;
        Ok(())
    }

    pub async fn open_dm(&self, user: Snowflake) -> Result<Channel, RestError> {
        self.post_json("/users/@me/channels", &json!({ "recipients": [user] })).await
    }
}

/// Message nonce: a snowflake for "now", like the official client sends.
pub fn nonce() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    ((ms.saturating_sub(DISCORD_EPOCH_MS)) << 22).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_keys_group_minor_ids() {
        let a = route_key(&Method::DELETE, "/channels/111/messages/222");
        let b = route_key(&Method::DELETE, "/channels/111/messages/333");
        let c = route_key(&Method::DELETE, "/channels/999/messages/222");
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert_eq!(a, "DELETE /channels/111/messages/:id");
    }

    #[test]
    fn reaction_routes_share_bucket() {
        let a = route_key(&Method::PUT, "/channels/1/messages/2/reactions/%F0%9F%91%8D/@me");
        let b = route_key(&Method::PUT, "/channels/1/messages/3/reactions/smile:44/@me");
        assert_eq!(a, b);
    }

    #[test]
    fn limits_block_until_reset() {
        let mut l = Limits::default();
        l.until.insert("r".into(), Instant::now() + Duration::from_secs(5));
        assert!(l.wait_for("r").unwrap() > Duration::from_secs(4));
        assert!(l.wait_for("other").is_none());
    }
}
