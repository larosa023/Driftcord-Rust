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

/// Small dark label shown when hovering a button.
pub struct Tooltip(pub SharedString);

impl gpui::Render for Tooltip {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(c(t.rail))
            .border_1()
            .border_color(c(t.border))
            .text_sm()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(c(t.header))
            .shadow_md()
            .child(self.0.clone())
    }
}

pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut gpui::Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| Tooltip(text.clone())).into()
}

/// A square icon button with hover highlight and tooltip.
/// `active` tints it (e.g. red when muted).
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: crate::icons::Icon,
    tip: impl Into<SharedString>,
    active: Option<dc_themes::Color>,
    cx: &App,
) -> Stateful<Div> {
    let t = tokens(cx);
    let color = active.unwrap_or(t.muted);
    let hover_text = active.unwrap_or(t.header);
    div()
        .id(id)
        .size(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_md()
        .cursor_pointer()
        .text_color(c(color))
        .hover(move |d| d.bg(c(t.hover)).text_color(c(hover_text)))
        .child(gpui::svg().path(icon.path()).size(px(20.)).text_color(c(color)))
        .tooltip(tooltip(tip))
}

/// Our own title bar (the window has no native one), Discord-style.
pub fn title_bar(center: Option<gpui::AnyElement>, cx: &App) -> impl IntoElement {
    use gpui::WindowControlArea;
    let t = crate::theme::tokens(cx);
    let control = |id: &'static str, icon: crate::icons::Icon, area: WindowControlArea, danger: bool| {
        let hover = if danger { dc_themes::Color(0xe81123) } else { t.hover };
        div()
            .id(id)
            .w(px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(crate::theme::c(t.muted))
            .hover(move |d| d.bg(crate::theme::c(hover)).text_color(gpui::white()))
            .window_control_area(area)
            .child(gpui::svg().path(icon.path()).size(px(14.)).text_color(crate::theme::c(t.muted)))
    };
    div()
        .h(px(30.))
        .flex_none()
        .flex()
        .items_center()
        .bg(crate::theme::c(t.rail))
        .child(
            div()
                .id("drag")
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .gap_2()
                .pl_3()
                .window_control_area(WindowControlArea::Drag)
                .child(gpui::img(std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, include_bytes!("../../assets/driftcord-256.png").to_vec()))).size(px(16.)))
                .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).text_color(crate::theme::c(t.muted)).child("Driftcord"))
                .child(div().flex_1().flex().justify_center().children(center)),
        )
        .child(control("min", crate::icons::Icon::minimize, WindowControlArea::Min, false))
        .child(control("max", crate::icons::Icon::maximize, WindowControlArea::Max, false))
        .child(control("close", crate::icons::Icon::close, WindowControlArea::Close, true))
}

