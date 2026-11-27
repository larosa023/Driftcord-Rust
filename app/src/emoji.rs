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
