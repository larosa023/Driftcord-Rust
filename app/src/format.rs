//! Turning raw message content into display text.

use chrono::{DateTime, Local, TimeZone};
use dc_core::store::State;
use dc_core::Snowflake;

/// Replace `<@id>`, `<#id>`, `<@&role>`, `<:name:id>` and `<t:unix:f>` tokens
/// with readable text.
pub fn resolve(content: &str, state: &State, guild: Option<Snowflake>) -> String {
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let Some(end) = tail.find('>') else {
            out.push_str(tail);
            return out;
        };
        let token = &tail[1..end];
        match render_token(token, state, guild) {
            Some(s) => out.push_str(&s),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

fn id(s: &str) -> Option<Snowflake> {
    s.parse().ok().map(Snowflake)
}

pub fn render_token(tok: &str, state: &State, guild: Option<Snowflake>) -> Option<String> {
    if let Some(r) = tok.strip_prefix("@&") {
        let rid = id(r)?;
        let name = guild
            .and_then(|g| state.guilds.get(&g))
            .and_then(|g| g.roles.iter().find(|x| x.id == rid))
            .map(|r| r.name.clone())
            .unwrap_or_else(|| "role".into());
        return Some(format!("@{name}"));
    }
    if let Some(u) = tok.strip_prefix("@!").or_else(|| tok.strip_prefix('@')) {
        let uid = id(u)?;
        let name = state.users.get(&uid).map(|u| u.display_name().to_string()).unwrap_or_else(|| "unknown-user".into());
        return Some(format!("@{name}"));
    }
    if let Some(c) = tok.strip_prefix('#') {
        let cid = id(c)?;
        let name = state.channels.get(&cid).and_then(|c| c.name.clone()).unwrap_or_else(|| "unknown".into());
        return Some(format!("#{name}"));
    }
    if let Some(t) = tok.strip_prefix("t:") {
        let secs: i64 = t.split(':').next()?.parse().ok()?;
        let dt = Local.timestamp_opt(secs, 0).single()?;
        return Some(dt.format("%b %-d, %Y %-I:%M %p").to_string());
    }
    // Custom emoji: <:name:id> or <a:name:id>
    let parts: Vec<&str> = tok.split(':').collect();
    if parts.len() == 3 && (parts[0].is_empty() || parts[0] == "a") && id(parts[2]).is_some() {
        return Some(format!(":{}:", parts[1]));
    }
    None
}

fn time_fmt() -> &'static str {
    if crate::config::Settings::with(|s| s.time_24h) { "%H:%M" } else { "%-I:%M %p" }
}

fn when(dt: DateTime<Local>) -> String {
    let today = Local::now().date_naive();
    let day = dt.date_naive();
    let time = dt.format(time_fmt());
    if day == today {
        format!("Today at {time}")
    } else if Some(day) == today.pred_opt() {
        format!("Yesterday at {time}")
    } else {
        format!("{} {time}", dt.format("%m/%d/%Y"))
    }
}

/// "Today at 3:04 PM", "Yesterday at …", or a date.
pub fn timestamp(id: Snowflake) -> String {
    let Some(dt) = DateTime::from_timestamp_millis(id.timestamp_ms() as i64) else { return String::new() };
    when(dt.with_timezone(&Local))
}

/// Same as [`timestamp`], for an ISO 8601 time string.
pub fn timestamp_iso(s: &str) -> String {
    DateTime::parse_from_rfc3339(s).map(|d| when(d.with_timezone(&Local))).unwrap_or_default()
}

/// The current time, as chat shows it.
pub fn short_time_now() -> String {
    Local::now().format(time_fmt()).to_string()
}

pub fn short_time(id: Snowflake) -> String {
    DateTime::from_timestamp_millis(id.timestamp_ms() as i64)
        .map(|d| d.with_timezone(&Local).format(time_fmt()).to_string())
        .unwrap_or_default()
}

/// Local calendar day of a message.
pub fn day(id: Snowflake) -> chrono::NaiveDate {
    DateTime::from_timestamp_millis(id.timestamp_ms() as i64).map(|d| d.with_timezone(&Local).date_naive()).unwrap_or_default()
}

/// "November 27, 2026"
pub fn day_label(id: Snowflake) -> String {
    day(id).format("%B %-d, %Y").to_string()
}

/// Group consecutive messages from the same author within 7 minutes.
pub fn continues(prev: Option<&dc_core::Message>, cur: &dc_core::Message) -> bool {
    match prev {
        Some(p) => {
            p.author.id == cur.author.id
                && cur.message_reference.is_none()
                && cur.id.timestamp_ms().saturating_sub(p.id.timestamp_ms()) < 7 * 60 * 1000
        }
        None => false,
    }
}

pub fn file_size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.0} KB", b as f64 / 1024.0),
        b => format!("{b} B"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dc_core::{Channel, User};

    #[test]
    fn resolves_mentions() {
        let mut s = State::default();
        s.users.insert(Snowflake(5), User { id: Snowflake(5), username: "ant".into(), ..Default::default() });
        s.channels.insert(Snowflake(9), Channel { id: Snowflake(9), name: Some("general".into()), ..Default::default() });
        assert_eq!(resolve("hi <@5> see <#9> <:wave:123> <nope>", &s, None), "hi @ant see #general :wave: <nope>");
        assert_eq!(resolve("a < b", &s, None), "a < b");
    }

    #[test]
    fn sizes() {
        assert_eq!(file_size(512), "512 B");
        assert_eq!(file_size(2048), "2 KB");
        assert_eq!(file_size(3 * 1024 * 1024), "3.0 MB");
    }
}
