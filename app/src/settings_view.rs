//! Settings: account, app, and Driftcord sections, Discord-style.

use crate::config::Settings;
use crate::input::TextInput;
use crate::theme::{c, ca, tokens, ActiveTheme};
use crate::ui;
use dc_core::Snowflake;
use dc_plugins::{Category, OptionKind, Registry};
use dc_themes::{Color, Palette, Theme};
use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, ClipboardItem, Context, Div, Entity, EventEmitter, FontWeight,
    PathPromptOptions, SharedString, Subscription, Window,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub enum Event {
    Close,
    LogOut,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Account,
    Profile,
    Privacy,
    Devices,
    Appearance,
    Accessibility,
    Chat,
    Voice,
    Notifications,
    Keybinds,
    Windows,
    Streamer,
    Advanced,
    Themes,
    Plugins,
    Updates,
    Backup,
    About,
}

const GROUPS: &[(&str, &[(Tab, &str)])] = &[
    ("USER SETTINGS", &[(Tab::Account, "My Account"), (Tab::Profile, "Profile"), (Tab::Privacy, "Privacy & Safety"), (Tab::Devices, "Devices")]),
    (
        "APP SETTINGS",
        &[
            (Tab::Appearance, "Appearance"),
            (Tab::Accessibility, "Accessibility"),
            (Tab::Chat, "Chat"),
            (Tab::Voice, "Voice & Video"),
            (Tab::Notifications, "Notifications"),
            (Tab::Keybinds, "Keybinds"),
            (Tab::Windows, "Windows Settings"),
            (Tab::Streamer, "Streamer Mode"),
            (Tab::Advanced, "Advanced"),
        ],
    ),
    ("DRIFTCORD", &[(Tab::Themes, "Themes"), (Tab::Plugins, "Plugins"), (Tab::Updates, "Updates"), (Tab::Backup, "Backup & Restore"), (Tab::About, "About")]),
];

const SLOTS: [(&str, &str); 9] = [
    ("Server list", "The far-left strip"),
    ("Channel list", "Channels and DMs"),
    ("Chat", "Where messages show"),
    ("Cards", "Popups and menus"),
    ("Message box", "Text inputs"),
    ("Text", "Normal text"),
    ("Muted text", "Timestamps and hints"),
    ("Headings", "Names and titles"),
    ("Accent", "Buttons and highlights"),
];

fn slots_of(p: &Palette) -> [Color; 9] {
    [p.base0, p.base1, p.base2, p.surface, p.input, p.text, p.muted, p.header, p.accent]
}

fn palette_of(v: [Color; 9]) -> Palette {
    Palette { base0: v[0], base1: v[1], base2: v[2], surface: v[3], input: v[4], text: v[5], muted: v[6], header: v[7], accent: v[8] }
}

struct ThemeEditor {
    /// Editing an existing custom theme (keeps its id).
    id: Option<String>,
    name: Entity<TextInput>,
    slots: Vec<Entity<TextInput>>,
    /// Last good value of each slot, so a half-typed hex doesn't flash.
    last: [Color; 9],
}

pub struct SettingsView {
    client: dc_core::Client,
    plugins: Arc<Registry>,
    tab: Tab,
    settings: Settings,
    notice: Option<SharedString>,
    audio_devices: Option<(Vec<String>, Vec<String>)>,
    me: Option<dc_core::User>,
    update_status: Option<SharedString>,
    update_ready: bool,
    display_name: Entity<TextInput>,
    bio: Entity<TextInput>,
    plugin_search: Entity<TextInput>,
    plugin_cat: Option<Category>,
    expanded: Option<&'static str>,
    option_inputs: HashMap<String, Entity<TextInput>>,
    sessions: Option<Result<Vec<Value>, String>>,
    changelog: Option<Result<Vec<(String, String, String)>, String>>,
    editor: Option<ThemeEditor>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<Event> for SettingsView {}

impl SettingsView {
    pub fn new(client: dc_core::Client, plugins: Arc<Registry>, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let me = client.store.read().me.clone();
        let display_name = cx.new(|cx| {
            let mut i = TextInput::new(cx, "Display name");
            if let Some(n) = me.as_ref().and_then(|u| u.global_name.clone()) {
                i.set_text(n, cx);
            }
            i
        });
        let bio = cx.new(|cx| TextInput::new(cx, "Tell people about yourself").multiline());
        let plugin_search = cx.new(|cx| TextInput::new(cx, "Search plugins"));
        let subs = vec![cx.observe(&plugin_search, |_, _, cx| cx.notify())];
        Self {
            client,
            plugins,
            tab: Tab::Account,
            settings: Settings::load(),
            notice: None,
            audio_devices: None,
            me,
            update_status: None,
            update_ready: false,
            display_name,
            bio,
            plugin_search,
            plugin_cat: None,
            expanded: None,
            option_inputs: HashMap::new(),
            sessions: None,
            changelog: None,
            editor: None,
            _subs: subs,
        }
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.notice = None;
        match tab {
            Tab::Devices if self.sessions.is_none() => self.load_sessions(cx),
            Tab::About if self.changelog.is_none() => self.load_changelog(cx),
            _ => {}
        }
        cx.notify();
    }

    fn say(&mut self, msg: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.notice = Some(msg.into());
        cx.notify();
    }

    // ── Shared pieces ───────────────────────────────────────────────────────

    fn card(&self, title: impl Into<SharedString>, note: impl Into<SharedString>, right: impl IntoElement, cx: &Context<Self>) -> Div {
        let t = tokens(cx);
        let note: SharedString = note.into();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .px_4()
            .py_3()
            .rounded_lg()
            .bg(c(t.surface))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .min_w_0()
                    .flex_1()
                    .child(div().font_weight(FontWeight::MEDIUM).text_color(c(t.header)).child(title.into()))
                    .when(!note.is_empty(), |d| d.child(div().text_sm().text_color(c(t.muted)).child(note))),
            )
            .child(right)
    }

    fn toggle_row(&self, id: &'static str, title: &'static str, note: &'static str, on: bool, f: impl Fn(&mut Settings) + 'static, cx: &mut Context<Self>) -> Div {
        let toggle = ui::toggle(id, on, cx).on_click(cx.listener(move |this, _, _, cx| {
            f(&mut this.settings);
            this.settings.save();
            cx.refresh_windows();
            cx.notify();
        }));
        self.card(title, note, toggle, cx)
    }

    /// A row of pill choices.
    fn chips<T: Clone + PartialEq + 'static>(
        &self,
        prefix: &'static str,
        options: Vec<(T, String)>,
        current: T,
        pick: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let t = tokens(cx);
        let pick = Rc::new(pick);
        div().flex().flex_wrap().gap_2().children(options.into_iter().enumerate().map(|(i, (v, label))| {
            let sel = v == current;
            let pick = pick.clone();
            div()
                .id(SharedString::from(format!("{prefix}-{i}")))
                .px_3()
                .py(px(6.))
                .rounded_full()
                .cursor_pointer()
                .text_sm()
                .border_1()
                .border_color(if sel { c(t.accent) } else { c(t.border) })
                .bg(if sel { c(t.accent) } else { c(t.surface) })
                .text_color(if sel { c(t.on_accent) } else { c(t.text) })
                .when(!sel, |d| d.hover(|d| d.bg(c(t.hover))))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    pick(this, v.clone(), cx);
                    cx.refresh_windows();
                    cx.notify();
                }))
        }))
    }

    fn notice_line(&self, cx: &Context<Self>) -> Option<Div> {
        let t = tokens(cx);
        self.notice.clone().map(|n| div().text_sm().text_color(c(t.muted)).child(n))
    }

    // ── User settings ───────────────────────────────────────────────────────

    fn save_profile(&mut self, cx: &mut Context<Self>) {
        let rest = self.client.rest.clone();
        let name = self.display_name.read(cx).text();
        let bio = self.bio.read(cx).text();
        self.say("Saving…", cx);
        cx.spawn(async move |this, cx| {
            let r = crate::runtime::spawn(async move { rest.update_profile(Some(&name), (!bio.is_empty()).then_some(bio.as_str())).await }).await;
            let _ = this.update(cx, |this, cx| {
                let msg = match r {
                    Ok(()) => "Saved.".to_string(),
                    Err(e) => format!("Couldn't save: {e}"),
                };
                this.say(msg, cx);
            });
        })
        .detach();
    }

    fn render_account(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let me = self.me.clone().unwrap_or_default();
        let id = me.id;
        let s = &self.settings;
        let name = if s.streamer_mode { "Hidden (Streamer Mode)".to_string() } else { me.display_name().to_string() };
        let handle = if s.streamer_mode { "@••••••".to_string() } else { format!("@{}", me.username) };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(section_title("My Account", cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded_xl()
                    .bg(c(t.surface))
                    .child(div().h(px(100.)).rounded_t_xl().bg(c(t.accent)))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap_4()
                            .px_4()
                            .mt(px(-40.))
                            .child(div().rounded_full().border_4().border_color(c(t.surface)).bg(c(t.surface)).child(ui::avatar(me.avatar_url(160), 84.)))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .pb_2()
                                    .flex_1()
                                    .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(c(t.header)).child(name))
                                    .child(div().text_sm().text_color(c(t.muted)).child(handle)),
                            )
                            .child(div().pb_3().child(ui::button("edit-profile", "Edit Profile", cx).on_click(cx.listener(|this, _, _, cx| this.set_tab(Tab::Profile, cx))))),
                    )
                    .child(
                        div()
                            .m_4()
                            .p_4()
                            .rounded_lg()
                            .bg(c(t.chat))
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(info_row("DISPLAY NAME", me.display_name().to_string(), cx))
                            .child(info_row("USERNAME", me.username.clone(), cx))
                            .when(s.developer_mode, |d| d.child(info_row("USER ID", id.to_string(), cx))),
                    ),
            )
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child("Password and sign-in"))
            .child(div().text_sm().text_color(c(t.muted)).child("Change your password, email, or two-factor settings on discord.com — Driftcord never sees your password after you sign in."))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(ui::button("open-web-account", "Open account security", cx).on_click(|_, _, cx| cx.open_url("https://discord.com/settings/account")))
                    .child(ui::button("logout", "Log Out", cx).bg(c(t.danger)).on_click(cx.listener(|_, _, _, cx| cx.emit(Event::LogOut)))),
            )
    }

    fn render_profile(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let me = self.me.clone().unwrap_or_default();
        div()
            .flex()
            .gap_8()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .flex_1()
                    .max_w(px(460.))
                    .child(section_title("Profile", cx))
                    .child(ui::label("DISPLAY NAME", cx))
                    .child(ui::field(self.display_name.clone(), cx))
                    .child(ui::label("ABOUT ME", cx))
                    .child(ui::field(self.bio.clone(), cx).min_h(px(90.)))
                    .child(div().text_xs().text_color(c(t.muted)).child("Leave About Me empty to keep your current one. Shift+Enter for a new line."))
                    .child(div().flex().gap_3().items_center().child(ui::button("save-profile", "Save Changes", cx).on_click(cx.listener(|this, _, _, cx| this.save_profile(cx)))).children(self.notice_line(cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(ui::label("PREVIEW", cx))
                    .child(
                        div()
                            .w(px(280.))
                            .rounded_xl()
                            .bg(c(t.surface))
                            .shadow_lg()
                            .child(div().h(px(60.)).rounded_t_xl().bg(c(t.accent)))
                            .child(div().px_4().mt(px(-30.)).child(div().rounded_full().border_4().border_color(c(t.surface)).w(px(68.)).child(ui::avatar(me.avatar_url(128), 60.))))
                            .child(
                                div()
                                    .p_4()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .child(div().text_lg().font_weight(FontWeight::BOLD).text_color(c(t.header)).child({
                                        let n = self.display_name.read(cx).text();
                                        if n.is_empty() { me.display_name().to_string() } else { n }
                                    }))
                                    .child(div().text_sm().text_color(c(t.muted)).child(me.username.clone())),
                            ),
                    ),
            )
    }

    fn render_privacy(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let blocked: Vec<dc_core::User> = {
            let st = self.client.store.read();
            let mut v: Vec<_> = st
                .relationships
                .iter()
                .filter(|(_, k)| **k == 2)
                .map(|(id, _)| st.users.get(id).cloned().unwrap_or_else(|| dc_core::User { id: *id, username: id.to_string(), ..Default::default() }))
                .collect();
            v.sort_by_key(|u| u.display_name().to_lowercase());
            v
        };
        let privacy_plugins: Vec<_> = self.plugins.list().into_iter().filter(|(m, _)| m.category == Category::Privacy).collect();
        let count = blocked.len();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Privacy & Safety", cx))
            .child(ui::label("PRIVACY TOOLS", cx))
            .children(privacy_plugins.into_iter().map(|(meta, on)| {
                let id = meta.id;
                let toggle = ui::toggle(SharedString::from(format!("pp-{id}")), on, cx).on_click(cx.listener(move |this, _, _, cx| {
                    this.plugins.set_enabled(id, !on);
                    cx.notify();
                }));
                self.card(meta.name, meta.description, toggle, cx)
            }))
            .child(div().pt_3().child(ui::label("BLOCKED USERS", cx)))
            .child(div().text_sm().text_color(c(t.muted)).child(if count == 0 {
                "You haven't blocked anyone.".to_string()
            } else {
                format!("{count} blocked. Their messages are hidden behind a \"Blocked message\" bar.")
            }))
            .children(blocked.into_iter().map(|u| {
                let uid = u.id;
                let unblock = div()
                    .id(SharedString::from(format!("unblock-{uid}")))
                    .px_3()
                    .py(px(6.))
                    .rounded_md()
                    .border_1()
                    .border_color(c(t.border))
                    .text_sm()
                    .text_color(c(t.header))
                    .cursor_pointer()
                    .hover(|d| d.bg(c(t.hover)))
                    .child("Unblock")
                    .on_click(cx.listener(move |this, _, _, cx| this.unblock(uid, cx)));
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .py_2()
                    .rounded_lg()
                    .bg(c(t.surface))
                    .child(ui::avatar(u.avatar_url(64), 32.))
                    .child(div().flex().flex_col().flex_1().child(div().text_color(c(t.header)).child(u.display_name().to_string())).child(div().text_xs().text_color(c(t.muted)).child(u.username.clone())))
                    .child(unblock)
            }))
            .children(self.notice_line(cx))
    }

    fn unblock(&mut self, user: Snowflake, cx: &mut Context<Self>) {
        let rest = self.client.rest.clone();
        cx.spawn(async move |this, cx| {
            let r = crate::runtime::spawn(async move { rest.set_relationship(user, false).await }).await;
            let _ = this.update(cx, |this, cx| match r {
                Ok(()) => this.say("Unblocked.", cx),
                Err(e) => this.say(format!("Couldn't unblock: {e}"), cx),
            });
        })
        .detach();
    }

    fn load_sessions(&mut self, cx: &mut Context<Self>) {
        let rest = self.client.rest.clone();
        self.sessions = None;
        cx.spawn(async move |this, cx| {
            let r = crate::runtime::spawn(async move { rest.sessions().await.map_err(|e| e.to_string()) }).await;
            let _ = this.update(cx, |this, cx| {
                this.sessions = Some(r);
                cx.notify();
            });
        })
        .detach();
    }

    fn log_out_sessions(&mut self, hashes: Vec<String>, cx: &mut Context<Self>) {
        if hashes.is_empty() {
            return;
        }
        let rest = self.client.rest.clone();
        self.say("Logging out…", cx);
        cx.spawn(async move |this, cx| {
            let r = crate::runtime::spawn(async move { rest.logout_sessions(&hashes).await }).await;
            let _ = this.update(cx, |this, cx| {
                match r {
                    Ok(()) => this.say("Done.", cx),
                    Err(e) => this.say(format!("Couldn't log out: {e}"), cx),
                }
                this.load_sessions(cx);
            });
        })
        .detach();
    }

    fn render_devices(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        if !self.plugins.is_enabled("BetterSessions") {
            return div()
                .flex()
                .flex_col()
                .gap_3()
                .child(section_title("Devices", cx))
                .child(div().text_sm().text_color(c(t.muted)).child("The Better Sessions plugin is off, so your device list is hidden."))
                .child(div().child(ui::button("enable-sessions", "Turn on Better Sessions", cx).on_click(cx.listener(|this, _, _, cx| {
                    this.plugins.set_enabled("BetterSessions", true);
                    this.load_sessions(cx);
                    cx.notify();
                }))));
        }
        let body = match &self.sessions {
            None => div().text_color(c(t.muted)).child("Loading your devices…").into_any_element(),
            Some(Err(e)) => div().text_color(c(t.danger)).child(format!("Couldn't load devices: {e}")).into_any_element(),
            Some(Ok(list)) if list.is_empty() => div().text_color(c(t.muted)).child("No other devices are signed in.").into_any_element(),
            Some(Ok(list)) => {
                let all: Vec<String> = list.iter().filter_map(|s| s["id_hash"].as_str().map(String::from)).collect();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(list.iter().enumerate().map(|(i, s)| {
                        let info = &s["client_info"];
                        let os = info["os"].as_str().unwrap_or("Unknown");
                        let platform = info["platform"].as_str().unwrap_or("");
                        let location = info["location"].as_str().unwrap_or("");
                        let when = s["approx_last_used_time"].as_str().map(crate::format::timestamp_iso).unwrap_or_default();
                        let hash = s["id_hash"].as_str().unwrap_or_default().to_string();
                        let title = if platform.is_empty() { os.to_string() } else { format!("{os} · {platform}") };
                        let note = [location.to_string(), when].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ");
                        let glyph = if os.to_lowercase().contains("ios") || os.to_lowercase().contains("android") { "📱" } else { "💻" };
                        let out = div()
                            .id(SharedString::from(format!("logout-dev-{i}")))
                            .px_3()
                            .py(px(6.))
                            .rounded_md()
                            .border_1()
                            .border_color(c(t.border))
                            .text_sm()
                            .text_color(c(t.danger))
                            .cursor_pointer()
                            .hover(|d| d.bg(c(t.hover)))
                            .child("Log out")
                            .on_click(cx.listener(move |this, _, _, cx| this.log_out_sessions(vec![hash.clone()], cx)));
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_4()
                            .py_3()
                            .rounded_lg()
                            .bg(c(t.surface))
                            .child(div().size(px(40.)).flex_none().rounded_full().bg(c(t.chat)).flex().items_center().justify_center().text_lg().child(glyph))
                            .child(div().flex().flex_col().flex_1().child(div().text_color(c(t.header)).child(title)).child(div().text_sm().text_color(c(t.muted)).child(note)))
                            .child(out)
                    }))
                    .child(div().pt_2().child(ui::button("logout-all", "Log out of all other devices", cx).bg(c(t.danger)).on_click(cx.listener(move |this, _, _, cx| this.log_out_sessions(all.clone(), cx)))))
                    .into_any_element()
            }
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Devices", cx))
            .child(div().text_sm().text_color(c(t.muted)).child("Other places your account is signed in. If you don't recognize one, log it out and change your password."))
            .child(body)
            .child(div().child(ui::link_button("refresh-devices", "Refresh", cx).on_click(cx.listener(|this, _, _, cx| this.load_sessions(cx)))))
            .children(self.notice_line(cx))
    }

    // ── App settings ────────────────────────────────────────────────────────

    fn set_theme(&mut self, id: String, cx: &mut Context<Self>) {
        self.settings.theme = id.clone();
        self.settings.save();
        ActiveTheme::set(cx, &id, self.settings.accent.as_deref());
        cx.notify();
    }

    fn theme_tile(&self, th: &Theme, small: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let t = tokens(cx);
        let p = th.palette;
        let selected = th.id == cx.global::<ActiveTheme>().id;
        let id = th.id.clone();
        let w = if small { 150. } else { 196. };
        div()
            .id(SharedString::from(format!("theme-{}-{small}", th.id)))
            .w(px(w))
            .flex()
            .flex_col()
            .rounded_lg()
            .cursor_pointer()
            .border_2()
            .border_color(if selected { c(t.accent) } else { c(t.border) })
            .hover(|d| d.shadow_md())
            .child(
                div()
                    .h(px(if small { 56. } else { 76. }))
                    .rounded_t_md()
                    .flex()
                    .child(div().w(px(18.)).h_full().rounded_tl_md().bg(c(p.base0)).flex().flex_col().items_center().pt_1().gap_1().child(div().size(px(10.)).rounded_full().bg(c(p.accent))).child(div().size(px(10.)).rounded_full().bg(c(p.surface))))
                    .child(div().w(px(42.)).h_full().bg(c(p.base1)).p_1().flex().flex_col().gap_1().child(div().h(px(4.)).w(px(28.)).rounded_sm().bg(c(p.muted))).child(div().h(px(4.)).w(px(22.)).rounded_sm().bg(c(p.text))))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .rounded_tr_md()
                            .bg(c(p.base2))
                            .p_2()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().h(px(5.)).w(px(46.)).rounded_sm().bg(c(p.header)))
                            .child(div().h(px(5.)).w(px(64.)).rounded_sm().bg(c(p.text)))
                            .child(div().h(px(5.)).w(px(30.)).rounded_sm().bg(c(p.accent)))
                            .child(div().mt_auto().h(px(9.)).w_full().rounded_sm().bg(c(p.input))),
                    ),
            )
            .child(
                div()
                    .px_2()
                    .py(px(6.))
                    .rounded_b_md()
                    .bg(c(t.surface))
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().min_w_0().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(th.name.clone()))
                    .when(selected, |d| d.child(crate::icons::icon(crate::icons::Icon::check, 14., c(t.accent)))),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.set_theme(id.clone(), cx)))
    }

    fn render_appearance(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let themes = cx.global::<ActiveTheme>().themes.clone();
        let active = cx.global::<ActiveTheme>().id.clone();
        let s = self.settings.clone();
        let quick: Vec<Theme> = {
            let mut q: Vec<Theme> = themes.iter().take(5).cloned().collect();
            if !q.iter().any(|x| x.id == active) {
                if let Some(a) = themes.iter().find(|x| x.id == active) {
                    q.insert(0, a.clone());
                    q.truncate(5);
                }
            }
            q
        };
        let swatches: [Option<u32>; 10] = [None, Some(0x5865f2), Some(0x4fa3ff), Some(0x23a55a), Some(0xf0b232), Some(0xff8a4c), Some(0xf23f43), Some(0xe05a96), Some(0xa77bf3), Some(0x7cc4c9)];
        let theme_accent = themes.iter().find(|x| x.id == active).map(|x| x.palette.accent).unwrap_or(t.accent);
        let accent_row = div().flex().gap_2().children(swatches.into_iter().map(|sw| {
            let hex = sw.map(|v| format!("#{v:06x}"));
            let selected = hex == s.accent;
            let color = sw.map(Color).unwrap_or(theme_accent);
            div()
                .id(SharedString::from(format!("accent-{}", hex.clone().unwrap_or_default())))
                .size(px(34.))
                .rounded_full()
                .cursor_pointer()
                .bg(c(color))
                .flex()
                .items_center()
                .justify_center()
                .border_2()
                .border_color(if selected { c(t.header).into() } else { ca(t.border, 0.0) })
                .when(selected, |d| d.child(crate::icons::icon(crate::icons::Icon::check, 16., c(color.on()))))
                .when(sw.is_none(), |d| d.tooltip(ui::tooltip("Theme default")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.settings.accent = hex.clone();
                    this.settings.save();
                    let theme = this.settings.theme.clone();
                    ActiveTheme::set(cx, &theme, this.settings.accent.as_deref());
                    cx.notify();
                }))
        }));
        let preview_size = s.chat_font_size;
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Appearance", cx))
            .child(ui::label("THEME", cx))
            .child(div().flex().flex_wrap().gap_3().children(quick.iter().map(|th| self.theme_tile(th, true, cx))).child(
                div()
                    .id("all-themes")
                    .w(px(150.))
                    .h(px(90.))
                    .rounded_lg()
                    .border_2()
                    .border_dashed()
                    .border_color(c(t.border))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_1()
                    .cursor_pointer()
                    .text_color(c(t.muted))
                    .hover(|d| d.text_color(c(t.header)).bg(c(t.hover)))
                    .child(crate::icons::icon(crate::icons::Icon::plus, 18., c(t.muted)))
                    .child(div().text_sm().child(format!("All {} themes", themes.len())))
                    .on_click(cx.listener(|this, _, _, cx| this.set_tab(Tab::Themes, cx))),
            ))
            .child(ui::label("ACCENT COLOR", cx))
            .child(accent_row)
            .child(ui::label("CHAT FONT SIZE", cx))
            .child(self.chips("font", [12.0f32, 14., 15., 16., 18., 20.].into_iter().map(|v| (v as i32, format!("{v}px"))).collect(), s.chat_font_size as i32, |this, v, _| {
                this.settings.chat_font_size = v as f32;
                this.settings.save();
            }, cx))
            .child(
                div()
                    .p_4()
                    .rounded_lg()
                    .bg(c(t.chat))
                    .border_1()
                    .border_color(c(t.border))
                    .flex()
                    .gap_3()
                    .child(div().size(px(36.)).rounded_full().bg(c(t.accent)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .text_size(px(preview_size))
                            .child(div().flex().gap_2().items_baseline().child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child("Driftcord")).child(div().text_xs().text_color(c(t.muted)).child(crate::format::short_time_now())))
                            .child(div().text_color(c(t.text)).child("Look at me, I'm a preview of your chat text!")),
                    ),
            )
            .child(ui::label("SPACE BETWEEN MESSAGE GROUPS", cx))
            .child(self.chips("spacing", vec![(4, "Tight".to_string()), (8, "4px".into()), (16, "16px (default)".into()), (24, "24px".into())], s.message_spacing as i32, |this, v, _| {
                this.settings.message_spacing = v as f32;
                this.settings.save();
            }, cx))
            .child(ui::label("ZOOM", cx))
            .child(self.chips("zoom", [80i32, 90, 100, 110, 125, 150].into_iter().map(|z| (z, format!("{z}%"))).collect(), (s.ui_scale * 100.0).round() as i32, |this, v, _| {
                this.settings.ui_scale = v as f32 / 100.0;
                this.settings.save();
            }, cx))
            .child(div().pt_2().child(ui::label("LAYOUT", cx)))
            .child(self.toggle_row("compact", "Compact mode", "Fit more messages on screen: small times instead of avatars.", s.compact, |s| s.compact = !s.compact, cx))
            .child(self.toggle_row("memberlist", "Show member list", "Show who's in the server on the right side of chat.", s.show_member_list, |s| s.show_member_list = !s.show_member_list, cx))
            .child(self.toggle_row("hidemuted", "Hide muted channels", "Muted channels disappear from the channel list unless they have mentions.", s.hide_muted_channels, |s| s.hide_muted_channels = !s.hide_muted_channels, cx))
    }

    fn render_accessibility(&self, cx: &mut Context<Self>) -> Div {
        let s = self.settings.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Accessibility", cx))
            .child(self.toggle_row("motion", "Reduce motion", "Turns off fades, slides and other animations.", s.reduce_motion, |s| s.reduce_motion = !s.reduce_motion, cx))
            .child(self.toggle_row("ulinks", "Always underline links", "Makes links easier to spot in messages.", s.underline_links, |s| s.underline_links = !s.underline_links, cx))
            .child(self.toggle_row("rolecolors", "Show role colors in names", "Color people's names by their highest role.", s.role_colors, |s| s.role_colors = !s.role_colors, cx))
            .child(self.toggle_row("animemoji", "Play animated emoji", "When off, animated emoji show their first frame.", s.animate_emoji, |s| s.animate_emoji = !s.animate_emoji, cx))
            .child(self.toggle_row("typing", "Show who's typing", "The \"… is typing\" line under the message box.", s.show_typing, |s| s.show_typing = !s.show_typing, cx))
            .child(div().text_sm().text_color(c(tokens(cx).muted)).child("Text size and zoom are under Appearance."))
    }

    fn render_chat(&self, cx: &mut Context<Self>) -> Div {
        let s = self.settings.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Chat", cx))
            .child(ui::label("DISPLAY", cx))
            .child(self.toggle_row("t24", "24-hour time", "Show 13:45 instead of 1:45 PM.", s.time_24h, |s| s.time_24h = !s.time_24h, cx))
            .child(self.toggle_row("embeds", "Show link previews", "Cards for links people post (YouTube, articles, tweets).", s.show_embeds, |s| s.show_embeds = !s.show_embeds, cx))
            .child(self.toggle_row("inline", "Show images and videos in chat", "When off, attachments show as links you can click.", s.inline_media, |s| s.inline_media = !s.inline_media, cx))
            .child(self.toggle_row("reactions", "Show emoji reactions", "The little emoji counters under messages.", s.show_reactions, |s| s.show_reactions = !s.show_reactions, cx))
            .child(self.toggle_row("spoilers", "Always reveal spoilers", "Show ||spoiler|| text without clicking.", s.reveal_spoilers, |s| s.reveal_spoilers = !s.reveal_spoilers, cx))
            .child(ui::label("TYPING", cx))
            .child(self.toggle_row("emoticons", "Turn emoticons into emoji", "Typing :) sends 🙂, <3 sends ❤️, and so on.", s.convert_emoticons, |s| s.convert_emoticons = !s.convert_emoticons, cx))
    }

    fn render_voice(&mut self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let (inputs, outputs) = self.audio_devices.get_or_insert_with(dc_voice::audio::list_devices).clone();
        let s = self.settings.clone();
        let opts = |names: Vec<String>| {
            let mut v = vec![(None, "Default".to_string())];
            v.extend(names.into_iter().map(|n| (Some(n.clone()), n)));
            v
        };
        let keys: Vec<(Option<u32>, String)> = [(None, "Voice activity"), (Some(0xC0), "` key"), (Some(0x14), "Caps Lock"), (Some(0x56), "V"), (Some(0x05), "Mouse 4"), (Some(0x06), "Mouse 5"), (Some(0xA4), "Left Alt")]
            .into_iter()
            .map(|(k, l)| (k, l.to_string()))
            .collect();
        let levels: Vec<(i32, String)> = vec![(30, "Low".into()), (10, "Medium".into()), (4, "High".into())];
        let cams: Vec<(usize, String)> = dc_voice::screen::cameras().into_iter().enumerate().collect();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Voice & Video", cx))
            .child(
                div()
                    .flex()
                    .gap_6()
                    .child(div().flex_1().flex().flex_col().gap_2().child(ui::label("INPUT DEVICE", cx)).child(self.chips("in", opts(inputs), s.input_device.clone(), |this, v, _| {
                        this.settings.input_device = v;
                        this.settings.save();
                    }, cx)))
                    .child(div().flex_1().flex().flex_col().gap_2().child(ui::label("OUTPUT DEVICE", cx)).child(self.chips("out", opts(outputs), s.output_device.clone(), |this, v, _| {
                        this.settings.output_device = v;
                        this.settings.save();
                    }, cx))),
            )
            .child(ui::label("INPUT MODE", cx))
            .child(self.chips("ptt", keys, s.ptt_key, |this, v, _| {
                this.settings.ptt_key = v;
                this.settings.save();
            }, cx))
            .when(s.ptt_key.is_none(), |d| {
                d.child(ui::label("INPUT SENSITIVITY", cx)).child(self.chips("sens", levels, (s.sensitivity * 1000.0).round() as i32, |this, v, _| {
                    this.settings.sensitivity = v as f32 / 1000.0;
                    this.settings.save();
                }, cx))
            })
            .child(self.toggle_row("ns", "Noise suppression", "Filters out keyboard clicks, fans and background noise.", s.noise_suppression, |s| s.noise_suppression = !s.noise_suppression, cx))
            .child(self.toggle_row("vsounds", "Join and leave sounds", "A chime when people join or leave your call, and when you mute.", s.voice_sounds, |s| s.voice_sounds = !s.voice_sounds, cx))
            .child(ui::label("CAMERA", cx))
            .child(if cams.is_empty() {
                div().text_sm().text_color(c(t.muted)).child("No camera found.")
            } else {
                self.chips("cam", cams, s.camera, |this, v, _| {
                    this.settings.camera = v;
                    this.settings.save();
                }, cx)
            })
            .child(div().text_sm().text_color(c(t.muted)).child("Device changes apply the next time you join a call. Shortcuts that work anywhere: Ctrl+Shift+M mute, Ctrl+Shift+D deafen."))
    }

    fn render_notifications(&self, cx: &mut Context<Self>) -> Div {
        let s = self.settings.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Notifications", cx))
            .child(self.toggle_row("desk", "Desktop notifications", "Pop-ups for DMs and mentions when you're not looking at that chat.", s.desktop_notifications, |s| s.desktop_notifications = !s.desktop_notifications, cx))
            .child(self.toggle_row("dmsonly", "Only notify me about DMs", "Skip pop-ups for server @mentions.", s.notify_all_dms_only, |s| s.notify_all_dms_only = !s.notify_all_dms_only, cx))
            .child(self.toggle_row("msnd", "Message sound", "A short sound for new DMs and mentions.", s.message_sound, |s| s.message_sound = !s.message_sound, cx))
            .child(self.toggle_row("vsnd", "Voice sounds", "Join, leave, mute and deafen chimes in calls.", s.voice_sounds, |s| s.voice_sounds = !s.voice_sounds, cx))
            .child(div().text_sm().text_color(c(tokens(cx).muted)).child("Do Not Disturb (click your name at the bottom left) silences everything. Muted servers and channels never notify."))
    }

    fn render_keybinds(&self, cx: &mut Context<Self>) -> Div {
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
        ];
        div().flex().flex_col().gap_2().child(section_title("Keybinds", cx)).children(keys.into_iter().map(|(k, d)| {
            div()
                .flex()
                .items_center()
                .gap_4()
                .px_4()
                .py_3()
                .rounded_lg()
                .bg(c(t.surface))
                .child(div().flex().gap_1().w(px(230.)).flex_none().children(k.split(" / ").enumerate().map(|(i, part)| {
                    div()
                        .flex()
                        .gap_1()
                        .when(i > 0, |d| d.child(div().text_color(c(t.muted)).child("/")))
                        .children(part.split('+').map(|key| div().px_2().py(px(2.)).rounded_md().border_1().border_b_2().border_color(c(t.border)).bg(c(t.rail)).text_sm().text_color(c(t.header)).child(key.to_string())))
                })))
                .child(div().text_sm().text_color(c(t.text)).child(d))
        }))
    }

    fn render_windows(&self, cx: &mut Context<Self>) -> Div {
        let s = self.settings.clone();
        let startup = s.start_with_windows;
        let toggle = ui::toggle("startup", startup, cx).on_click(cx.listener(move |this, _, _, cx| {
            match crate::desktop::set_start_with_windows(!startup) {
                Ok(()) => {
                    this.settings.start_with_windows = !startup;
                    this.settings.save();
                }
                Err(e) => this.notice = Some(e.into()),
            }
            cx.notify();
        }));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Windows Settings", cx))
            .child(self.toggle_row("tray", "Close to tray", "Closing the window keeps Driftcord running in the tray.", s.close_to_tray, |s| s.close_to_tray = !s.close_to_tray, cx))
            .child(self.card("Open on startup", "Start Driftcord minimized when you sign in to Windows.", toggle, cx))
            .children(self.notice_line(cx))
    }

    fn render_streamer(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let s = self.settings.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Streamer Mode", cx))
            .child(div().text_sm().text_color(c(t.muted)).child("Hides personal info while you stream or share your screen."))
            .child(self.toggle_row("streamer", "Enable Streamer Mode", "Hides your username and tag, and keeps message text out of notification pop-ups.", s.streamer_mode, |s| s.streamer_mode = !s.streamer_mode, cx))
            .when(s.streamer_mode, |d| {
                d.child(div().px_4().py_3().rounded_lg().bg(ca(t.accent, 0.15)).border_1().border_color(c(t.accent)).text_sm().text_color(c(t.header)).child("Streamer Mode is on. A purple STREAMER badge shows in the top bar."))
            })
    }

    fn render_advanced(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let s = self.settings.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Advanced", cx))
            .child(self.toggle_row("dev", "Developer Mode", "Adds Copy ID to right-click menus for messages, channels, servers and people.", s.developer_mode, |s| s.developer_mode = !s.developer_mode, cx))
            .child(self.card(
                "Driftcord data folder",
                crate::config::data_dir().display().to_string(),
                ui::button("open-data", "Open", cx).on_click(|_, _, cx| cx.open_with_system(&crate::config::data_dir())),
                cx,
            ))
            .child(self.card(
                "Reset app settings",
                "Puts every setting on this page back to normal. Your login, plugins and themes stay.",
                ui::button("reset-settings", "Reset", cx).bg(c(t.danger)).on_click(cx.listener(|this, _, _, cx| {
                    let keep = this.settings.clone();
                    let mut fresh: Settings = serde_json::from_str("{}").unwrap_or(keep.clone());
                    fresh.window = keep.window;
                    fresh.maximized = keep.maximized;
                    fresh.pinned_dms = keep.pinned_dms;
                    fresh.user_volumes = keep.user_volumes;
                    fresh.status = keep.status;
                    fresh.custom_status = keep.custom_status;
                    fresh.save();
                    this.settings = fresh;
                    let theme = this.settings.theme.clone();
                    ActiveTheme::set(cx, &theme, None);
                    this.say("Settings reset.", cx);
                })),
                cx,
            ))
            .children(self.notice_line(cx))
    }

    // ── Themes ──────────────────────────────────────────────────────────────

    fn open_editor(&mut self, base: Theme, keep_id: bool, cx: &mut Context<Self>) {
        let vals = slots_of(&base.palette);
        let name = cx.new(|cx| {
            let mut i = TextInput::new(cx, "Theme name");
            i.set_text(if keep_id { base.name.clone() } else { format!("{} (custom)", base.name) }, cx);
            i
        });
        let slots: Vec<Entity<TextInput>> = vals
            .iter()
            .map(|v| {
                cx.new(|cx| {
                    let mut i = TextInput::new(cx, "#rrggbb");
                    i.set_text(String::from(*v), cx);
                    i
                })
            })
            .collect();
        for s in &slots {
            self._subs.push(cx.observe(s, |_, _, cx| cx.notify()));
        }
        self._subs.push(cx.observe(&name, |_, _, cx| cx.notify()));
        self.editor = Some(ThemeEditor { id: keep_id.then(|| base.id.clone()), name, slots, last: vals });
        cx.notify();
    }

    fn editor_values(&mut self, cx: &Context<Self>) -> Option<(String, [Color; 9])> {
        let ed = self.editor.as_mut()?;
        for (i, s) in ed.slots.iter().enumerate() {
            if let Some(col) = Color::hex(&s.read(cx).text()) {
                ed.last[i] = col;
            }
        }
        Some((ed.name.read(cx).text(), ed.last))
    }

    fn save_editor(&mut self, cx: &mut Context<Self>) {
        let Some((name, vals)) = self.editor_values(cx) else { return };
        let name = if name.trim().is_empty() { "My theme".to_string() } else { name.trim().to_string() };
        let id = self.editor.as_ref().and_then(|e| e.id.clone()).unwrap_or_else(|| dc_themes::slug(&name));
        let theme = Theme { id: id.clone(), name, note: "Custom theme".into(), palette: palette_of(vals) };
        match dc_themes::save_user(&crate::config::themes_dir(), &theme) {
            Ok(()) => {
                self.editor = None;
                self.set_theme(id, cx);
                self.say("Theme saved.", cx);
            }
            Err(e) => self.say(format!("Couldn't save the theme: {e}"), cx),
        }
    }

    fn import_theme(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            return self.say("Copy a theme's JSON first, then click Import.", cx);
        };
        match serde_json::from_str::<Theme>(text.trim()) {
            Ok(mut th) => {
                if th.id.is_empty() || dc_themes::is_builtin(&th.id) {
                    th.id = dc_themes::slug(&th.name);
                }
                match dc_themes::save_user(&crate::config::themes_dir(), &th) {
                    Ok(()) => {
                        let name = th.name.clone();
                        self.set_theme(th.id, cx);
                        self.say(format!("Imported \"{name}\"."), cx);
                    }
                    Err(e) => self.say(format!("Couldn't save it: {e}"), cx),
                }
            }
            Err(_) => self.say("The clipboard doesn't hold a Driftcord theme.", cx),
        }
    }

    fn render_themes(&mut self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        if self.editor.is_some() {
            return self.render_editor(cx);
        }
        let themes = cx.global::<ActiveTheme>().themes.clone();
        let active = cx.global::<ActiveTheme>().id.clone();
        let (dark, light): (Vec<Theme>, Vec<Theme>) = themes.iter().filter(|x| dc_themes::is_builtin(&x.id)).cloned().partition(|x| !x.palette.is_light());
        let custom: Vec<Theme> = themes.iter().filter(|x| !dc_themes::is_builtin(&x.id)).cloned().collect();
        let current = themes.iter().find(|x| x.id == active).cloned().unwrap_or_else(|| themes[0].clone());
        let cur2 = current.clone();
        let cur3 = current.clone();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(section_title("Themes", cx))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .flex_wrap()
                    .child(ui::button("new-theme", "Create a theme", cx).on_click(cx.listener(move |this, _, _, cx| this.open_editor(cur2.clone(), false, cx))))
                    .child(ui::button("import-theme", "Import from clipboard", cx).bg(c(t.surface)).text_color(c(t.header)).on_click(cx.listener(|this, _, _, cx| this.import_theme(cx))))
                    .child(ui::button("export-theme", "Copy current theme", cx).bg(c(t.surface)).text_color(c(t.header)).on_click(cx.listener(move |this, _, _, cx| {
                        if let Ok(s) = serde_json::to_string_pretty(&cur3) {
                            cx.write_to_clipboard(ClipboardItem::new_string(s));
                            this.say("Copied. Share it and anyone can import it.", cx);
                        }
                    }))),
            )
            .children(self.notice_line(cx))
            .when(!custom.is_empty(), |d| {
                d.child(ui::label("YOUR THEMES", cx)).child(div().flex().flex_wrap().gap_3().children(custom.iter().map(|th| {
                    let edit = th.clone();
                    let del = th.id.clone();
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(self.theme_tile(th, false, cx))
                        .child(
                            div()
                                .flex()
                                .gap_3()
                                .px_1()
                                .child(ui::link_button(SharedString::from(format!("edit-{}", th.id)), "Edit", cx).on_click(cx.listener(move |this, _, _, cx| this.open_editor(edit.clone(), true, cx))))
                                .child(ui::link_button(SharedString::from(format!("del-{}", th.id)), "Delete", cx).text_color(c(t.danger)).on_click(cx.listener(move |this, _, _, cx| {
                                    dc_themes::delete_user(&crate::config::themes_dir(), &del);
                                    if this.settings.theme == del {
                                        this.set_theme("drift".into(), cx);
                                    } else {
                                        let cur = this.settings.theme.clone();
                                        ActiveTheme::set(cx, &cur, this.settings.accent.as_deref());
                                    }
                                    this.say("Theme deleted.", cx);
                                }))),
                        )
                })))
            })
            .child(ui::label("DARK", cx))
            .child(div().flex().flex_wrap().gap_3().children(dark.iter().map(|th| self.theme_tile(th, false, cx))))
            .child(ui::label("LIGHT", cx))
            .child(div().flex().flex_wrap().gap_3().children(light.iter().map(|th| self.theme_tile(th, false, cx))))
            .child(div().text_sm().text_color(c(t.muted)).child(format!("Theme files live in {}", crate::config::themes_dir().display())))
    }

    fn render_editor(&mut self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let Some((_, vals)) = self.editor_values(cx) else { return div() };
        let ed = self.editor.as_ref().expect("editor");
        let p = palette_of(vals).tokens();
        let rows = ed.slots.iter().enumerate().map(|(i, input)| {
            let (label, note) = SLOTS[i];
            div()
                .flex()
                .items_center()
                .gap_3()
                .px_3()
                .py_2()
                .rounded_lg()
                .bg(c(t.surface))
                .child(div().size(px(28.)).flex_none().rounded_md().border_1().border_color(c(t.border)).bg(c(vals[i])))
                .child(div().flex().flex_col().flex_1().child(div().text_sm().text_color(c(t.header)).child(label)).child(div().text_xs().text_color(c(t.muted)).child(note)))
                .child(div().w(px(110.)).px_2().py_1().rounded_md().bg(c(t.input)).font_family("Consolas").text_sm().child(input.clone()))
        });
        let preview = div()
            .w(px(340.))
            .h(px(250.))
            .flex_none()
            .rounded_xl()
            .border_1()
            .border_color(c(t.border))
            .flex()
            .shadow_lg()
            .child(div().w(px(46.)).h_full().rounded_l_xl().bg(c(p.rail)).flex().flex_col().items_center().gap_2().pt_3().children((0..4).map(|i| div().size(px(30.)).rounded(px(if i == 0 { 10. } else { 15. })).bg(if i == 0 { c(p.accent) } else { c(p.surface) }))))
            .child(
                div()
                    .w(px(100.))
                    .h_full()
                    .bg(c(p.sidebar))
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(c(p.header)).child("My Server"))
                    .child(div().mt_1().px_1().rounded_sm().bg(c(p.selected)).text_xs().text_color(c(p.header)).child("# general"))
                    .child(div().px_1().text_xs().text_color(c(p.muted)).child("# memes"))
                    .child(div().px_1().text_xs().text_color(c(p.muted)).child("# music")),
            )
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .rounded_r_xl()
                    .bg(c(p.chat))
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().flex().gap_1().child(div().size(px(20.)).rounded_full().bg(c(p.accent))).child(div().flex().flex_col().child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(c(p.header)).child("Anthony")).child(div().text_xs().text_color(c(p.text)).child("this looks great"))))
                    .child(div().flex().gap_1().child(div().size(px(20.)).rounded_full().bg(c(p.success))).child(div().flex().flex_col().child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(c(p.header)).child("Friend")).child(div().text_xs().text_color(c(p.link)).child("discord.com/link"))))
                    .child(div().px_1().rounded_sm().bg(c(p.surface)).text_xs().text_color(c(p.muted)).child("Card text"))
                    .child(div().mt_auto().px_2().py_1().rounded_md().bg(c(p.input)).text_xs().text_color(c(p.muted)).child("Message #general"))
                    .child(div().px_2().py_1().rounded_md().bg(c(p.accent)).text_xs().text_color(c(p.on_accent)).child("Button")),
            );
        let name_input = ed.name.clone();
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(section_title(if ed.id.is_some() { "Edit theme" } else { "New theme" }, cx))
            .child(
                div()
                    .flex()
                    .gap_6()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .flex_1()
                            .max_w(px(420.))
                            .child(ui::label("NAME", cx))
                            .child(ui::field(name_input, cx))
                            .child(div().pt_2().child(ui::label("COLORS", cx)))
                            .children(rows),
                    )
                    .child(div().flex().flex_col().gap_2().child(ui::label("LIVE PREVIEW", cx)).child(preview)),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(ui::button("save-theme", "Save and use", cx).on_click(cx.listener(|this, _, _, cx| this.save_editor(cx))))
                    .child(ui::button("cancel-theme", "Cancel", cx).bg(c(t.surface)).text_color(c(t.header)).on_click(cx.listener(|this, _, _, cx| {
                        this.editor = None;
                        cx.notify();
                    }))),
            )
            .children(self.notice_line(cx))
    }

    // ── Plugins ─────────────────────────────────────────────────────────────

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
            let _ = this.update(cx, |this, cx| this.say(msg, cx));
        })
        .detach();
    }

    fn expand_plugin(&mut self, id: &'static str, cx: &mut Context<Self>) {
        if self.expanded == Some(id) {
            self.expanded = None;
        } else {
            self.expanded = Some(id);
            for o in self.plugins.options(id) {
                if let OptionKind::Text { multiline, .. } = o.kind {
                    let k = format!("{id}/{}", o.key);
                    if !self.option_inputs.contains_key(&k) {
                        let cur = self.plugins.option_str(id, o.key);
                        let input = cx.new(|cx| {
                            let mut i = TextInput::new(cx, o.label);
                            if multiline {
                                i = i.multiline();
                            }
                            i.set_text(cur, cx);
                            i
                        });
                        self.option_inputs.insert(k, input);
                    }
                }
            }
        }
        cx.notify();
    }

    fn render_plugin_options(&self, id: &'static str, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let opts = self.plugins.options(id);
        div().flex().flex_col().gap_3().mt_3().pt_3().border_t_1().border_color(c(t.border)).children(opts.into_iter().map(|o| {
            let key = o.key;
            let head = div().flex().flex_col().child(div().text_sm().font_weight(FontWeight::MEDIUM).text_color(c(t.header)).child(o.label)).when(!o.note.is_empty(), |d| d.child(div().text_xs().text_color(c(t.muted)).child(o.note)));
            match o.kind {
                OptionKind::Bool(_) => {
                    let on = self.plugins.option_bool(id, key);
                    div().flex().items_center().justify_between().gap_4().child(head).child(ui::toggle(SharedString::from(format!("opt-{id}-{key}")), on, cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.plugins.set_option(id, key, Value::Bool(!on));
                        cx.notify();
                    })))
                }
                OptionKind::Choice(choices, _) => {
                    let cur = self.plugins.option_str(id, key);
                    let opts: Vec<(String, String)> = choices.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect();
                    div().flex().flex_col().gap_2().child(head).child(self.chips(key, opts, cur, move |this, v, _| this.plugins.set_option(id, key, Value::String(v)), cx))
                }
                OptionKind::Text { multiline, .. } => {
                    let k = format!("{id}/{key}");
                    let input = self.option_inputs.get(&k).cloned();
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(head)
                        .children(input.clone().map(|i| ui::field(i, cx).font_family("Consolas").text_sm().when(multiline, |d| d.min_h(px(90.)))))
                        .child(div().child(ui::button(SharedString::from(format!("save-{k}")), "Save", cx).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(i) = &input {
                                let v = i.read(cx).text();
                                this.plugins.set_option(id, key, Value::String(v));
                                this.say("Plugin settings saved.", cx);
                            }
                        }))))
                }
            }
        }))
    }

    fn render_plugins(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let master = self.plugins.master();
        let q = self.plugin_search.read(cx).text().to_lowercase();
        let all = self.plugins.list();
        let enabled_count = all.iter().filter(|(_, on)| *on).count();
        let total = all.len();
        let mut list: Vec<_> = all
            .into_iter()
            .filter(|(m, _)| self.plugin_cat.is_none_or(|c| c == m.category))
            .filter(|(m, _)| q.is_empty() || m.name.to_lowercase().contains(&q) || m.description.to_lowercase().contains(&q))
            .collect();
        list.sort_by_key(|(m, _)| m.name);
        let cats: Vec<(Option<Category>, String)> = vec![
            (None, "All".into()),
            (Some(Category::Chat), "Chat".into()),
            (Some(Category::Privacy), "Privacy".into()),
            (Some(Category::Appearance), "Look".into()),
            (Some(Category::Voice), "Voice".into()),
            (Some(Category::Utility), "Tools".into()),
        ];
        let master_toggle = ui::toggle("master", master, cx).on_click(cx.listener(move |this, _, _, cx| {
            this.plugins.set_master(!master);
            cx.notify();
        }));
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Plugins", cx))
            .child(self.card("Enable plugins", format!("{enabled_count} of {total} on. Turning this off disables every plugin at once."), master_toggle, cx))
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(div().flex_1().flex().items_center().gap_2().px_3().py_2().rounded_md().bg(c(t.input)).child(crate::icons::icon(crate::icons::Icon::search, 16., c(t.muted))).child(div().flex_1().child(self.plugin_search.clone())))
                    .child(ui::button("import", "Import Vencord settings", cx).bg(c(t.surface)).text_color(c(t.header)).on_click(cx.listener(|this, _, _, cx| this.import_vencord(cx)))),
            )
            .child(self.chips("cat", cats, self.plugin_cat, |this, v, _| this.plugin_cat = v, cx))
            .children(self.notice_line(cx))
            .when(list.is_empty(), |d| d.child(div().py_6().text_color(c(t.muted)).child("No plugins match that.")))
            .child(div().flex().flex_col().gap_2().children(list.into_iter().map(|(meta, on)| {
                let id = meta.id;
                let has_opts = !self.plugins.options(id).is_empty();
                let open = self.expanded == Some(id);
                div()
                    .flex()
                    .flex_col()
                    .px_4()
                    .py_3()
                    .rounded_lg()
                    .bg(c(t.surface))
                    .border_1()
                    .border_color(if open { c(t.accent).into() } else { ca(t.border, 0.0) })
                    .when(!master, |d| d.opacity(0.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .id(SharedString::from(format!("pinfo-{id}")))
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .when(has_opts, |d| d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.expand_plugin(id, cx))))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(meta.name))
                                            .child(div().px_1().rounded_sm().bg(c(t.chat)).text_xs().text_color(c(t.muted)).child(category_name(meta.category)))
                                            .when(has_opts, |d| d.child(crate::icons::icon(if open { crate::icons::Icon::chevron_down } else { crate::icons::Icon::chevron_right }, 14., c(t.muted)))),
                                    )
                                    .child(div().text_sm().text_color(c(t.muted)).child(meta.description)),
                            )
                            .child(ui::toggle(SharedString::from(format!("p-{id}")), on, cx).on_click(cx.listener(move |this, _, _, cx| {
                                if this.plugins.master() {
                                    this.plugins.set_enabled(id, !on);
                                    cx.refresh_windows();
                                    cx.notify();
                                }
                            }))),
                    )
                    .when(open, |d| d.child(self.render_plugin_options(id, cx)))
            })))
            .child(div().text_sm().text_color(c(t.muted)).child("Most plugins take effect right away. Ones that change what's loaded (like message logging) start with the next message."))
    }

    // ── Updates, backup, about ──────────────────────────────────────────────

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

    fn render_updates(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let s = self.settings.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Updates", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .px_4()
                    .py_4()
                    .rounded_lg()
                    .bg(c(t.surface))
                    .child(div().flex().flex_col().flex_1().child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(format!("Driftcord {}", env!("CARGO_PKG_VERSION")))).children(self.update_status.clone().map(|s| div().text_sm().text_color(c(t.muted)).child(s))))
                    .child(ui::button("check-updates", "Check for updates", cx).on_click(cx.listener(|this, _, _, cx| this.check_updates(cx))))
                    .when(self.update_ready, |d| d.child(ui::button("restart-now", "Restart now", cx).bg(c(t.success)).on_click(|_, _, cx| crate::main_view::restart_into_update(cx)))),
            )
            .child(self.toggle_row("auto-update", "Download updates automatically", "Driftcord checks when it starts and every few hours, then asks you to restart.", s.auto_update, |s| s.auto_update = !s.auto_update, cx))
            .child(div().child(ui::link_button("whats-new", "See what's new", cx).on_click(cx.listener(|this, _, _, cx| this.set_tab(Tab::About, cx)))))
    }

    fn backup_json(&self) -> String {
        let dir = crate::config::themes_dir();
        let themes: Vec<Value> = dc_themes::load_all(&dir).into_iter().filter(|t| !dc_themes::is_builtin(&t.id)).filter_map(|t| serde_json::to_value(t).ok()).collect();
        let mut settings = serde_json::to_value(Settings::load()).unwrap_or(Value::Null);
        if let Some(o) = settings.as_object_mut() {
            o.remove("window");
            o.remove("maximized");
        }
        serde_json::to_string_pretty(&json!({
            "driftcord_backup": 1,
            "version": env!("CARGO_PKG_VERSION"),
            "settings": settings,
            "plugins": self.plugins.export(),
            "themes": themes,
        }))
        .unwrap_or_default()
    }

    fn export_backup(&mut self, cx: &mut Context<Self>) {
        let text = self.backup_json();
        let dir = dirs::document_dir().or_else(dirs::home_dir).unwrap_or_else(std::env::temp_dir);
        let rx = cx.prompt_for_new_path(&dir, Some("driftcord-backup.json"));
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let msg = match std::fs::write(&path, text) {
                Ok(()) => format!("Saved to {}", path.display()),
                Err(e) => format!("Couldn't save: {e}"),
            };
            let _ = this.update(cx, |this, cx| this.say(msg, cx));
        })
        .detach();
    }

    fn restore_backup(&mut self, text: &str, cx: &mut Context<Self>) -> Result<String, String> {
        let v: Value = serde_json::from_str(text).map_err(|_| "That file isn't a Driftcord backup.".to_string())?;
        if v["driftcord_backup"].is_null() {
            return Err("That file isn't a Driftcord backup.".into());
        }
        let mut parts = vec![];
        if !v["settings"].is_null() {
            let cur = Settings::load();
            let mut s: Settings = serde_json::from_value(v["settings"].clone()).map_err(|e| format!("The settings in that backup are damaged: {e}"))?;
            s.window = cur.window;
            s.maximized = cur.maximized;
            s.save();
            self.settings = s;
            parts.push("settings");
        }
        if !v["plugins"].is_null() {
            self.plugins.import(&v["plugins"])?;
            parts.push("plugins");
        }
        let dir = crate::config::themes_dir();
        let mut n = 0;
        for th in v["themes"].as_array().into_iter().flatten() {
            if let Ok(th) = serde_json::from_value::<Theme>(th.clone()) {
                if dc_themes::save_user(&dir, &th).is_ok() {
                    n += 1;
                }
            }
        }
        if n > 0 {
            parts.push("themes");
        }
        let theme = self.settings.theme.clone();
        ActiveTheme::set(cx, &theme, self.settings.accent.as_deref());
        Ok(format!("Restored {}.", parts.join(", ")))
    }

    fn import_backup(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let text = std::fs::read_to_string(&path);
            let _ = this.update(cx, |this, cx| {
                let msg = match text {
                    Ok(text) => this.restore_backup(&text, cx).unwrap_or_else(|e| e),
                    Err(e) => format!("Couldn't read that file: {e}"),
                };
                this.say(msg, cx);
            });
        })
        .detach();
    }

    fn render_backup(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(section_title("Backup & Restore", cx))
            .child(div().text_sm().text_color(c(t.muted)).child("Save your settings, plugin choices and custom themes to one file. Restore it on a new PC, or after a reinstall. Your login is never included."))
            .child(self.card("Back up", "Saves a driftcord-backup.json file.", ui::button("export-backup", "Save backup", cx).on_click(cx.listener(|this, _, _, cx| this.export_backup(cx))), cx))
            .child(self.card("Restore", "Pick a backup file. This replaces your current settings.", ui::button("import-backup", "Restore backup", cx).on_click(cx.listener(|this, _, _, cx| this.import_backup(cx))), cx))
            .child(self.card(
                "Copy to clipboard",
                "Same backup, as text you can paste somewhere safe.",
                ui::button("copy-backup", "Copy", cx).bg(c(t.surface)).text_color(c(t.header)).border_1().border_color(c(t.border)).on_click(cx.listener(|this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(this.backup_json()));
                    this.say("Backup copied.", cx);
                })),
                cx,
            ))
            .children(self.notice_line(cx))
    }

    fn load_changelog(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let r: Result<Vec<(String, String, String)>, String> = crate::runtime::spawn(async {
                let http = reqwest::Client::builder().user_agent("Driftcord-Rust").build().map_err(|e| e.to_string())?;
                let v: Value = http
                    .get("https://api.github.com/repos/larosa023/Driftcord-Rust/releases?per_page=8")
                    .send()
                    .await
                    .map_err(|e| e.to_string())?
                    .error_for_status()
                    .map_err(|e| e.to_string())?
                    .json()
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(v.as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| {
                        let tag = r["tag_name"].as_str().unwrap_or_default().to_string();
                        let date = r["published_at"].as_str().unwrap_or_default().chars().take(10).collect();
                        let body = r["body"].as_str().unwrap_or_default().to_string();
                        (tag, date, body)
                    })
                    .collect())
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.changelog = Some(r);
                cx.notify();
            });
        })
        .detach();
    }

    fn render_about(&self, cx: &mut Context<Self>) -> Div {
        let t = tokens(cx);
        let changes = match &self.changelog {
            None => div().text_sm().text_color(c(t.muted)).child("Loading what's new…"),
            Some(Err(e)) => div().text_sm().text_color(c(t.muted)).child(format!("Couldn't load the changelog: {e}")),
            Some(Ok(list)) => div().flex().flex_col().gap_3().children(list.iter().map(|(tag, date, body)| {
                let current = tag.trim_start_matches('v') == env!("CARGO_PKG_VERSION");
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_4()
                    .py_3()
                    .rounded_lg()
                    .bg(c(t.surface))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(tag.clone()))
                            .child(div().text_xs().text_color(c(t.muted)).child(date.clone()))
                            .when(current, |d| d.child(div().px_2().rounded_full().bg(c(t.accent)).text_xs().text_color(c(t.on_accent)).child("YOU'RE HERE"))),
                    )
                    .children(body.lines().filter(|l| !l.trim().is_empty() && !l.starts_with("Co-Authored-By") && !l.starts_with("Claude-Session")).take(14).map(|l| {
                        let l = l.trim();
                        let (bullet, text) = match l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")) {
                            Some(rest) => (true, rest),
                            None => (false, l.trim_start_matches('#').trim()),
                        };
                        div().flex().gap_2().text_sm().text_color(c(t.text)).when(bullet, |d| d.child(div().text_color(c(t.accent)).child("•"))).child(text.to_string())
                    }))
            })),
        };
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_4()
                    .p_5()
                    .rounded_xl()
                    .bg(c(t.surface))
                    .child(div().size(px(64.)).rounded(px(20.)).bg(c(t.accent)).flex().items_center().justify_center().text_size(px(30.)).font_weight(FontWeight::BOLD).text_color(c(t.on_accent)).child("D"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .child(div().text_2xl().font_weight(FontWeight::BOLD).text_color(c(t.header)).child("Driftcord"))
                            .child(div().text_sm().text_color(c(t.muted)).child(format!("Version {} · native Rust Discord client", env!("CARGO_PKG_VERSION")))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(ui::button("gh", "GitHub", cx).bg(c(t.chat)).text_color(c(t.header)).on_click(|_, _, cx| cx.open_url("https://github.com/larosa023/Driftcord-Rust")))
                            .child(ui::button("bug", "Report a bug", cx).bg(c(t.chat)).text_color(c(t.header)).on_click(|_, _, cx| cx.open_url("https://github.com/larosa023/Driftcord-Rust/issues/new"))),
                    ),
            )
            .child(div().text_lg().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child("What's new"))
            .child(changes)
            .child(div().text_xs().text_color(c(t.muted)).child("Driftcord isn't made by or affiliated with Discord."))
    }
}

fn category_name(c: Category) -> &'static str {
    match c {
        Category::Chat => "Chat",
        Category::Privacy => "Privacy",
        Category::Appearance => "Look",
        Category::Voice => "Voice",
        Category::Utility => "Tools",
    }
}

fn info_row(label: &'static str, value: String, cx: &gpui::App) -> Div {
    let t = tokens(cx);
    div().flex().flex_col().child(ui::label(label, cx)).child(div().text_color(c(t.header)).child(value))
}

fn section_title(text: &'static str, cx: &gpui::App) -> Div {
    let t = tokens(cx);
    div().pb_1().text_xl().font_weight(FontWeight::BOLD).text_color(c(t.header)).child(text)
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.settings = Settings::load();
        let t = tokens(cx);
        let content = match self.tab {
            Tab::Account => self.render_account(cx),
            Tab::Profile => self.render_profile(cx),
            Tab::Privacy => self.render_privacy(cx),
            Tab::Devices => self.render_devices(cx),
            Tab::Appearance => self.render_appearance(cx),
            Tab::Accessibility => self.render_accessibility(cx),
            Tab::Chat => self.render_chat(cx),
            Tab::Voice => self.render_voice(cx),
            Tab::Notifications => self.render_notifications(cx),
            Tab::Keybinds => self.render_keybinds(cx),
            Tab::Windows => self.render_windows(cx),
            Tab::Streamer => self.render_streamer(cx),
            Tab::Advanced => self.render_advanced(cx),
            Tab::Themes => self.render_themes(cx),
            Tab::Plugins => self.render_plugins(cx),
            Tab::Updates => self.render_updates(cx),
            Tab::Backup => self.render_backup(cx),
            Tab::About => self.render_about(cx),
        };
        let content = div().w_full().max_w(px(760.)).child(content);
        let content = if self.settings.reduce_motion {
            content.into_any_element()
        } else {
            content
                .with_animation(SharedString::from(format!("tab-{:?}", self.tab)), Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()), |el, d| el.opacity(d).mt(px((1.0 - d) * 10.0)))
                .into_any_element()
        };
        let sidebar = div()
            .id("settings-nav")
            .w(px(240.))
            .h_full()
            .flex_none()
            .overflow_y_scroll()
            .bg(c(t.sidebar))
            .flex()
            .flex_col()
            .items_end()
            .child(
                div()
                    .w(px(220.))
                    .py_6()
                    .pr_3()
                    .pl_2()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(GROUPS.iter().enumerate().map(|(gi, (group, tabs))| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .when(gi > 0, |d| d.mt_2().pt_2().border_t_1().border_color(c(t.border)))
                            .child(div().px_2().py_1().text_xs().font_weight(FontWeight::BOLD).text_color(c(t.muted)).child(*group))
                            .children(tabs.iter().map(|(tab, name)| {
                                let tab = *tab;
                                let selected = self.tab == tab;
                                div()
                                    .id(SharedString::from(format!("nav-{name}")))
                                    .px_2()
                                    .py(px(6.))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_color(if selected { c(t.header) } else { c(t.muted) })
                                    .when(selected, |d| d.bg(c(t.selected)).font_weight(FontWeight::MEDIUM))
                                    .when(!selected, |d| d.hover(|d| d.bg(c(t.hover)).text_color(c(t.text))))
                                    .child(*name)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.editor = None;
                                        this.set_tab(tab, cx);
                                    }))
                            }))
                    }))
                    .child(
                        div()
                            .mt_2()
                            .pt_2()
                            .border_t_1()
                            .border_color(c(t.border))
                            .child(
                                div()
                                    .id("nav-logout")
                                    .px_2()
                                    .py(px(6.))
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_color(c(t.danger))
                                    .hover(|d| d.bg(c(t.hover)))
                                    .child("Log Out")
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::LogOut))),
                            )
                            .child(div().px_2().pt_3().text_xs().text_color(c(t.muted)).child(format!("Driftcord {}", env!("CARGO_PKG_VERSION")))),
                    ),
            );
        div()
            .size_full()
            .flex()
            .bg(c(t.chat))
            .child(sidebar)
            .child(div().id("settings-body").flex_1().h_full().overflow_y_scroll().px_10().py_8().child(content))
            .child(
                div().pt_8().pr_6().flex().flex_col().items_center().gap_1().child(
                    div()
                        .id("close-settings")
                        .size(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .border_2()
                        .border_color(c(t.muted))
                        .cursor_pointer()
                        .hover(|d| d.bg(c(t.hover)))
                        .child(crate::icons::icon(crate::icons::Icon::close, 16., c(t.muted)))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Close))),
                )
                .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(c(t.muted)).child("ESC")),
            )
    }
}
