//! Login: saved token, email/password (+2FA, +captcha), or QR code scanned
//! with the Discord phone app. Tokens live in Windows Credential Manager.

use crate::rest::{Rest, RestError};
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use rsa::pkcs8::EncodePublicKey;
use rsa::{Oaep, RsaPrivateKey};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMessage;

const VAULT_SERVICE: &str = "Driftcord-Rust";
const VAULT_USER: &str = "discord-token";

// ── Token vault ─────────────────────────────────────────────────────────────

pub fn load_token() -> Option<String> {
    keyring::Entry::new(VAULT_SERVICE, VAULT_USER).ok()?.get_password().ok()
}

pub fn save_token(token: &str) -> Result<(), String> {
    keyring::Entry::new(VAULT_SERVICE, VAULT_USER)
        .and_then(|e| e.set_password(token))
        .map_err(|e| e.to_string())
}

pub fn forget_token() {
    if let Ok(e) = keyring::Entry::new(VAULT_SERVICE, VAULT_USER) {
        let _ = e.delete_credential();
    }
}

// ── Password login ──────────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct Captcha {
    pub sitekey: String,
    pub service: String,
    pub rqdata: Option<String>,
    pub rqtoken: Option<String>,
    pub session_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct MfaChallenge {
    pub ticket: String,
    pub totp: bool,
    pub sms: bool,
    pub backup: bool,
}

#[derive(Debug, Clone)]
pub enum LoginStep {
    Done { token: String },
    NeedsMfa(MfaChallenge),
    NeedsCaptcha(Captcha),
    /// Discord wants the user to confirm the new login location by email.
    VerifyNewLocation,
    Failed(String),
}

/// A solved captcha to retry the same request with.
#[derive(Debug, Clone)]
pub struct CaptchaAnswer {
    pub key: String,
    pub rqtoken: Option<String>,
    pub session_id: Option<String>,
}

fn captcha_headers(rb: reqwest::RequestBuilder, ans: &Option<CaptchaAnswer>) -> reqwest::RequestBuilder {
    match ans {
        None => rb,
        Some(a) => {
            let mut rb = rb.header("X-Captcha-Key", &a.key);
            if let Some(t) = &a.rqtoken {
                rb = rb.header("X-Captcha-Rqtoken", t);
            }
            if let Some(s) = &a.session_id {
                rb = rb.header("X-Captcha-Session-Id", s);
            }
            rb
        }
    }
}

/// Classify a login-ish response into the next step.
pub fn interpret(result: Result<Value, RestError>) -> LoginStep {
    let v = match result {
        Ok(v) => v,
        Err(RestError::Api { body, .. }) => body,
        Err(e) => return LoginStep::Failed(e.to_string()),
    };
    if let Some(token) = v["token"].as_str() {
        return LoginStep::Done { token: token.to_string() };
    }
    if v["mfa"].as_bool() == Some(true) {
        return LoginStep::NeedsMfa(MfaChallenge {
            ticket: v["ticket"].as_str().unwrap_or_default().to_string(),
            totp: v["totp"].as_bool().unwrap_or(false),
            sms: v["sms"].as_bool().unwrap_or(false),
            backup: v["backup"].as_bool().unwrap_or(false),
        });
    }
    if let Some(key) = v["captcha_sitekey"].as_str() {
        return LoginStep::NeedsCaptcha(Captcha {
            sitekey: key.to_string(),
            service: v["captcha_service"].as_str().unwrap_or("hcaptcha").to_string(),
            rqdata: v["captcha_rqdata"].as_str().map(String::from),
            rqtoken: v["captcha_rqtoken"].as_str().map(String::from),
            session_id: v["captcha_session_id"].as_str().map(String::from),
        });
    }
    let code = v["errors"]["login"]["_errors"][0]["code"].as_str().unwrap_or_default();
    if code == "ACCOUNT_LOGIN_VERIFICATION_EMAIL" {
        return LoginStep::VerifyNewLocation;
    }
    let msg = v["errors"]["login"]["_errors"][0]["message"]
        .as_str()
        .or_else(|| v["errors"]["password"]["_errors"][0]["message"].as_str())
        .or_else(|| v["message"].as_str())
        .unwrap_or("Login failed");
    LoginStep::Failed(msg.to_string())
}

pub async fn login_password(rest: &Rest, login: &str, password: &str, captcha: Option<CaptchaAnswer>) -> LoginStep {
    let body = json!({
        "login": login,
        "password": password,
        "undelete": false,
        "login_source": null,
        "gift_code_sku_id": null,
    });
    let r = rest
        .send(reqwest::Method::POST, "/auth/login", |b| captcha_headers(b.json(&body), &captcha))
        .await;
    interpret(r)
}

#[derive(Debug, Clone, Copy)]
pub enum MfaKind {
    Totp,
    Sms,
    Backup,
}

pub async fn submit_mfa(rest: &Rest, kind: MfaKind, ticket: &str, code: &str) -> LoginStep {
    let path = match kind {
        MfaKind::Totp | MfaKind::Backup => "/auth/mfa/totp",
        MfaKind::Sms => "/auth/mfa/sms",
    };
    let code: String = code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    let body = json!({ "code": code, "ticket": ticket, "login_source": null, "gift_code_sku_id": null });
    interpret(rest.send(reqwest::Method::POST, path, |b| b.json(&body)).await)
}

pub async fn send_mfa_sms(rest: &Rest, ticket: &str) -> Result<(), RestError> {
    rest.send(reqwest::Method::POST, "/auth/mfa/sms/send", |b| b.json(&json!({ "ticket": ticket }))).await?;
    Ok(())
}

// ── QR code login (remote auth) ─────────────────────────────────────────────

pub const REMOTE_AUTH_URL: &str = "wss://remote-auth-gateway.discord.gg/?v=2";

#[derive(Debug, Clone)]
pub enum QrEvent {
    /// Show this URL as a QR code.
    Code(String),
    /// Phone scanned it; waiting for the user to tap "Log in".
    Scanned { username: String, avatar_url: Option<String> },
    Done { token: String },
    /// Code expired or was cancelled on the phone. Start again for a new one.
    Expired,
    Failed(String),
}

fn decrypt(key: &RsaPrivateKey, b64: &str) -> Result<Vec<u8>, String> {
    let data = STANDARD.decode(b64).map_err(|e| e.to_string())?;
    key.decrypt(Oaep::new::<Sha256>(), &data).map_err(|e| e.to_string())
}

/// Parse `id:discriminator:avatar_hash:username` from the decrypted payload.
pub fn parse_scanned_user(payload: &str) -> (String, Option<String>) {
    let parts: Vec<&str> = payload.splitn(4, ':').collect();
    let username = parts.get(3).copied().unwrap_or("").to_string();
    let avatar = match (parts.first(), parts.get(2)) {
        (Some(id), Some(h)) if !h.is_empty() && *h != "0" => {
            Some(format!("https://cdn.discordapp.com/avatars/{id}/{h}.webp?size=128"))
        }
        _ => None,
    };
    (username, avatar)
}

/// Run one QR login session. Events arrive on the returned channel.
pub fn qr_login(rest: Rest) -> mpsc::UnboundedReceiver<QrEvent> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        if let Err(e) = qr_session(&rest, &tx).await {
            let _ = tx.send(QrEvent::Failed(e));
        }
    });
    rx
}

async fn qr_session(rest: &Rest, tx: &mpsc::UnboundedSender<QrEvent>) -> Result<(), String> {
    let key = tokio::task::spawn_blocking(|| RsaPrivateKey::new(&mut rand::thread_rng(), 2048))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    let spki = key.to_public_key().to_public_key_der().map_err(|e| e.to_string())?;

    let mut req = REMOTE_AUTH_URL.into_client_request().map_err(|e| e.to_string())?;
    req.headers_mut().insert("Origin", "https://discord.com".parse().unwrap());
    let (ws, _) = tokio_tungstenite::connect_async(req).await.map_err(|e| e.to_string())?;
    let (mut sink, mut stream) = ws.split();
    let mut beat = tokio::time::interval(Duration::from_secs(40));

    loop {
        tokio::select! {
            _ = beat.tick() => {
                let _ = sink.send(WsMessage::Text(json!({ "op": "heartbeat" }).to_string().into())).await;
            }
            msg = stream.next() => {
                let text = match msg {
                    Some(Ok(WsMessage::Text(t))) => t.to_string(),
                    Some(Ok(WsMessage::Close(_))) | None => { let _ = tx.send(QrEvent::Expired); return Ok(()); }
                    Some(Ok(_)) => continue,
                    Some(Err(e)) => return Err(e.to_string()),
                };
                let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                match v["op"].as_str().unwrap_or_default() {
                    "hello" => {
                        let ms = v["heartbeat_interval"].as_u64().unwrap_or(41_250);
                        beat = tokio::time::interval_at(tokio::time::Instant::now() + Duration::from_millis(ms), Duration::from_millis(ms));
                        let init = json!({ "op": "init", "encoded_public_key": STANDARD.encode(spki.as_bytes()) });
                        sink.send(WsMessage::Text(init.to_string().into())).await.map_err(|e| e.to_string())?;
                    }
                    "nonce_proof" => {
                        let nonce = decrypt(&key, v["encrypted_nonce"].as_str().unwrap_or_default())?;
                        let proof = URL_SAFE_NO_PAD.encode(Sha256::digest(&nonce));
                        sink.send(WsMessage::Text(json!({ "op": "nonce_proof", "proof": proof }).to_string().into())).await.map_err(|e| e.to_string())?;
                    }
                    "pending_remote_init" => {
                        let fp = v["fingerprint"].as_str().unwrap_or_default();
                        let _ = tx.send(QrEvent::Code(format!("https://discord.com/ra/{fp}")));
                    }
                    "pending_ticket" => {
                        let raw = decrypt(&key, v["encrypted_user_payload"].as_str().unwrap_or_default())?;
                        let (username, avatar_url) = parse_scanned_user(&String::from_utf8_lossy(&raw));
                        let _ = tx.send(QrEvent::Scanned { username, avatar_url });
                    }
                    "pending_login" => {
                        let ticket = v["ticket"].as_str().unwrap_or_default();
                        let resp: Value = rest
                            .post_json("/users/@me/remote-auth/login", &json!({ "ticket": ticket }))
                            .await
                            .map_err(|e| e.to_string())?;
                        let enc = resp["encrypted_token"].as_str().ok_or("no token in response")?;
                        let token = String::from_utf8(decrypt(&key, enc)?).map_err(|e| e.to_string())?;
                        let _ = tx.send(QrEvent::Done { token });
                        let _ = sink.send(WsMessage::Close(None)).await;
                        return Ok(());
                    }
                    "cancel" => { let _ = tx.send(QrEvent::Expired); return Ok(()); }
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interprets_login_responses() {
        assert!(matches!(interpret(Ok(json!({"token":"abc"}))), LoginStep::Done { token } if token == "abc"));
        assert!(matches!(
            interpret(Ok(json!({"mfa":true,"ticket":"t","totp":true}))),
            LoginStep::NeedsMfa(m) if m.ticket == "t" && m.totp
        ));
        let cap = interpret(Err(RestError::Api {
            status: 400,
            body: json!({"captcha_key":["captcha-required"],"captcha_sitekey":"k","captcha_service":"hcaptcha"}),
        }));
        assert!(matches!(cap, LoginStep::NeedsCaptcha(c) if c.sitekey == "k"));
        let bad = interpret(Err(RestError::Api {
            status: 400,
            body: json!({"errors":{"login":{"_errors":[{"code":"INVALID_LOGIN","message":"Login or password is invalid."}]}}}),
        }));
        assert!(matches!(bad, LoginStep::Failed(m) if m.contains("invalid")));
    }

    #[test]
    fn parses_scanned_user() {
        let (name, av) = parse_scanned_user("123:0:abcd:anthony");
        assert_eq!(name, "anthony");
        assert_eq!(av.unwrap(), "https://cdn.discordapp.com/avatars/123/abcd.webp?size=128");
        assert_eq!(parse_scanned_user("123:0:0:x").1, None);
    }

    #[test]
    fn rsa_oaep_roundtrip_matches_discord_scheme() {
        let key = RsaPrivateKey::new(&mut rand::thread_rng(), 1024).unwrap();
        let enc = key.to_public_key().encrypt(&mut rand::thread_rng(), Oaep::new::<Sha256>(), b"nonce").unwrap();
        assert_eq!(decrypt(&key, &STANDARD.encode(enc)).unwrap(), b"nonce");
    }
}
