// No console window on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod captcha;
mod config;
mod desktop;
mod emoji;
mod format;
mod http;
mod icons;
mod input;
mod login;
mod main_view;
mod markdown;
mod runtime;
mod settings_view;
mod theme;
mod ui;

use gpui::{
    actions, div, prelude::*, px, size, App, Application, Bounds, Context, Entity, KeyBinding, TitlebarOptions, Window,
    WindowBounds, WindowOptions,
};
use login::{LoggedIn, LoginView};
use main_view::{LoggedOut, MainView};
use std::sync::Arc;

actions!(driftcord, [Quit]);

enum Screen {
    Starting,
    Login(Entity<LoginView>),
    Main(Entity<MainView>),
}

struct Root {
    _bounds_sub: Option<gpui::Subscription>,
    screen: Screen,
    plugins: Arc<dc_plugins::Registry>,
    _sub: Option<gpui::Subscription>,
    _tray_task: Option<gpui::Task<()>>,
    _hotkey_task: Option<gpui::Task<()>>,
}

impl Root {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let plugins = dc_plugins::Registry::new(Some(config::plugins_file()));
        // Remember window size and position.
        let bounds_sub = cx.observe_window_bounds(window, |_, window, _| {
            let mut s = config::Settings::load();
            s.maximized = window.is_maximized();
            if let gpui::WindowBounds::Windowed(b) = window.window_bounds() {
                s.window = Some([f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)]);
            }
            s.save();
        });
        let mut this = Self { _bounds_sub: Some(bounds_sub), screen: Screen::Starting, plugins, _sub: None, _tray_task: None, _hotkey_task: None };

        // Tray icon + close-to-tray (Windows).
        if let Some(tray) = desktop::Tray::new() {
            window.on_window_should_close(cx, |window, _cx| {
                if config::Settings::load().close_to_tray {
                    desktop::hide(window);
                    false
                } else {
                    true
                }
            });
            this._tray_task = Some(cx.spawn_in(window, async move |_, cx| loop {
                cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
                match tray.poll() {
                    Some(desktop::TrayAction::Open) => {
                        let _ = cx.update(|window, _| desktop::show(window));
                    }
                    Some(desktop::TrayAction::Quit) => {
                        let _ = cx.update(|_, cx| cx.quit());
                    }
                    None => {}
                }
            }));
        }
        // Global mute/deafen shortcuts.
        if let Some(keys) = desktop::Hotkeys::new() {
            this._hotkey_task = Some(cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                for key in keys.poll() {
                    let ok = this.update(cx, |root, cx| {
                        if let Screen::Main(view) = &root.screen {
                            view.update(cx, |v, cx| v.hotkey(key, cx));
                        }
                    });
                    if ok.is_err() {
                        return;
                    }
                }
            }));
        }
        if std::env::args().any(|a| a == "--minimized") && config::Settings::load().close_to_tray {
            desktop::hide(window);
        }
        match dc_core::auth::load_token() {
            Some(token) => this.show_main(token, window, cx),
            None => this.show_login(window, cx),
        }
        this
    }

    fn show_login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|cx| LoginView::new(window, cx));
        self._sub = Some(cx.subscribe_in(&view, window, |this, _, ev: &LoggedIn, window, cx| {
            this.show_main(ev.0.clone(), window, cx);
        }));
        self.screen = Screen::Login(view);
        cx.notify();
    }

    fn show_main(&mut self, token: String, window: &mut Window, cx: &mut Context<Self>) {
        let plugins = self.plugins.clone();
        let view = cx.new(|cx| MainView::new(token, plugins, window, cx));
        self._sub = Some(cx.subscribe_in(&view, window, |this, _, _: &LoggedOut, window, cx| {
            this.show_login(window, cx);
        }));
        self.screen = Screen::Main(view);
        cx.notify();
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::tokens(cx);
        let scale = config::Settings::load().ui_scale.clamp(0.8, 1.5);
        window.set_rem_size(px(16. * scale));
        let body = match &self.screen {
            Screen::Starting => div().into_any_element(),
            Screen::Login(v) => v.clone().into_any_element(),
            Screen::Main(v) => v.clone().into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::c(t.chat))
            .font_family("Segoe UI")
            .text_size(gpui::rems(0.94))
            .child(title_bar(cx))
            .child(div().flex_1().min_h_0().child(body))
    }
}

/// Our own title bar (the window has no native one), Discord-style.
fn title_bar(cx: &App) -> impl IntoElement {
    use gpui::WindowControlArea;
    let t = theme::tokens(cx);
    let control = |id: &'static str, icon: icons::Icon, area: WindowControlArea, danger: bool| {
        let hover = if danger { dc_themes::Color(0xe81123) } else { t.hover };
        div()
            .id(id)
            .w(px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .text_color(theme::c(t.muted))
            .hover(move |d| d.bg(theme::c(hover)).text_color(gpui::white()))
            .window_control_area(area)
            .child(gpui::svg().path(icon.path()).size(px(14.)).text_color(theme::c(t.muted)))
    };
    div()
        .h(px(30.))
        .flex_none()
        .flex()
        .items_center()
        .bg(theme::c(t.rail))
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
                .child(div().text_sm().font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme::c(t.muted)).child("Driftcord")),
        )
        .child(control("min", icons::Icon::minimize, WindowControlArea::Min, false))
        .child(control("max", icons::Icon::maximize, WindowControlArea::Max, false))
        .child(control("close", icons::Icon::close, WindowControlArea::Close, true))
}

fn main() {
    // Hangar / installer commands.
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--quit") {
        desktop::quit_other_instances();
        return;
    }
    if args.iter().any(|a| a == "--uninstall") {
        desktop::quit_other_instances();
        let _ = desktop::set_start_with_windows(false);
        desktop::remove_uninstall_entry();
        dc_core::auth::forget_token();
        return;
    }
    // Finish an update downloaded last time: swap in the new exe and relaunch.
    if let Ok(exe) = std::env::current_exe() {
        if exe.with_extension("exe.new").exists() && dc_updater::apply_on_restart(&exe).is_ok() {
            let _ = std::process::Command::new(&exe).args(args.iter().skip(1)).arg("--after-update").spawn();
            return;
        }
        dc_updater::cleanup(&exe);
    }
    // One copy at a time: a second launch just brings the first to the front.
    let mut instance = single_instance::SingleInstance::new("driftcord-rust-instance").ok();
    // Right after an update the old copy may still be closing; give it a moment.
    if args.iter().any(|a| a == "--after-update") {
        for _ in 0..50 {
            if instance.as_ref().is_none_or(|i| i.is_single()) {
                break;
            }
            drop(instance.take());
            std::thread::sleep(std::time::Duration::from_millis(100));
            instance = single_instance::SingleInstance::new("driftcord-rust-instance").ok();
        }
    }
    if instance.as_ref().is_some_and(|i| !i.is_single()) {
        desktop::focus_existing();
        return;
    }
    let settings = config::Settings::load();

    Application::new().with_assets(icons::Assets).with_http_client(http::ImageHttp::new()).run(move |cx: &mut App| {
        cx.set_global(theme::ActiveTheme::load(&settings.theme, settings.accent.as_deref()));
        input::bind_keys(cx);
        main_view::bind_keys(cx);
        cx.bind_keys([KeyBinding::new("ctrl-q", Quit, None)]);
        cx.on_action(|_: &Quit, cx| cx.quit());

        let bounds = match settings.window {
            Some([x, y, w, h]) if w >= 940.0 && h >= 500.0 => Bounds::new(gpui::point(px(x), px(y)), size(px(w), px(h))),
            _ => Bounds::centered(None, size(px(1280.), px(800.)), cx),
        };
        let window_bounds = if settings.maximized { WindowBounds::Maximized(bounds) } else { WindowBounds::Windowed(bounds) };
        cx.open_window(
            WindowOptions {
                window_bounds: Some(window_bounds),
                titlebar: Some(TitlebarOptions { title: Some(desktop::WINDOW_TITLE.into()), appears_transparent: true, traffic_light_position: None }),
                window_min_size: Some(size(px(940.), px(500.))),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| Root::new(window, cx)),
        )
        .expect("open window");
        cx.activate(true);
    });
}
