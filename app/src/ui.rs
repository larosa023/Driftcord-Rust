//! Small shared widgets.

use crate::input::TextInput;
use crate::theme::{c, tokens};
use gpui::{div, img, prelude::*, px, App, Div, ElementId, Entity, FontWeight, SharedString, Stateful};

pub fn label(text: &'static str, cx: &App) -> Div {
    let t = tokens(cx);
    div().text_xs().font_weight(FontWeight::BOLD).text_color(c(t.muted)).child(text)
}

pub fn field(input: Entity<TextInput>, cx: &App) -> Div {
    let t = tokens(cx);
    div().w_full().px_3().py_2().rounded_md().bg(c(t.input)).child(input)
}

pub fn button(id: impl Into<ElementId>, text: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    let hover = t.accent.mix(dc_themes::Color(0x000000), 0.15);
    div()
        .id(id)
        .px_4()
        .py_2()
        .rounded_md()
        .flex()
        .justify_center()
        .bg(c(t.accent))
        .text_color(c(t.on_accent))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .hover(move |s| s.bg(c(hover)))
        .child(text.into())
}

pub fn link_button(id: impl Into<ElementId>, text: impl Into<SharedString>, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    div().id(id).text_sm().text_color(c(t.link)).cursor_pointer().hover(|s| s.underline()).child(text.into())
}

/// On/off switch.
pub fn toggle(id: impl Into<ElementId>, on: bool, cx: &App) -> Stateful<Div> {
    let t = tokens(cx);
    div()
        .id(id)
        .w(px(40.))
        .h(px(24.))
        .flex_none()
        .rounded_full()
        .p(px(3.))
        .cursor_pointer()
        .bg(if on { c(t.success) } else { c(t.muted) })
        .flex()
        .when(on, |d| d.justify_end())
        .child(div().size(px(18.)).rounded_full().bg(gpui::white()))
}

pub fn avatar(url: String, size: f32) -> impl IntoElement {
    img(url).size(px(size)).rounded_full().flex_none()
}

/// Letters shown when a server has no icon.
pub fn initials(name: &str) -> String {
    name.split_whitespace().filter_map(|w| w.chars().next()).take(3).collect()
}

/// Draw a QR code as a grid of squares (black on white).
pub fn qr_code(data: &str, size: f32) -> impl IntoElement {
    let Ok(code) = qrcode::QrCode::new(data.as_bytes()) else {
        return div().child("QR error");
    };
    let w = code.width();
    let colors = code.to_colors();
    let cell = size / w as f32;
    div().flex().flex_col().children((0..w).map(|y| {
        div().flex().children((0..w).map(|x| {
            let dark = colors[y * w + x] == qrcode::Color::Dark;
            div().size(px(cell)).when(dark, |d| d.bg(gpui::black()))
        }))
    }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn initials_of_server_names() {
        assert_eq!(super::initials("Rust Programming Lang"), "RPL");
        assert_eq!(super::initials("home"), "h");
    }
}
