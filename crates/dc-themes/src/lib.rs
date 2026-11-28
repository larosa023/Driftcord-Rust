//! Themes. A theme is a small palette (same nine slots as Driftcord's web
//! themes), from which every UI color is derived. Users can pick a built-in,
//! override the accent, or drop their own `*.json` theme into the themes folder.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// 0xRRGGBB packed color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Color(pub u32);

impl Color {
    pub fn hex(s: &str) -> Option<Self> {
        let s = s.trim().trim_start_matches('#');
        let s = match s.len() {
            3 => s.chars().flat_map(|c| [c, c]).collect::<String>(),
            6 => s.to_string(),
            _ => return None,
        };
        u32::from_str_radix(&s, 16).ok().map(Color)
    }
    pub fn rgb(self) -> (u8, u8, u8) {
        ((self.0 >> 16) as u8, (self.0 >> 8) as u8, self.0 as u8)
    }
    /// Linear mix toward `other` by `t` (0..=1).
    pub fn mix(self, other: Color, t: f32) -> Color {
        let (r1, g1, b1) = self.rgb();
        let (r2, g2, b2) = other.rgb();
        let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round().clamp(0.0, 255.0) as u32;
        Color((m(r1, r2) << 16) | (m(g1, g2) << 8) | m(b1, b2))
    }
    pub fn luminance(self) -> f32 {
        let (r, g, b) = self.rgb();
        let f = |c: u8| {
            let c = c as f32 / 255.0;
            if c <= 0.03928 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b)
    }
    /// Black or white, whichever reads better on this color.
    pub fn on(self) -> Color {
        if self.luminance() > 0.4 { Color(0x000000) } else { Color(0xffffff) }
    }
}

impl TryFrom<String> for Color {
    type Error = String;
    fn try_from(s: String) -> Result<Self, String> {
        Color::hex(&s).ok_or_else(|| format!("bad color {s}"))
    }
}
impl From<Color> for String {
    fn from(c: Color) -> String {
        format!("#{:06x}", c.0)
    }
}

/// The nine slots every theme defines.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Palette {
    /// Server rail
    pub base0: Color,
    /// Channel list
    pub base1: Color,
    /// Chat area
    pub base2: Color,
    /// Cards, popouts, hovered rows
    pub surface: Color,
    /// Message box and text inputs
    pub input: Color,
    pub text: Color,
    pub muted: Color,
    pub header: Color,
    pub accent: Color,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Theme {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub note: String,
    pub palette: Palette,
}

/// Every color the UI uses, derived from a palette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tokens {
    pub rail: Color,
    pub sidebar: Color,
    pub chat: Color,
    pub surface: Color,
    pub input: Color,
    pub text: Color,
    pub muted: Color,
    pub header: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub hover: Color,
    pub selected: Color,
    pub border: Color,
    pub mention_bg: Color,
    pub danger: Color,
    pub success: Color,
    pub warning: Color,
    pub link: Color,
}

impl Palette {
    pub fn tokens(&self) -> Tokens {
        Tokens {
            rail: self.base0,
            sidebar: self.base1,
            chat: self.base2,
            surface: self.surface,
            input: self.input,
            text: self.text,
            muted: self.muted,
            header: self.header,
            accent: self.accent,
            on_accent: self.accent.on(),
            hover: self.base2.mix(self.text, 0.06),
            selected: self.base2.mix(self.text, 0.12),
            border: self.base2.mix(self.text, 0.10),
            mention_bg: self.base2.mix(Color(0xf0b232), 0.12),
            danger: Color(0xf23f43),
            success: Color(0x23a55a),
            warning: Color(0xf0b232),
            link: self.accent.mix(Color(0xffffff), 0.25),
        }
    }

    pub fn with_accent(mut self, accent: Option<Color>) -> Self {
        if let Some(a) = accent {
            self.accent = a;
        }
        self
    }
}

macro_rules! theme {
    ($id:literal, $name:literal, $note:literal, [$b0:literal, $b1:literal, $b2:literal, $s:literal, $i:literal, $t:literal, $m:literal, $h:literal, $a:literal]) => {
        Theme {
            id: $id.into(),
            name: $name.into(),
            note: $note.into(),
            palette: Palette {
                base0: Color($b0),
                base1: Color($b1),
                base2: Color($b2),
                surface: Color($s),
                input: Color($i),
                text: Color($t),
                muted: Color($m),
                header: Color($h),
                accent: Color($a),
            },
        }
    };
}

/// Built-ins, ported from Driftcord. "Stock" approximates Discord's dark theme.
pub fn builtin() -> Vec<Theme> {
    vec![
        theme!("stock", "Stock", "Discord's own colors", [0x1e1f22, 0x2b2d31, 0x313338, 0x383a40, 0x383a40, 0xdbdee1, 0x949ba4, 0xf2f3f5, 0x5865f2]),
        theme!("drift", "Drift", "Deep navy with a cool blue accent", [0x0b1220, 0x101a2c, 0x131f33, 0x18263d, 0x1b2a44, 0xd7e1f0, 0x8696b0, 0xf2f6fc, 0x4fa3ff]),
        theme!("midnight", "Midnight", "True black for OLED screens", [0x000000, 0x050506, 0x08080a, 0x111114, 0x131317, 0xdcdce2, 0x85858f, 0xffffff, 0x8b93ff]),
        theme!("amoledPink", "Pink Noir", "Pure black with hot pink accents", [0x000000, 0x000000, 0x000000, 0x000000, 0x0a0a0a, 0xf2e6ee, 0x9c8593, 0xffffff, 0xff3d9a]),
        theme!("frost", "Frost", "Soft slate grays, low contrast", [0x1c1f24, 0x23272e, 0x272c34, 0x2e343d, 0x323944, 0xd9dee6, 0x949dab, 0xf4f6f9, 0x7cc4c9]),
        theme!("ember", "Ember", "Warm charcoal with an orange glow", [0x141111, 0x1b1716, 0x1f1a19, 0x2a2321, 0x2c2523, 0xeadfd9, 0xa8968e, 0xfff6f1, 0xff8a4c]),
        theme!("nord", "Nord", "Arctic blues and frost", [0x242933, 0x2b303b, 0x2e3440, 0x3b4252, 0x3b4252, 0xd8dee9, 0x929cb0, 0xeceff4, 0x5e81ac]),
        theme!("dracula", "Dracula", "The classic purple night", [0x1e1f29, 0x21222c, 0x282a36, 0x343746, 0x343746, 0xf8f8f2, 0xa0a6c8, 0xffffff, 0xa77bf3]),
        theme!("catppuccin", "Catppuccin", "Mocha: soft pastel dark", [0x11111b, 0x181825, 0x1e1e2e, 0x313244, 0x313244, 0xcdd6f4, 0xa6adc8, 0xeff1f5, 0x8839ef]),
        theme!("gruvbox", "Gruvbox", "Retro warm earth tones", [0x1d2021, 0x252423, 0x282828, 0x3c3836, 0x3c3836, 0xebdbb2, 0xa89984, 0xfbf1c7, 0xd65d0e]),
        theme!("tokyo", "Tokyo Night", "Neon-lit city blues", [0x16161e, 0x1a1b26, 0x1e2030, 0x292e42, 0x24283b, 0xc0caf5, 0x8089b3, 0xe0e6ff, 0x5a7ee0]),
        theme!("rosepine", "Rosé Pine", "Muted, cozy and calm", [0x111019, 0x191724, 0x1f1d2e, 0x26233a, 0x26233a, 0xe0def4, 0x908caa, 0xffffff, 0xb4637a]),
        theme!("solarized", "Solarized", "Low-glare teal dark", [0x00212b, 0x00262f, 0x002b36, 0x073642, 0x073642, 0xc3cfcf, 0x7f9096, 0xeee8d5, 0x268bd2]),
        theme!("forest", "Forest", "Deep greens, easy on the eyes", [0x0f1712, 0x131d17, 0x16221a, 0x1e2d23, 0x203026, 0xd6e4d9, 0x8aa393, 0xf1f8f2, 0x3a9a68]),
        theme!("sakura", "Sakura", "Dusky plum with cherry blossom", [0x1a1216, 0x21171c, 0x251a20, 0x31232a, 0x33242c, 0xf3e3ea, 0xb393a3, 0xfff4f8, 0xe05a96]),
        theme!("graphite", "Graphite", "Pure monochrome, no color", [0x101010, 0x161616, 0x1a1a1a, 0x222222, 0x242424, 0xe2e2e2, 0x8c8c8c, 0xffffff, 0x6e6e6e]),
        theme!("ocean", "Ocean", "Deep sea teal and blue", [0x06141b, 0x0a1d27, 0x0d2430, 0x123241, 0x143545, 0xd3e6ee, 0x7f9caa, 0xf0fbff, 0x1fb6c9]),
        theme!("crimson", "Crimson", "Near-black with a blood red accent", [0x0e0a0b, 0x150f10, 0x1a1213, 0x24191a, 0x261a1c, 0xead9db, 0x9c8285, 0xfff3f4, 0xe0344a]),
        theme!("mint", "Mint", "Cool charcoal with fresh mint", [0x101614, 0x151d1a, 0x18221e, 0x1f2c27, 0x21302a, 0xd8ebe3, 0x86a397, 0xf2fffa, 0x3ddc97]),
        theme!("cyber", "Cyberpunk", "Neon magenta and cyan on ink", [0x0a0612, 0x100a1c, 0x140d22, 0x1c1330, 0x1e1434, 0xe4dcff, 0x8f83b8, 0xffffff, 0xff2bd6]),
        theme!("coffee", "Coffee", "Roasted browns and cream", [0x16110d, 0x1d1712, 0x221b15, 0x2d241c, 0x30261e, 0xeadccb, 0xa8957f, 0xfff6ea, 0xc8894a]),
        theme!("aurora", "Aurora", "Night sky with northern-light green", [0x0b0f1a, 0x0f1524, 0x121a2b, 0x18223a, 0x1a253d, 0xd6e2f5, 0x8494b3, 0xf3f8ff, 0x58e0a6]),
        theme!("light", "Light", "Discord's light theme", [0xe3e5e8, 0xf2f3f5, 0xffffff, 0xebedef, 0xebedef, 0x313338, 0x5c5e66, 0x060607, 0x5865f2]),
        theme!("paper", "Paper", "Warm off-white, easy reading", [0xe6dfd3, 0xf0eadf, 0xfaf6ee, 0xebe4d7, 0xece5d8, 0x3b352c, 0x7a7062, 0x1d1913, 0xb4652d]),
        theme!("snow", "Snow", "Crisp white with a blue accent", [0xdde3ea, 0xeef2f6, 0xffffff, 0xe7ecf2, 0xe9eef3, 0x26303b, 0x66717e, 0x0b1118, 0x2f7de1]),
    ]
}

/// Built-ins plus any valid `*.json` themes in `dir`. User themes with a
/// built-in's id replace it.
pub fn load_all(dir: &Path) -> Vec<Theme> {
    let mut all = builtin();
    let Ok(entries) = std::fs::read_dir(dir) else { return all };
    for e in entries.flatten() {
        let p = e.path();
        if p.extension().and_then(|x| x.to_str()) != Some("json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&p) else { continue };
        let Ok(t) = serde_json::from_str::<Theme>(&text) else { continue };
        all.retain(|x| x.id != t.id);
        all.push(t);
    }
    all
}

pub fn is_builtin(id: &str) -> bool {
    builtin().iter().any(|t| t.id == id)
}

/// Save a custom theme as `<dir>/<id>.json`.
pub fn save_user(dir: &Path, theme: &Theme) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let text = serde_json::to_string_pretty(theme).map_err(std::io::Error::other)?;
    std::fs::write(dir.join(format!("{}.json", theme.id)), text)
}

pub fn delete_user(dir: &Path, id: &str) {
    let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
}

/// A file-safe id from a theme name.
pub fn slug(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "custom".into() } else { format!("custom-{s}") }
}

impl Palette {
    /// Is this a light theme? (by chat background brightness)
    pub fn is_light(&self) -> bool {
        self.base2.luminance() > 0.5
    }
}

pub fn find<'a>(themes: &'a [Theme], id: &str) -> &'a Theme {
    themes.iter().find(|t| t.id == id).unwrap_or(&themes[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtins_have_unique_ids_and_readable_text() {
        let t = builtin();
        assert_eq!(t.len(), 25);
        let mut ids: Vec<_> = t.iter().map(|t| t.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 25);
        // Text must contrast with the chat background in every theme.
        for th in &t {
            let (a, b) = (th.palette.text.luminance(), th.palette.base2.luminance());
            let ratio = (a.max(b) + 0.05) / (a.min(b) + 0.05);
            assert!(ratio > 7.0, "{} contrast {ratio}", th.id);
        }
    }

    #[test]
    fn save_and_delete_user_theme() {
        let dir = std::env::temp_dir().join(format!("dc-themes-save-{}", std::process::id()));
        let mut t = builtin()[0].clone();
        t.id = slug("My Cool Theme!");
        assert_eq!(t.id, "custom-my-cool-theme");
        save_user(&dir, &t).unwrap();
        assert!(load_all(&dir).iter().any(|x| x.id == t.id));
        delete_user(&dir, &t.id);
        assert!(!load_all(&dir).iter().any(|x| x.id == t.id));
        std::fs::remove_dir_all(dir).ok();
        assert!(builtin()[17].palette.is_light() || builtin().iter().any(|x| x.palette.is_light()));
    }

    #[test]
    fn hex_parsing() {
        assert_eq!(Color::hex("#4fa3ff"), Some(Color(0x4fa3ff)));
        assert_eq!(Color::hex("fff"), Some(Color(0xffffff)));
        assert_eq!(Color::hex("nope"), None);
    }

    #[test]
    fn user_theme_json_roundtrip_and_override() {
        let dir = std::env::temp_dir().join(format!("dc-themes-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut t = builtin()[1].clone();
        t.name = "My Drift".into();
        std::fs::write(dir.join("drift.json"), serde_json::to_string(&t).unwrap()).unwrap();
        let all = load_all(&dir);
        assert_eq!(find(&all, "drift").name, "My Drift");
        assert_eq!(all.len(), builtin().len());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn tokens_pick_readable_text_on_accent() {
        let tok = builtin()[0].palette.tokens();
        assert_eq!(tok.on_accent, Color(0xffffff));
        let light = Palette { accent: Color(0xffe066), ..builtin()[0].palette };
        assert_eq!(light.tokens().on_accent, Color(0x000000));
    }
}
