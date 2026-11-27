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
        let mut body = json!({
            "content": content,
            "nonce": nonce(),
            "tts": false,
            "flags": 0,
        });
        if let Some(r) = reply_to {
            body["message_reference"] = json!({ "message_id": r, "channel_id": channel });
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
    pub async fn ack(&self, channel: Snowflake, message: Snowflake) -> Result<(), RestError> {
        self.send(Method::POST, &format!("/channels/{channel}/messages/{message}/ack"), |b| {
            b.json(&json!({ "token": null }))
        })
        .await?;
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
