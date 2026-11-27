//! Reading Vencord / Equicord settings exports so toggles carry over.

use serde_json::Value;

/// Returns `(plugin id, enabled, plugin-specific settings)` for each plugin.
/// Accepts both the raw `settings.json` and the "Backup & Restore" export,
/// which wraps it as `{ "settings": { ... } }`.
pub fn parse_settings(json: &str) -> Result<Vec<(String, bool, Option<Value>)>, String> {
    let v: Value = serde_json::from_str(json).map_err(|e| format!("Not a valid settings file: {e}"))?;
    let root = if v.get("plugins").is_some() { &v } else { &v["settings"] };
    let plugins = root["plugins"].as_object().ok_or("No plugins found in this file")?;
    Ok(plugins
        .iter()
        .map(|(id, cfg)| {
            let enabled = cfg["enabled"].as_bool().unwrap_or(false);
            let mut rest = cfg.clone();
            if let Some(o) = rest.as_object_mut() {
                o.remove("enabled");
            }
            let settings = rest.as_object().filter(|o| !o.is_empty()).map(|_| rest.clone());
            (id.clone(), enabled, settings)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_raw_and_wrapped() {
        let raw = r#"{"plugins":{"ClearURLs":{"enabled":true},"TextReplace":{"enabled":false,"stringRules":[]}}}"#;
        let a = parse_settings(raw).unwrap();
        assert_eq!(a.len(), 2);
        assert!(a.iter().any(|(id, on, s)| id == "ClearURLs" && *on && s.is_none()));
        assert!(a.iter().any(|(id, on, s)| id == "TextReplace" && !*on && s.is_some()));
        let wrapped = format!(r#"{{"settings":{raw}}}"#);
        assert_eq!(parse_settings(&wrapped).unwrap().len(), 2);
    }
}
