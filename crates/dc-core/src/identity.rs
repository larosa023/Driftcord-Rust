//! How the client presents itself to Discord. It matches the official Windows
//! desktop client so requests look ordinary.

use base64::Engine;
use serde::Serialize;

/// Fallback when the live build number can't be fetched. Update when bumping.
pub const FALLBACK_BUILD_NUMBER: u64 = 400_000;
pub const CLIENT_VERSION: &str = "1.0.9200";
pub const ELECTRON_VERSION: &str = "35.3.0";
pub const CHROME_VERSION: &str = "134.0.6998.205";

#[derive(Debug, Clone, Serialize)]
pub struct SuperProperties {
    pub os: &'static str,
    pub browser: &'static str,
    pub release_channel: &'static str,
    pub client_version: String,
    pub os_version: String,
    pub os_arch: &'static str,
    pub app_arch: &'static str,
    pub system_locale: String,
    pub browser_user_agent: String,
    pub browser_version: String,
    pub client_build_number: u64,
    pub native_build_number: Option<u64>,
    pub client_event_source: Option<()>,
}

impl SuperProperties {
    pub fn desktop(build_number: u64, locale: &str) -> Self {
        Self {
            os: "Windows",
            browser: "Discord Client",
            release_channel: "stable",
            client_version: CLIENT_VERSION.into(),
            os_version: "10.0.26100".into(),
            os_arch: "x64",
            app_arch: "x64",
            system_locale: locale.into(),
            browser_user_agent: user_agent(),
            browser_version: ELECTRON_VERSION.into(),
            client_build_number: build_number,
            native_build_number: None,
            client_event_source: None,
        }
    }

    /// Value of the `X-Super-Properties` header.
    pub fn header(&self) -> String {
        let json = serde_json::to_vec(self).expect("serializable");
        base64::engine::general_purpose::STANDARD.encode(json)
    }
}

pub fn user_agent() -> String {
    format!(
        "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) \
         discord/{CLIENT_VERSION} Chrome/{CHROME_VERSION} Electron/{ELECTRON_VERSION} Safari/537.36"
    )
}

/// Scrape the current web build number from Discord's app page assets.
/// Returns `None` on any failure; callers fall back to [`FALLBACK_BUILD_NUMBER`].
pub async fn fetch_build_number(http: &reqwest::Client) -> Option<u64> {
    let html = http.get("https://discord.com/app").send().await.ok()?.text().await.ok()?;
    // Newer pages inline it as `"BUILD_NUMBER":"123456"` or `buildNumber:"123456"`.
    for key in ["\"BUILD_NUMBER\":\"", "buildNumber:\"", "build_number:\""] {
        if let Some(n) = find_number_after(&html, key) {
            return Some(n);
        }
    }
    None
}

fn find_number_after(hay: &str, key: &str) -> Option<u64> {
    let start = hay.find(key)? + key.len();
    let digits: String = hay[start..].chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_is_base64_json() {
        let h = SuperProperties::desktop(1234, "en-US").header();
        let raw = base64::engine::general_purpose::STANDARD.decode(h).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&raw).unwrap();
        assert_eq!(v["client_build_number"], 1234);
        assert_eq!(v["os"], "Windows");
    }

    #[test]
    fn finds_build_number() {
        assert_eq!(find_number_after(r#"x,"BUILD_NUMBER":"401234",y"#, "\"BUILD_NUMBER\":\""), Some(401234));
    }
}
