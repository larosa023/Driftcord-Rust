//! The active theme, as a GPUI global every view reads colors from.

use dc_themes::{Color, Theme, Tokens};
use gpui::{App, Global, Hsla, Rgba};

pub struct ActiveTheme {
    pub themes: Vec<Theme>,
    pub id: String,
    pub t: Tokens,
}

impl Global for ActiveTheme {}

pub fn c(color: Color) -> Rgba {
    gpui::rgb(color.0)
}

pub fn ca(color: Color, alpha: f32) -> Hsla {
    let mut h: Hsla = gpui::rgb(color.0).into();
    h.a = alpha;
    h
}

impl ActiveTheme {
    pub fn load(id: &str, accent: Option<&str>) -> Self {
        let themes = dc_themes::load_all(&crate::config::themes_dir());
        let palette = dc_themes::find(&themes, id).palette.with_accent(accent.and_then(Color::hex));
        Self { t: palette.tokens(), id: id.to_string(), themes }
    }

    pub fn set(cx: &mut App, id: &str, accent: Option<&str>) {
        cx.set_global(Self::load(id, accent));
        cx.refresh_windows();
    }
}

pub fn tokens(cx: &App) -> Tokens {
    cx.global::<ActiveTheme>().t
}
