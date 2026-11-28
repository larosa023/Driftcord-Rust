//! A compact set of common emoji for the picker (unicode), plus helpers.

pub const COMMON: &[&str] = &[
    "😀", "😃", "😄", "😁", "😆", "😅", "🤣", "😂", "🙂", "🙃", "😉", "😊", "😇", "🥰", "😍", "🤩", "😘", "😗", "😚", "😋",
    "😛", "😜", "🤪", "😝", "🤑", "🤗", "🤭", "🤫", "🤔", "🤐", "🤨", "😐", "😑", "😶", "😏", "😒", "🙄", "😬", "😮‍💨", "🤥",
    "😌", "😔", "😪", "🤤", "😴", "😷", "🤒", "🤕", "🤢", "🤮", "🥵", "🥶", "🥴", "😵", "🤯", "🤠", "🥳", "😎", "🤓", "🧐",
    "😕", "😟", "🙁", "😮", "😯", "😲", "😳", "🥺", "😦", "😧", "😨", "😰", "😥", "😢", "😭", "😱", "😖", "😣", "😞", "😓",
    "😩", "😫", "🥱", "😤", "😡", "😠", "🤬", "😈", "👿", "💀", "☠️", "💩", "🤡", "👹", "👺", "👻", "👽", "🤖", "😺", "😸",
    "👍", "👎", "👌", "🤌", "✌️", "🤞", "🤟", "🤘", "🤙", "👈", "👉", "👆", "👇", "☝️", "✋", "🤚", "🖐️", "🖖", "👋", "🤏",
    "👏", "🙌", "👐", "🤲", "🤝", "🙏", "✍️", "💪", "🦾", "🧠", "👀", "👁️", "👅", "👄", "🫡", "🫠", "🫶", "🤦", "🤷", "🙋",
    "❤️", "🧡", "💛", "💚", "💙", "💜", "🖤", "🤍", "🤎", "💔", "❣️", "💕", "💞", "💓", "💗", "💖", "💘", "💝", "💯", "💢",
    "💥", "💫", "💦", "💨", "🔥", "✨", "⭐", "🌟", "⚡", "☀️", "🌙", "🌈", "☁️", "❄️", "🎉", "🎊", "🎈", "🎁", "🏆", "🥇",
    "⚽", "🏀", "🏈", "⚾", "🎮", "🕹️", "🎲", "🎯", "🎵", "🎶", "🎧", "🎤", "📷", "💻", "🖥️", "📱", "⌨️", "🖱️", "💡", "🔔",
    "🍕", "🍔", "🍟", "🌭", "🍿", "🍩", "🍪", "🎂", "🍰", "🍫", "🍺", "🍻", "🥂", "🍷", "☕", "🧃", "🍎", "🍌", "🍉", "🍓",
    "🐶", "🐱", "🐭", "🐹", "🐰", "🦊", "🐻", "🐼", "🐨", "🐯", "🦁", "🐮", "🐷", "🐸", "🐵", "🐔", "🐧", "🐦", "🦆", "🦉",
    "✅", "❌", "⚠️", "❓", "❗", "➕", "➖", "🆗", "🆕", "🔴", "🟢", "🔵", "⬆️", "⬇️", "➡️", "⬅️", "🔁", "💤", "📌", "🔗",
];

/// The text to put in a message for a custom emoji.
pub fn custom_tag(name: &str, id: u64, animated: bool) -> String {
    format!("<{}:{name}:{id}>", if animated { "a" } else { "" })
}

pub fn custom_url(id: u64, animated: bool, size: u32) -> String {
    let animated = animated && crate::config::Settings::with(|s| s.animate_emoji);
    format!("https://cdn.discordapp.com/emojis/{id}.{}?size={size}", if animated { "gif" } else { "webp" })
}

/// If a message is only custom emoji (up to 30), their (id, animated) list.
pub fn jumbo(content: &str) -> Option<Vec<(u64, bool)>> {
    let mut out = Vec::new();
    let mut rest = content.trim();
    while !rest.is_empty() {
        let inner = rest.strip_prefix('<')?;
        let end = inner.find('>')?;
        let parts: Vec<&str> = inner[..end].split(':').collect();
        if parts.len() != 3 || !(parts[0].is_empty() || parts[0] == "a") {
            return None;
        }
        out.push((parts[2].parse().ok()?, parts[0] == "a"));
        rest = inner[end + 1..].trim_start();
    }
    (!out.is_empty() && out.len() <= 30).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jumbo_detection() {
        assert_eq!(jumbo("<:a:1> <a:b:2>"), Some(vec![(1, false), (2, true)]));
        assert_eq!(jumbo("hi <:a:1>"), None);
        assert_eq!(jumbo(""), None);
        assert_eq!(custom_tag("wave", 5, false), "<:wave:5>");
    }

    #[test]
    fn common_has_no_duplicates() {
        let mut v = COMMON.to_vec();
        v.sort();
        v.dedup();
        assert_eq!(v.len(), COMMON.len());
    }
}

/// Turn classic emoticons typed as their own word into emoji (`:)` → 🙂).
/// Leaves messages with code in them alone.
pub fn convert_emoticons(text: &str) -> String {
    if text.contains('`') {
        return text.to_string();
    }
    const MAP: &[(&str, &str)] = &[
        (":)", "🙂"), (":-)", "🙂"), (":D", "😄"), (":-D", "😄"), (":(", "🙁"), (":-(", "🙁"), (";)", "😉"), (";-)", "😉"),
        (":P", "😛"), (":p", "😛"), (":O", "😮"), (":o", "😮"), (":'(", "😢"), ("xD", "😆"), ("XD", "😆"), (":|", "😐"),
        ("<3", "❤️"), ("</3", "💔"), (":/", "😕"), ("B)", "😎"), (">:(", "😠"),
    ];
    let mut out = String::with_capacity(text.len());
    let mut word = String::new();
    let flush = |word: &mut String, out: &mut String| {
        match MAP.iter().find(|(k, _)| *k == word.as_str()) {
            Some((_, e)) => out.push_str(e),
            None => out.push_str(word),
        }
        word.clear();
    };
    for ch in text.chars() {
        if ch.is_whitespace() {
            flush(&mut word, &mut out);
            out.push(ch);
        } else {
            word.push(ch);
        }
    }
    flush(&mut word, &mut out);
    out
}

#[cfg(test)]
mod emoticon_tests {
    #[test]
    fn converts_only_whole_words() {
        assert_eq!(super::convert_emoticons("hi :) there <3"), "hi 🙂 there ❤️");
        assert_eq!(super::convert_emoticons("https://x.com/:)"), "https://x.com/:)");
        assert_eq!(super::convert_emoticons("`:)`"), "`:)`");
    }
}
