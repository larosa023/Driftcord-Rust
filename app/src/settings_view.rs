//! Settings: themes, plugins, updates, account.

use crate::config::Settings;
use crate::theme::{c, tokens, ActiveTheme};
use crate::ui;
use dc_plugins::Registry;
use gpui::{div, prelude::*, px, Context, EventEmitter, FontWeight, PathPromptOptions, SharedString, Window};
use std::sync::Arc;

pub enum Event {
    Close,
    LogOut,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Profile,
    Appearance,
    Notifications,
    Voice,
    Plugins,
    Updates,
    Windows,
    Keybinds,
    Advanced,
    Account,
}

pub struct SettingsView {
    plugins: Arc<Registry>,
    tab: Tab,
    settings: Settings,
    notice: Option<SharedString>,
    devices: Option<(Vec<String>, Vec<String>)>,
    rest: Option<dc_core::rest::Rest>,
    me: Option<dc_core::User>,
    update_status: Option<SharedString>,
    update_ready: bool,
    display_name: gpui::Entity<crate::input::TextInput>,
    bio: gpui::Entity<crate::input::TextInput>,
}

impl EventEmitter<Event> for SettingsView {}

impl SettingsView {
    pub fn new(plugins: Arc<Registry>, rest: Option<dc_core::rest::Rest>, me: Option<dc_core::User>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let display_name = cx.new(|cx| {
            let mut i = crate::input::TextInput::new(cx, "Display name");
            if let Some(n) = me.as_ref().and_then(|u| u.global_name.clone()) {
                i.set_text(n, cx);
            }
            i
        });
        let bio = cx.new(|cx| crate::input::TextInput::new(cx, "Tell people about yourself").multiline());
        Self { plugins, tab: Tab::Account, settings: Settings::load(), notice: None, devices: None, rest, me, display_name, bio, update_status: None, update_ready: false }
    }

    fn save_profile(&mut self, cx: &mut Context<Self>) {
        let Some(rest) = self.rest.clone() else { return };
        let name = self.display_name.read(cx).text();
        let bio = self.bio.read(cx).text();
        self.notice = Some("Saving…".into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = crate::runtime::spawn(async move {
                rest.update_profile(Some(&name), (!bio.is_empty()).then_some(bio.as_str())).await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(match r {
                    Ok(()) => "Saved.".into(),
                    Err(e) => format!("Couldn't save: {e}").into(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_row(&self, id: &'static str, title: &'static str, note: &'static str, on: bool, f: impl Fn(&mut Settings) + 'static, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .p_3()
            .rounded_md()
            .bg(c(t.surface))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_color(c(t.header)).child(title))
                    .child(div().text_sm().text_color(c(t.muted)).child(note)),
            )
            .child(ui::toggle(id, on, cx).on_click(cx.listener(move |this, _, _, cx| {
                f(&mut this.settings);
                this.settings.save();
                cx.notify();
            })))
    }

    fn render_profile_tab(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .max_w(px(520.))
            .child(section_title("Profile", cx))
            .child(ui::label("DISPLAY NAME", cx))
            .child(ui::field(self.display_name.clone(), cx))
            .child(ui::label("ABOUT ME", cx))
            .child(ui::field(self.bio.clone(), cx))
            .child(div().text_xs().text_color(c(t.muted)).child("Leave About Me empty to keep your current one. Shift+Enter for a new line."))
            .child(ui::button("save-profile", "Save Changes", cx).w(px(160.)).on_click(cx.listener(|this, _, _, cx| this.save_profile(cx))))
            .children(self.notice.clone().map(|n| div().text_sm().text_color(c(t.muted)).child(n)))
    }

    fn render_notifications(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.settings;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Notifications", cx))
            .child(self.toggle_row("desk", "Desktop notifications", "Pop-ups for DMs and mentions when you're not looking at that chat.", s.desktop_notifications, |s| s.desktop_notifications = !s.desktop_notifications, cx))
            .child(self.toggle_row("snd", "Sounds", "A short sound for new messages and when people join or leave your call.", s.sounds, |s| s.sounds = !s.sounds, cx))
            .child(div().text_sm().text_color(c(tokens(cx).muted)).child("Do Not Disturb (click your name at the bottom left) silences pop-ups. Muted channels never notify."))
    }

    fn render_keybinds(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let keys = [
            ("Ctrl+K", "Quick switcher: jump to any channel or DM"),
            ("Alt+Up / Alt+Down", "Previous / next channel"),
            ("Up (empty message box)", "Edit your last message"),
            ("Esc", "Close popups, cancel reply or edit, or mark the channel read"),
            ("Enter / Shift+Enter", "Send / new line"),
            ("Tab", "Pick the highlighted @mention, :emoji: or /command"),
            ("Ctrl+,", "Open settings"),
            ("Ctrl+Shift+M", "Mute (works anywhere in Windows)"),
            ("Ctrl+Shift+D", "Deafen (works anywhere in Windows)"),
            ("Ctrl+Alt+S", "—"),
        ];
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(section_title("Keybinds", cx))
            .children(keys.into_iter().filter(|(_, d)| *d != "—").map(|(k, d)| {
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .p_3()
                    .rounded_md()
                    .bg(c(t.surface))
                    .child(div().w(px(220.)).flex_none().px_2().py_1().rounded_md().bg(c(t.rail)).font_family("Consolas").text_sm().text_color(c(t.header)).child(k))
                    .child(div().text_sm().text_color(c(t.text)).child(d))
            }))
    }

    fn render_advanced(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.settings;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Advanced", cx))
            .child(self.toggle_row("dev", "Developer Mode", "Adds Copy ID to right-click menus for messages, channels, servers and people.", s.developer_mode, |s| s.developer_mode = !s.developer_mode, cx))
    }

    fn set_theme(&mut self, id: String, cx: &mut Context<Self>) {
        self.settings.theme = id.clone();
        self.settings.save();
        ActiveTheme::set(cx, &id, self.settings.accent.as_deref());
        cx.notify();
    }

    fn import_vencord(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        let plugins = self.plugins.clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let msg = match std::fs::read_to_string(&path) {
                Ok(text) => match plugins.import_vencord(&text) {
                    Ok(n) => format!("Imported settings for {n} plugins."),
                    Err(e) => e,
                },
                Err(e) => format!("Couldn't read that file: {e}"),
            };
            let _ = this.update(cx, |this, cx| {
                this.notice = Some(msg.into());
                cx.notify();
            });
        })
        .detach();
    }

    fn render_appearance(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let active = cx.global::<ActiveTheme>().id.clone();
        let themes = cx.global::<ActiveTheme>().themes.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Themes", cx))
            .child(
                div().flex().flex_wrap().gap_3().children(themes.into_iter().map(|th| {
                    let p = th.palette;
                    let selected = th.id == active;
                    let id = th.id.clone();
                    div()
                        .id(SharedString::from(format!("theme-{}", th.id)))
                        .w(px(180.))
                        .flex()
                        .flex_col()
                        .rounded_lg()
                        .overflow_hidden()
                        .cursor_pointer()
                        .border_2()
                        .border_color(if selected { c(t.accent) } else { c(t.border) })
                        .child(
                            div()
                                .h(px(64.))
                                .flex()
                                .child(div().w(px(24.)).bg(c(p.base0)))
                                .child(div().w(px(50.)).bg(c(p.base1)))
                                .child(
                                    div()
                                        .flex_1()
                                        .bg(c(p.base2))
                                        .p_2()
                                        .flex()
                                        .flex_col()
                                        .gap_1()
                                        .child(div().h(px(6.)).w(px(60.)).rounded_sm().bg(c(p.header)))
                                        .child(div().h(px(6.)).w(px(40.)).rounded_sm().bg(c(p.muted)))
                                        .child(div().h(px(6.)).w(px(30.)).rounded_sm().bg(c(p.accent))),
                                ),
                        )
                        .child(
                            div()
                                .p_2()
                                .bg(c(t.surface))
                                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(th.name.clone()))
                                .child(div().text_xs().text_color(c(t.muted)).truncate().child(th.note.clone())),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.set_theme(id.clone(), cx)))
                })),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(c(t.muted))
                    .child(format!("Add your own: drop a theme .json file into {}", crate::config::themes_dir().display())),
            )
            .child(ui::label("ACCENT COLOR", cx))
            .child({
                let swatches: [Option<u32>; 10] = [None, Some(0x5865f2), Some(0x4fa3ff), Some(0x23a55a), Some(0xf0b232), Some(0xff8a4c), Some(0xf23f43), Some(0xe05a96), Some(0xa77bf3), Some(0x7cc4c9)];
                let cur = self.settings.accent.clone();
                div().flex().gap_2().children(swatches.into_iter().map(|sw| {
                    let hex = sw.map(|v| format!("#{v:06x}"));
                    let selected = hex == cur;
                    let color = sw.map(dc_themes::Color).unwrap_or(cx.global::<ActiveTheme>().themes.iter().find(|x| x.id == active).map(|x| x.palette.accent).unwrap_or(t.accent));
                    div()
                        .id(SharedString::from(format!("accent-{}", hex.clone().unwrap_or_default())))
                        .size(px(32.))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(c(color))
                        .border_2()
                        .border_color(if selected { c(t.header) } else { c(t.border) })
                        .when(sw.is_none(), |d| d.tooltip(ui::tooltip("Theme default")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.accent = hex.clone();
                            this.settings.save();
                            let theme = this.settings.theme.clone();
                            ActiveTheme::set(cx, &theme, this.settings.accent.as_deref());
                            cx.notify();
                        }))
                }))
            })
            .child(ui::label("ZOOM", cx))
            .child({
                let cur = self.settings.ui_scale;
                div().flex().gap_2().children([0.9f32, 1.0, 1.1, 1.25].into_iter().map(|z| {
                    let sel = (cur - z).abs() < 0.01;
                    div()
                        .id(SharedString::from(format!("zoom-{z}")))
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .bg(if sel { c(t.accent) } else { c(t.surface) })
                        .text_color(if sel { c(t.on_accent) } else { c(t.text) })
                        .child(format!("{}%", (z * 100.0).round()))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings.ui_scale = z;
                            this.settings.save();
                            cx.refresh_windows();
                            cx.notify();
                        }))
                }))
            })
            .child(self.toggle_row("compact", "Compact mode", "Fit more messages on screen: times instead of avatars.", self.settings.compact, |s| s.compact = !s.compact, cx))
    }

    fn render_plugins(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let master = self.plugins.master();
        let mut list = self.plugins.list();
        list.sort_by_key(|(m, _)| m.name);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Plugins", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_3()
                    .rounded_md()
                    .bg(c(t.surface))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child("Enable plugins"))
                            .child(div().text_sm().text_color(c(t.muted)).child("Master switch. Turning this off disables every plugin.")),
                    )
                    .child(ui::toggle("master", master, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.plugins.set_master(!master);
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(ui::button("import", "Import Vencord / Equicord settings", cx).on_click(cx.listener(|this, _, _, cx| this.import_vencord(cx))))
                    .children(self.notice.clone().map(|n| div().text_sm().text_color(c(t.muted)).child(n))),
            )
            .child(div().flex().flex_col().gap_1().children(list.into_iter().map(|(meta, on)| {
                let id = meta.id;
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .p_3()
                    .rounded_md()
                    .bg(c(t.surface))
                    .when(!master, |d| d.opacity(0.5))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(meta.name))
                            .child(div().text_sm().text_color(c(t.muted)).child(meta.description)),
                    )
                    .child(ui::toggle(SharedString::from(format!("p-{id}")), on, cx).on_click(cx.listener(move |this, _, _, cx| {
                        if this.plugins.master() {
                            this.plugins.set_enabled(id, !on);
                            cx.notify();
                        }
                    })))
            })))
    }

    fn render_voice(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let (inputs, outputs) = self.devices.get_or_insert_with(dc_voice::audio::list_devices).clone();
        let list = |kind: &'static str, names: Vec<String>, current: Option<String>, cx: &mut Context<Self>| {
            let mut all = vec![None];
            all.extend(names.into_iter().map(Some));
            div().flex().flex_col().gap_1().children(all.into_iter().enumerate().map(|(i, name)| {
                let selected = name == current;
                let label = name.clone().unwrap_or_else(|| "Default".into());
                div()
                    .id(SharedString::from(format!("{kind}-{i}")))
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(if selected { c(t.selected) } else { c(t.surface) })
                    .text_color(if selected { c(t.header) } else { c(t.text) })
                    .hover(|d| d.bg(c(t.hover)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if kind == "in" {
                            this.settings.input_device = name.clone();
                        } else {
                            this.settings.output_device = name.clone();
                        }
                        this.settings.save();
                        cx.notify();
                    }))
            }))
        };
        let ns = self.settings.noise_suppression;
        let ptt = self.settings.ptt_key;
        let sens = self.settings.sensitivity;
        let chip = |id: SharedString, label: &'static str, sel: bool| {
            div()
                .id(id)
                .px_3()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .bg(if sel { c(t.accent) } else { c(t.surface) })
                .text_color(if sel { c(t.on_accent) } else { c(t.text) })
                .child(label)
        };
        let keys: [(Option<u32>, &'static str); 7] =
            [(None, "Voice activity"), (Some(0xC0), "` key"), (Some(0x14), "Caps Lock"), (Some(0x56), "V"), (Some(0x05), "Mouse 4"), (Some(0x06), "Mouse 5"), (Some(0xA4), "Left Alt")];
        let levels: [(f32, &'static str); 3] = [(0.03, "Low"), (0.01, "Medium"), (0.004, "High")];
        let input_mode = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(ui::label("INPUT MODE", cx))
            .child(div().flex().flex_wrap().gap_2().children(keys.into_iter().map(|(k, label)| {
                chip(SharedString::from(format!("ptt-{label}")), label, ptt == k).on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.ptt_key = k;
                    this.settings.save();
                    cx.notify();
                }))
            })))
            .when(ptt.is_none(), |d| {
                d.child(ui::label("INPUT SENSITIVITY", cx)).child(div().flex().gap_2().children(levels.into_iter().map(|(v, label)| {
                    chip(SharedString::from(format!("sens-{label}")), label, (sens - v).abs() < 1e-6).on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.sensitivity = v;
                        this.settings.save();
                        cx.notify();
                    }))
                })))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_3()
                    .rounded_md()
                    .bg(c(t.surface))
                    .child(div().text_color(c(t.header)).child("Noise suppression"))
                    .child(ui::toggle("ns", ns, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.noise_suppression = !ns;
                        this.settings.save();
                        cx.notify();
                    }))),
            );
        let cams = dc_voice::screen::cameras();
        let cur_cam = self.settings.camera;
        let camera_list = div().flex().flex_col().gap_1().children(cams.into_iter().enumerate().map(|(i, name)| {
            let sel = i == cur_cam;
            div()
                .id(SharedString::from(format!("cam-{i}")))
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .bg(if sel { c(t.selected) } else { c(t.surface) })
                .text_color(if sel { c(t.header) } else { c(t.text) })
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.camera = i;
                    this.settings.save();
                    cx.notify();
                }))
        }));
        let cur_in = self.settings.input_device.clone();
        let cur_out = self.settings.output_device.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Voice", cx))
            .child(input_mode)
            .child(ui::label("INPUT DEVICE", cx))
            .child(list("in", inputs, cur_in, cx))
            .child(ui::label("OUTPUT DEVICE", cx))
            .child(list("out", outputs, cur_out, cx))
            .child(ui::label("CAMERA", cx))
            .child(camera_list)
            .child(div().text_sm().text_color(c(t.muted)).child("Device changes apply the next time you join a call."))
            .child(div().text_sm().text_color(c(t.muted)).child("Shortcuts that work anywhere in Windows: Ctrl+Shift+M mute, Ctrl+Shift+D deafen."))
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        self.update_status = Some("Checking…".into());
        self.update_ready = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r: Result<Option<String>, String> = crate::runtime::spawn(async {
                let http = reqwest::Client::new();
                let exe = std::env::current_exe().map_err(|e| e.to_string())?;
                match dc_updater::check(&http, env!("CARGO_PKG_VERSION")).await.map_err(|e| e.to_string())? {
                    None => Ok(None),
                    Some(up) => {
                        dc_updater::download(&http, &up, &exe).await.map_err(|e| e.to_string())?;
                        Ok(Some(up.version.to_string()))
                    }
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(None) => this.update_status = Some("You're on the latest version.".into()),
                    Ok(Some(v)) => {
                        this.update_status = Some(format!("Driftcord {v} is downloaded and ready.").into());
                        this.update_ready = true;
                    }
                    Err(e) => this.update_status = Some(format!("Couldn't check for updates: {e}").into()),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_updates(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let auto = self.settings.auto_update;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Updates", cx))
            .child(div().text_color(c(t.text)).child(format!("You have Driftcord {}", env!("CARGO_PKG_VERSION"))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(ui::button("check-updates", "Check for updates", cx).w(px(180.)).on_click(cx.listener(|this, _, _, cx| this.check_updates(cx))))
                    .when(self.update_ready, |d| {
                        d.child(ui::button("restart-now", "Restart now", cx).w(px(140.)).bg(c(t.success)).on_click(|_, _, cx| crate::main_view::restart_into_update(cx)))
                    }),
            )
            .children(self.update_status.clone().map(|s| div().text_sm().text_color(c(t.muted)).child(s)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .p_3()
                    .rounded_md()
                    .bg(c(t.surface))
                    .child(div().text_color(c(t.header)).child("Download updates automatically"))
                    .child(ui::toggle("auto-update", auto, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.auto_update = !auto;
                        this.settings.save();
                        cx.notify();
                    }))),
            )
    }

    fn render_windows(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let tray = self.settings.close_to_tray;
        let startup = self.settings.start_with_windows;
        let row = |title: &'static str, note: &'static str| {
            div()
                .flex()
                .flex_col()
                .child(div().text_color(c(t.header)).child(title))
                .child(div().text_sm().text_color(c(t.muted)).child(note))
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Windows Settings", cx))
            .child(
                div().flex().items_center().justify_between().p_3().rounded_md().bg(c(t.surface))
                    .child(row("Close to tray", "Closing the window keeps Driftcord running in the tray."))
                    .child(ui::toggle("tray", tray, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.settings.close_to_tray = !tray;
                        this.settings.save();
                        cx.notify();
                    }))),
            )
            .child(
                div().flex().items_center().justify_between().p_3().rounded_md().bg(c(t.surface))
                    .child(row("Open on startup", "Start Driftcord minimized when you sign in to Windows."))
                    .child(ui::toggle("startup", startup, cx).on_click(cx.listener(move |this, _, _, cx| {
                        match crate::desktop::set_start_with_windows(!startup) {
                            Ok(()) => {
                                this.settings.start_with_windows = !startup;
                                this.settings.save();
                            }
                            Err(e) => this.notice = Some(e.into()),
                        }
                        cx.notify();
                    }))),
            )
            .children(self.notice.clone().map(|n| div().text_sm().text_color(c(t.muted)).child(n)))
    }

    fn render_account(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let me = self.me.clone().unwrap_or_default();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .max_w(px(620.))
            .child(section_title("My Account", cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded_lg()
                    .overflow_hidden()
                    .bg(c(t.surface))
                    .child(div().h(px(80.)).bg(c(t.accent)))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_4()
                            .px_4()
                            .mt(px(-36.))
                            .pb_4()
                            .child(div().rounded_full().border_4().border_color(c(t.surface)).child(ui::avatar(me.avatar_url(160), 80.)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .pb_2()
                                    .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(c(t.header)).child(me.display_name().to_string()))
                                    .child(div().text_sm().text_color(c(t.muted)).child(format!("@{}", me.username))),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(ui::button("edit-profile", "Edit Profile", cx).w(px(160.)).on_click(cx.listener(|this, _, _, cx| {
                        this.tab = Tab::Profile;
                        cx.notify();
                    })))
                    .child(
                        ui::button("logout", "Log Out", cx)
                            .w(px(160.))
                            .bg(c(t.danger))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::LogOut))),
                    ),
            )
    }
}

fn section_title(text: &'static str, cx: &gpui::App) -> impl IntoElement {
    let t = tokens(cx);
    div().text_xl().font_weight(FontWeight::BOLD).text_color(c(t.header)).child(text)
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let tabs = [(Tab::Account, "My Account"), (Tab::Profile, "Profile"), (Tab::Appearance, "Appearance"), (Tab::Notifications, "Notifications"), (Tab::Voice, "Voice & Video"), (Tab::Keybinds, "Keybinds"), (Tab::Plugins, "Plugins"), (Tab::Updates, "Updates"), (Tab::Windows, "Windows Settings"), (Tab::Advanced, "Advanced")];
        let content = match self.tab {
            Tab::Appearance => self.render_appearance(cx).into_any_element(),
            Tab::Profile => self.render_profile_tab(cx).into_any_element(),
            Tab::Notifications => self.render_notifications(cx).into_any_element(),
            Tab::Keybinds => self.render_keybinds(cx).into_any_element(),
            Tab::Advanced => self.render_advanced(cx).into_any_element(),
            Tab::Voice => self.render_voice(cx).into_any_element(),
            Tab::Plugins => self.render_plugins(cx).into_any_element(),
            Tab::Updates => self.render_updates(cx).into_any_element(),
            Tab::Windows => self.render_windows(cx).into_any_element(),
            Tab::Account => self.render_account(cx).into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .bg(c(t.chat))
            .child(
                div()
                    .w(px(220.))
                    .h_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_4()
                    .bg(c(t.sidebar))
                    .child(div().px_2().pb_2().text_xs().font_weight(FontWeight::BOLD).text_color(c(t.muted)).child("SETTINGS"))
                    .children(tabs.into_iter().map(|(tab, name)| {
                        let selected = self.tab == tab;
                        div()
                            .id(name)
                            .px_2()
                            .py(px(6.))
                            .rounded_md()
                            .cursor_pointer()
                            .text_color(if selected { c(t.header) } else { c(t.muted) })
                            .when(selected, |d| d.bg(c(t.selected)))
                            .hover(|d| d.bg(c(t.hover)))
                            .child(name)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tab = tab;
                                this.notice = None;
                                cx.notify();
                            }))
                    })),
            )
            .child(div().id("settings-body").flex_1().h_full().overflow_y_scroll().p_8().child(content))
            .child(
                div().p_4().child(
                    div()
                        .id("close-settings")
                        .size(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_2()
                        .border_color(c(t.muted))
                        .text_color(c(t.muted))
                        .cursor_pointer()
                        .child("✕")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Close))),
                ),
            )
    }
}
