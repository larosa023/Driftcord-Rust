//! Turning typed text like `/remind time:10m what:stretch` into slash-command options.

use serde_json::{json, Value};

/// Option types we can fill from text.
fn convert(kind: u64, raw: &str) -> Option<Value> {
    let raw = raw.trim();
    match kind {
        3 => Some(json!(raw)),
        4 => raw.parse::<i64>().ok().map(|v| json!(v)),
        5 => match raw.to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Some(json!(true)),
            "false" | "no" | "off" | "0" => Some(json!(false)),
            _ => None,
        },
        10 => raw.parse::<f64>().ok().map(|v| json!(v)),
        // user, channel, role, mentionable: accept <@123>, <#123>, <@&123> or a bare id
        6..=9 => {
            let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
            (!digits.is_empty()).then(|| json!(digits))
        }
        _ => None,
    }
}

/// Parse `name:value` pairs (a value runs until the next ` word:`). If the
/// command has exactly one option and no `name:` is used, the whole text is
/// that option's value.
pub fn parse_options(command: &Value, args: &str) -> Result<Vec<Value>, String> {
    let opts = command["options"].as_array().cloned().unwrap_or_default();
    // Subcommands aren't supported from text.
    if opts.iter().any(|o| matches!(o["type"].as_u64(), Some(1) | Some(2))) {
        return Err("This command has subcommands; that isn't supported yet.".into());
    }
    let names: Vec<&str> = opts.iter().filter_map(|o| o["name"].as_str()).collect();
    let mut pairs: Vec<(String, String)> = Vec::new();
    let args = args.trim();
    if !args.is_empty() {
        let starts_named = names.iter().any(|n| args.starts_with(&format!("{n}:")));
        if !starts_named && opts.len() == 1 {
            pairs.push((names[0].to_string(), args.to_string()));
        } else {
            // Find each " name:" boundary.
            let mut marks: Vec<(usize, &str)> = Vec::new();
            for n in &names {
                let pat = format!("{n}:");
                let mut from = 0;
                while let Some(i) = args[from..].find(&pat) {
                    let at = from + i;
                    if at == 0 || args.as_bytes()[at - 1] == b' ' {
                        marks.push((at, n));
                    }
                    from = at + pat.len();
                }
            }
            marks.sort();
            if marks.first().map(|m| m.0) != Some(0) {
                return Err(format!("Use name:value, e.g. {}:…", names.first().unwrap_or(&"option")));
            }
            for (k, (at, n)) in marks.iter().enumerate() {
                let start = at + n.len() + 1;
                let end = marks.get(k + 1).map(|m| m.0).unwrap_or(args.len());
                pairs.push((n.to_string(), args[start..end].trim().to_string()));
            }
        }
    }
    let mut out = Vec::new();
    for o in &opts {
        let name = o["name"].as_str().unwrap_or_default();
        let kind = o["type"].as_u64().unwrap_or(3);
        match pairs.iter().find(|(n, _)| n == name) {
            Some((_, raw)) => {
                let v = convert(kind, raw).ok_or_else(|| format!("'{raw}' isn't valid for {name}"))?;
                out.push(json!({ "type": kind, "name": name, "value": v }));
            }
            None if o["required"].as_bool() == Some(true) => return Err(format!("{name} is required")),
            None => {}
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd() -> Value {
        json!({ "name": "remind", "options": [
            { "type": 3, "name": "what", "required": true },
            { "type": 4, "name": "minutes" },
            { "type": 6, "name": "who" }
        ]})
    }

    #[test]
    fn named_options() {
        let o = parse_options(&cmd(), "what:stretch your legs minutes:10 who:<@42>").unwrap();
        assert_eq!(o[0]["value"], "stretch your legs");
        assert_eq!(o[1]["value"], 10);
        assert_eq!(o[2]["value"], "42");
    }

    #[test]
    fn single_option_free_text() {
        let c = json!({ "name": "say", "options": [{ "type": 3, "name": "text", "required": true }] });
        assert_eq!(parse_options(&c, "hello there").unwrap()[0]["value"], json!("hello there"));
    }

    #[test]
    fn errors() {
        assert!(parse_options(&cmd(), "minutes:5").unwrap_err().contains("required"));
        assert!(parse_options(&cmd(), "what:x minutes:soon").is_err());
        assert!(parse_options(&json!({ "name": "ping" }), "").unwrap().is_empty());
    }
}
