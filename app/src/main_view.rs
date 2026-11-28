//! The logged-in window: server rail, channel list, chat, and settings.

use crate::format;
use crate::input::{Completed, PastedImage, Submitted, TextInput, UpPressed};
use std::rc::Rc;

gpui::actions!(main_view, [CloseOverlay, QuickSwitch, PrevChannel, NextChannel, OpenSettings]);

pub fn bind_keys(cx: &mut gpui::App) {
    let ctx = Some("MainView");
    cx.bind_keys([
        gpui::KeyBinding::new("escape", CloseOverlay, ctx),
        gpui::KeyBinding::new("ctrl-k", QuickSwitch, ctx),
        gpui::KeyBinding::new("alt-up", PrevChannel, ctx),
        gpui::KeyBinding::new("alt-down", NextChannel, ctx),
        gpui::KeyBinding::new("ctrl-,", OpenSettings, ctx),
    ]);
}

type MenuAction = Rc<dyn Fn(&mut MainView, &mut Window, &mut Context<MainView>)>;

/// One entry in a right-click menu.
#[derive(Clone)]
struct MenuItem {
    label: SharedString,
    icon: Option<Icon>,
    danger: bool,
    action: MenuAction,
}

fn item(label: impl Into<SharedString>, icon: Option<Icon>, action: impl Fn(&mut MainView, &mut Window, &mut Context<MainView>) + 'static) -> MenuItem {
    MenuItem { label: label.into(), icon, danger: false, action: Rc::new(action) }
}
use crate::runtime;
use crate::settings_view::SettingsView;
use crate::theme::{c, ca, tokens};
use crate::icons::{self, Icon};
use crate::ui;
use dc_core::store::Change;
use dc_core::{ChannelKind, Client, ClientNotice, Message, Snowflake};
use dc_plugins::{Outgoing, Registry};
use gpui::{
    div, img, list, prelude::*, px, AnimationExt, AnyElement, App, Context, Entity, EventEmitter, Focusable, FontWeight, ListAlignment,
    ListState, SharedString, Task, Window,
};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct LoggedOut;

/// A Go Live stream we're sending or watching.
struct StreamConn {
    key: String,
    rtc_server_id: Option<String>,
    handle: Option<dc_voice::VoiceHandle>,
    /// Sending: what to capture.
    send: Option<(dc_voice::screen::Source, dc_voice::screen::StreamConfig)>,
    /// Watching: latest decoded frame.
    frame: Option<Arc<gpui::RenderImage>>,
    _frames: Option<Task<()>>,
}

/// A voice call we're in or joining.
struct Voice {
    guild: Option<Snowflake>,
    channel: Snowflake,
    session_id: Option<String>,
    handle: Option<dc_voice::VoiceHandle>,
    camera_on: bool,
    /// user → latest camera frame
    tiles: std::collections::HashMap<u64, Arc<gpui::RenderImage>>,
    _frames: Option<Task<()>>,
}

pub struct MainView {
    client: Client,
    plugins: Arc<Registry>,
    guild: Option<Snowflake>,
    channel: Option<Snowflake>,
    list: ListState,
    composer: Entity<TextInput>,
    settings: Option<Entity<SettingsView>>,
    reply_to: Option<Snowflake>,
    editing: Option<Snowflake>,
    connecting: bool,
    reconnecting: bool,
    loading_older: HashSet<Snowflake>,
    /// Channels where we've reached the first message.
    history_done: HashSet<Snowflake>,
    last_typing: Option<Instant>,
    update_ready: Option<String>,
    voice: Option<Voice>,
    self_mute: bool,
    self_deaf: bool,
    going_live: Option<StreamConn>,
    watching: Option<StreamConn>,
    /// Stream key to watch once our voice connection is up.
    pending_watch: Option<String>,
    picker: Option<Vec<dc_voice::screen::Source>>,
    stream_quality: &'static str,
    show_members: bool,
    friends_tab: u8,
    pins: Option<(Snowflake, Option<Vec<Message>>)>,
    search: Entity<TextInput>,
    results: Option<(String, Option<Vec<Message>>)>,
    window_active: bool,
    /// Emoji picker: None = closed; Some(None) = for the composer; Some(Some(msg)) = react to msg.
    emoji_for: Option<Option<Snowflake>>,
    revealed: HashSet<Snowflake>,
    /// Full-size image viewer: (url, zoomed)
    viewer: Option<(String, bool)>,
    gif_search: Entity<TextInput>,
    /// GIF picker: None = closed, Some(None) = loading
    gifs: Option<Option<Vec<serde_json::Value>>>,
    stickers_open: bool,
    /// guild (None = DMs) → slash commands
    commands: std::collections::HashMap<Option<Snowflake>, Vec<serde_json::Value>>,
    notice: Option<SharedString>,
    raw: Option<String>,
    translations: std::collections::HashMap<Snowflake, String>,
    /// MessageLinkEmbeds: linked message id → message (None while loading or missing).
    link_cache: std::collections::HashMap<Snowflake, Option<Message>>,
    /// Last-read message when the channel was opened (draws the NEW line).
    unread_marker: Option<Snowflake>,
    /// Open right-click menu: where, and its items.
    menu: Option<(gpui::Point<gpui::Pixels>, Vec<MenuItem>)>,
    switcher: Option<Entity<TextInput>>,
    /// Mentions inbox: None closed, Some(None) loading.
    inbox: Option<Option<Vec<Message>>>,
    open_folders: HashSet<i64>,
    status_input: Option<Entity<TextInput>>,
    /// Scrolled up away from the newest messages.
    scrolled_up: bool,
    profile: Option<(Snowflake, Option<serde_json::Value>)>,
    _voice_ticker: Option<Task<()>>,
    _tasks: Vec<Task<()>>,
    _subs: Vec<gpui::Subscription>,
}

impl EventEmitter<LoggedOut> for MainView {}

impl MainView {
    pub fn new(token: String, plugins: Arc<Registry>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let filter: Arc<dyn dc_core::EventFilter> = plugins.clone();
        let (client, mut notices) = runtime::handle().block_on(async move {
            // Client::start spawns tasks, so it must run inside Tokio.
            runtime::spawn(Client::start(token, "en-US", Some(filter))).await
        });

        let composer = cx.new(|cx| TextInput::new(cx, "Message").multiline());
        let gif_search = cx.new(|cx| TextInput::new(cx, "Search Tenor"));
        let search = cx.new(|cx| TextInput::new(cx, "Search"));
        let subs = vec![
            cx.subscribe(&search, |this, _, _: &Submitted, cx| this.run_search(cx)),
            cx.subscribe(&composer, |this, _, _: &Completed, cx| this.accept_suggestion(0, cx)),
            cx.subscribe_in(&composer, window, |this, _, _: &UpPressed, window, cx| this.edit_last(window, cx)),
            cx.subscribe(&composer, |this, _, ev: &PastedImage, cx| this.upload_bytes(ev.0.clone(), ev.1.clone(), cx)),
            cx.subscribe(&gif_search, |this, _, _: &Submitted, cx| this.load_gifs(cx)),
            cx.observe_window_activation(window, |this, window, cx| {
                this.window_active = window.is_window_active();
                cx.notify();
            }),
            cx.subscribe(&composer, |this, _, _: &Submitted, cx| this.send(cx)),
            cx.observe(&composer, |this, composer, cx| {
                let text = composer.read(cx).text();
                if !text.is_empty() {
                    this.maybe_send_typing(cx);
                }
                if text.starts_with('/') {
                    this.ensure_commands(cx);
                }
                if this.notice.is_some() && !text.starts_with('/') {
                    this.notice = None;
                }
                cx.notify();
            }),
        ];

        let list = ListState::new(0, ListAlignment::Bottom, px(800.));
        let weak = cx.entity().downgrade();
        list.set_scroll_handler(move |ev, _window, cx| {
            let _ = weak.update(cx, |this, cx| {
                if ev.visible_range.start == 0 && ev.count > 0 {
                    this.load_older(cx);
                }
                let up = ev.visible_range.end + 2 < ev.count;
                if up != this.scrolled_up {
                    this.scrolled_up = up;
                    cx.notify();
                }
            });
        });

        let mut tasks = Vec::new();

        // Store changes → redraw.
        let mut changes = client.store.subscribe();
        tasks.push(cx.spawn(async move |this, cx| loop {
            let change = match changes.recv().await {
                Ok(c) => c,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Change::Ready,
                Err(_) => return,
            };
            if this.update(cx, |this, cx| this.on_change(change, cx)).is_err() {
                return;
            }
        }));

        // Connection notices.
        tasks.push(cx.spawn(async move |this, cx| {
            while let Some(n) = notices.recv().await {
                let ok = this.update(cx, |this, cx| match n {
                    ClientNotice::Reconnecting => {
                        this.reconnecting = true;
                        cx.notify();
                    }
                    ClientNotice::LoggedOut(reason) => {
                        tracing::warn!("logged out: {reason}");
                        dc_core::auth::forget_token();
                        cx.emit(LoggedOut);
                    }
                    ClientNotice::Dispatch(name, data) => {
                        if name == "READY" || name == "RESUMED" {
                            let first = this.connecting;
                            this.reconnecting = false;
                            this.connecting = false;
                            if first && this.guild.is_none() && this.channel.is_none() && this.plugins.is_enabled("KeepCurrentChannel") {
                                this.restore_last_place(cx);
                            }
                            let st = crate::config::Settings::load();
                            this.client.gateway.set_presence(&st.status, Some(&st.custom_status));
                            cx.notify();
                        }
                        if name == "VOICE_STATE_UPDATE" {
                            this.voice_sound(&data);
                        }
                        if name == "VOICE_STATE_UPDATE" || name == "VOICE_SERVER_UPDATE" {
                            this.on_voice_dispatch(&name, &data, cx);
                        }
                        if name.starts_with("STREAM_") {
                            this.on_stream_dispatch(&name, &data, cx);
                        }
                        if name == "MESSAGE_CREATE" {
                            this.maybe_notify(&data);
                        }
                    }
                });
                if ok.is_err() {
                    return;
                }
            }
        }));

        // Updates: check now and every 6 hours; download in the background.
        tasks.push(cx.spawn(async move |this, cx| loop {
            if crate::config::Settings::load().auto_update {
                let found = runtime::spawn(async {
                    let http = reqwest::Client::new();
                    let exe = std::env::current_exe().ok()?;
                    let up = dc_updater::check(&http, env!("CARGO_PKG_VERSION")).await.ok()??;
                    dc_updater::download(&http, &up, &exe).await.ok()?;
                    Some(up.version.to_string())
                })
                .await;
                if let Some(v) = found {
                    let _ = this.update(cx, |this, cx| {
                        this.update_ready = Some(v);
                        cx.notify();
                    });
                }
            }
            cx.background_executor().timer(Duration::from_secs(6 * 3600)).await;
        }));

        window.focus(&composer.read(cx).focus_handle(cx));

        Self {
            client,
            plugins,
            guild: None,
            channel: None,
            list,
            composer,
            settings: None,
            reply_to: None,
            editing: None,
            connecting: true,
            reconnecting: false,
            loading_older: HashSet::new(),
            history_done: HashSet::new(),
            last_typing: None,
            update_ready: None,
            voice: None,
            self_mute: false,
            self_deaf: false,
            going_live: None,
            watching: None,
            pending_watch: None,
            picker: None,
            stream_quality: "720p30",
            show_members: crate::config::Settings::with(|s| s.show_member_list),
            friends_tab: 0,
            pins: None,
            search,
            results: None,
            window_active: true,
            emoji_for: None,
            revealed: HashSet::new(),
            viewer: None,
            gif_search,
            gifs: None,
            stickers_open: false,
            commands: Default::default(),
            notice: None,
            raw: None,
            translations: Default::default(),
            link_cache: Default::default(),
            unread_marker: None,
            menu: None,
            switcher: None,
            inbox: None,
            open_folders: HashSet::new(),
            status_input: None,
            scrolled_up: false,
            profile: None,
            _voice_ticker: None,
            _tasks: tasks,
            _subs: subs,
        }
    }

    fn on_change(&mut self, change: Change, cx: &mut Context<Self>) {
        match change {
            Change::Messages(ch) if Some(ch) == self.channel => {
                let n = self.message_count();
                let old = self.list.item_count();
                if n != old {
                    // Keep position when older messages are prepended.
                    self.list.splice(0..old, n);
                }
                self.mark_read(cx);
            }
            Change::Messages(_) => {}
            Change::Ready | Change::Relationships => {
                let s = self.client.store.read();
                let blocked = s.relationships.iter().filter(|(_, t)| **t == 2).map(|(id, _)| *id).collect();
                let me = s.me.as_ref().map(|u| u.id);
                drop(s);
                self.plugins.set_context(dc_plugins::EventCtx { blocked, me });
            }
            _ => {}
        }
        cx.notify();
    }

    /// KeepCurrentChannel: reopen the server and channel from last time.
    fn restore_last_place(&mut self, cx: &mut Context<Self>) {
        let (guild, dm) = crate::config::Settings::with(|s| (s.last_guild.clone(), s.last_channels.get("@me").cloned()));
        let guild: Option<Snowflake> = guild.and_then(|g| g.parse().ok().map(Snowflake)).filter(|g| self.client.store.read().guilds.contains_key(g));
        match guild {
            Some(g) => self.select_guild(Some(g), cx),
            None => {
                if let Some(ch) = dm.and_then(|c| c.parse().ok().map(Snowflake)).filter(|c| self.client.store.read().channels.contains_key(c)) {
                    self.select_channel(ch, cx);
                }
            }
        }
    }

    /// MessageLinkEmbeds: a quote card for the first discord.com message link.
    fn message_link_card(&mut self, msg: &Message, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.plugins.is_enabled("MessageLinkEmbeds") {
            return None;
        }
        let (ch, id) = find_message_link(&msg.content)?;
        if !self.link_cache.contains_key(&id) {
            let found = self.client.store.read().messages.get(&ch).and_then(|l| l.iter().find(|m| m.id == id).cloned());
            let pending = found.is_none();
            self.link_cache.insert(id, found);
            if pending {
                let rest = self.client.rest.clone();
                cx.spawn(async move |this, cx| {
                    let r = runtime::spawn(async move { rest.message(ch, id).await.ok().flatten() }).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(m) = r {
                            this.link_cache.insert(id, Some(m));
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        let m = self.link_cache.get(&id)?.clone()?;
        let t = tokens(cx);
        let text: String = {
            let s = self.client.store.read();
            let short: String = m.content.chars().take(300).collect();
            format::resolve(&short, &s, None)
        };
        let text = if text.is_empty() { if m.attachments.is_empty() { "(no text)".to_string() } else { format!("📎 {}", m.attachments[0].filename) } } else { text };
        Some(
            div()
                .id(("mlink", msg.id.0))
                .flex()
                .gap_3()
                .px_3()
                .py_2()
                .max_w(px(520.))
                .rounded_md()
                .bg(c(t.surface))
                .border_l_4()
                .border_color(c(t.accent))
                .cursor_pointer()
                .hover(|d| d.bg(c(t.hover)))
                .child(ui::avatar(m.author.avatar_url(48), 24.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .items_baseline()
                                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(m.author.display_name().to_string()))
                                .child(div().text_xs().text_color(c(t.muted)).child(format::timestamp(m.id))),
                        )
                        .child(div().text_sm().text_color(c(t.text)).child(text)),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.jump_to(ch, cx)))
                .into_any_element(),
        )
    }

    fn message_count(&self) -> usize {
        self.channel
            .and_then(|ch| self.client.store.read().messages.get(&ch).map(|m| m.len()))
            .unwrap_or(0)
    }

    fn select_guild(&mut self, guild: Option<Snowflake>, cx: &mut Context<Self>) {
        self.guild = guild;
        // Open the last channel you were in (KeepCurrentChannel), else the first readable one.
        let remembered = guild.filter(|_| self.plugins.is_enabled("KeepCurrentChannel")).and_then(|g| {
            let id: Snowflake = crate::config::Settings::with(|s| s.last_channels.get(&g.to_string()).cloned())?.parse().ok().map(Snowflake)?;
            let s = self.client.store.read();
            s.channels.get(&id).filter(|c| c.guild_id == Some(g) && s.can_view(c)).map(|c| c.id)
        });
        let first = remembered.or_else(|| guild.and_then(|g| {
            let s = self.client.store.read();
            s.guild_channels(g)
                .into_iter()
                .find(|c| matches!(c.kind, ChannelKind::Text | ChannelKind::Announcement) && s.can_view(c))
                .map(|c| c.id)
        }));
        match first {
            Some(ch) => self.select_channel(ch, cx),
            None => {
                self.channel = None;
                self.list.reset(0);
                self.pins = None;
                self.results = None;
            }
        }
        cx.notify();
    }

    fn select_channel(&mut self, ch: Snowflake, cx: &mut Context<Self>) {
        self.channel = Some(ch);
        if self.plugins.is_enabled("KeepCurrentChannel") {
            let guild = self.guild;
            crate::config::Settings::update(|s| {
                s.last_guild = guild.map(|g| g.to_string());
                s.last_channels.insert(guild.map(|g| g.to_string()).unwrap_or_else(|| "@me".into()), ch.to_string());
            });
        }
        self.scrolled_up = false;
        self.unread_marker = {
            let s = self.client.store.read();
            s.channels.get(&ch).filter(|c| s.is_unread(c)).and_then(|_| s.read_states.get(&ch).copied())
        };
        if let Some(g) = self.guild {
            self.client.gateway.subscribe_members(&g.to_string(), &ch.to_string());
        }
        self.reply_to = None;
        self.editing = None;
        let is_forum = self.client.store.read().channels.get(&ch).is_some_and(|c| matches!(c.kind, ChannelKind::Forum | ChannelKind::Media));
        let loaded = is_forum || self.client.store.read().messages.contains_key(&ch);
        self.list.reset(self.message_count());
        if !loaded {
            let rest = self.client.rest.clone();
            let store = self.client.store.clone();
            cx.spawn(async move |_, _| {
                let r = runtime::spawn(async move { rest.messages(ch, None, 50).await }).await;
                match r {
                    Ok(msgs) => store.add_history(ch, msgs),
                    Err(e) => tracing::warn!("history: {e}"),
                }
            })
            .detach();
        } else {
            self.mark_read(cx);
        }
        cx.notify();
    }

    fn load_older(&mut self, cx: &mut Context<Self>) {
        let Some(ch) = self.channel else { return };
        if self.loading_older.contains(&ch) || self.history_done.contains(&ch) {
            return;
        }
        let Some(first) = self.client.store.read().messages.get(&ch).and_then(|m| m.front().map(|m| m.id)) else { return };
        self.loading_older.insert(ch);
        let rest = self.client.rest.clone();
        let store = self.client.store.clone();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(async move { rest.messages(ch, Some(first), 50).await }).await;
            let done = matches!(&r, Ok(m) if m.len() < 50);
            if let Ok(msgs) = r {
                store.add_history(ch, msgs);
            }
            let _ = this.update(cx, |this, _| {
                this.loading_older.remove(&ch);
                if done {
                    this.history_done.insert(ch);
                }
            });
        })
        .detach();
    }

    fn mark_read(&mut self, _cx: &mut Context<Self>) {
        let Some(ch) = self.channel else { return };
        let (last, unread) = {
            let s = self.client.store.read();
            let last = s.messages.get(&ch).and_then(|m| m.back().map(|m| m.id));
            let unread = s.channels.get(&ch).map(|c| s.is_unread(c)).unwrap_or(false) || s.mentions.contains_key(&ch);
            (last, unread)
        };
        let (Some(last), true) = (last, unread) else { return };
        self.client.store.mark_read(ch, last);
        let rest = self.client.rest.clone();
        runtime::handle().spawn(async move {
            let _ = rest.ack(ch, last).await;
        });
    }

    fn maybe_send_typing(&mut self, _cx: &mut Context<Self>) {
        let Some(ch) = self.channel else { return };
        if !self.plugins.allow_typing() || self.editing.is_some() {
            return;
        }
        if self.last_typing.is_some_and(|t| t.elapsed() < Duration::from_secs(8)) {
            return;
        }
        self.last_typing = Some(Instant::now());
        let rest = self.client.rest.clone();
        runtime::handle().spawn(async move {
            let _ = rest.typing(ch).await;
        });
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Some(ch) = self.channel else { return };
        let text = self.composer.read(cx).text();
        if text.trim().is_empty() {
            return;
        }
        self.composer.update(cx, |c, cx| c.clear(cx));
        self.last_typing = None;
        let rest = self.client.rest.clone();

        if let Some(id) = self.editing.take() {
            runtime::handle().spawn(async move {
                if let Err(e) = rest.edit_message(ch, id, &text).await {
                    tracing::warn!("edit failed: {e}");
                }
            });
            cx.notify();
            return;
        }

        if let Some(rest_of) = text.trim_start().strip_prefix('/') {
            let (name, args) = rest_of.split_once(char::is_whitespace).unwrap_or((rest_of, ""));
            let cmd = self.commands.get(&self.guild).and_then(|l| l.iter().find(|c| c["name"].as_str() == Some(name)).cloned());
            if let Some(cmd) = cmd {
                match dc_core::commands::parse_options(&cmd, args) {
                    Ok(options) => {
                        let session = self.client.store.read().session_id.clone().unwrap_or_default();
                        let guild = self.guild;
                        runtime::handle().spawn(async move {
                            if let Err(e) = rest.run_command(&cmd, options, guild, ch, &session).await {
                                tracing::warn!("command failed: {e}");
                            }
                        });
                        self.notice = None;
                    }
                    Err(e) => {
                        self.notice = Some(e.into());
                        self.composer.update(cx, |c, cx| c.set_text(text.clone(), cx));
                    }
                }
                cx.notify();
                return;
            }
        }
        let text = if crate::config::Settings::with(|s| s.convert_emoticons) { crate::emoji::convert_emoticons(&text) } else { text };
        let mut out = Outgoing { content: text, reply_to: self.reply_to.take(), reply_mention: true, silent: false };
        if !self.plugins.before_send(&mut out) {
            return;
        }
        runtime::handle().spawn(async move {
            let r = rest.send_message_with(ch, &out.content, out.reply_to, out.reply_mention, out.silent).await;
            if let Err(e) = r {
                tracing::warn!("send failed: {e}");
            }
        });
        cx.notify();
    }

    fn upload(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let Some(ch) = self.channel else { return };
        let caption = self.composer.read(cx).text();
        self.composer.update(cx, |c, cx| c.clear(cx));
        let rest = self.client.rest.clone();
        let plugins = self.plugins.clone();
        runtime::handle().spawn(async move {
            let mut files = Vec::new();
            for p in paths.into_iter().take(10) {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
                let name = plugins.upload_name(&name);
                match tokio::fs::read(&p).await {
                    Ok(data) => files.push((name, data)),
                    Err(e) => tracing::warn!("can't read {}: {e}", p.display()),
                }
            }
            if !files.is_empty() {
                if let Err(e) = rest.send_files(ch, &caption, files).await {
                    tracing::warn!("upload failed: {e}");
                }
            }
        });
    }

    fn mark_all_read(&mut self, cx: &mut Context<Self>) {
        let pairs: Vec<(Snowflake, Snowflake)> = {
            let s = self.client.store.read();
            s.channels.values().filter(|c| s.is_unread(c) || s.mentions.contains_key(&c.id)).filter_map(|c| c.last_message_id.map(|m| (c.id, m))).collect()
        };
        for (c, m) in &pairs {
            self.client.store.mark_read(*c, *m);
        }
        let rest = self.client.rest.clone();
        runtime::handle().spawn(async move {
            for chunk in pairs.chunks(100) {
                let _ = rest.bulk_ack(chunk).await;
            }
        });
        cx.notify();
    }

    fn translate(&mut self, msg: Snowflake, text: String, cx: &mut Context<Self>) {
        if self.translations.remove(&msg).is_some() {
            cx.notify();
            return;
        }
        self.translations.insert(msg, "Translating…".into());
        let http = self.client.rest.http().clone();
        let target = match self.plugins.option_str("Translate", "target") {
            t if t.is_empty() => "en".to_string(),
            t => t,
        };
        cx.spawn(async move |this, cx| {
            let url = format!("https://translate.googleapis.com/translate_a/single?client=gtx&sl=auto&tl={target}&dt=t&q={}", url_encode(&text));
            let r = runtime::spawn(async move {
                let v: serde_json::Value = http.get(url).send().await.ok()?.json().await.ok()?;
                let out: String = v[0].as_array()?.iter().filter_map(|p| p[0].as_str()).collect();
                let lang = v[2].as_str().unwrap_or("?").to_string();
                Some(format!("{out}  (from {lang})"))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.translations.insert(msg, r.unwrap_or_else(|| "Couldn't translate this message.".into()));
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn upload_bytes(&mut self, name: String, data: Vec<u8>, cx: &mut Context<Self>) {
        let Some(ch) = self.channel else { return };
        let caption = self.composer.read(cx).text();
        self.composer.update(cx, |c, cx| c.clear(cx));
        let rest = self.client.rest.clone();
        let name = self.plugins.upload_name(&name);
        runtime::handle().spawn(async move {
            if let Err(e) = rest.send_files(ch, &caption, vec![(name, data)]).await {
                tracing::warn!("upload failed: {e}");
            }
        });
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |this, cx| this.upload(paths, cx));
            }
        })
        .detach();
    }

    fn open_profile(&mut self, user: Snowflake, cx: &mut Context<Self>) {
        self.profile = Some((user, None));
        let rest = self.client.rest.clone();
        let guild = self.guild;
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(async move { rest.profile(user, guild).await }).await;
            let _ = this.update(cx, |this, cx| {
                if let (Some(p), Ok(v)) = (this.profile.as_mut(), r) {
                    if p.0 == user {
                        p.1 = Some(v);
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn change_volume(&mut self, user: Snowflake, delta: i32, cx: &mut Context<Self>) {
        let mut settings = crate::config::Settings::load();
        let max = self.plugins.max_user_volume() as i32;
        let cur = settings.user_volumes.get(&user.to_string()).copied().unwrap_or(100) as i32;
        let new = (cur + delta).clamp(0, max) as u32;
        settings.user_volumes.insert(user.to_string(), new);
        settings.save();
        if let Some(h) = self.voice.as_ref().and_then(|v| v.handle.as_ref()) {
            h.set_user_volume(user.0, new);
        }
        cx.notify();
    }

    fn message_user(&mut self, user: Snowflake, cx: &mut Context<Self>) {
        self.profile = None;
        let rest = self.client.rest.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(ch) = runtime::spawn(async move { rest.open_dm(user).await }).await {
                let _ = this.update(cx, |this, cx| {
                    this.guild = None;
                    this.select_channel(ch.id, cx);
                });
            }
        })
        .detach();
    }

    // ── Status, inbox, sounds ───────────────────────────────────────────────

    fn voice_sound(&self, d: &serde_json::Value) {
        let Some(v) = &self.voice else { return };
        if !crate::config::Settings::with(|s| s.voice_sounds) {
            return;
        }
        let me = self.client.store.read().me.as_ref().map(|u| u.id.to_string());
        if d["user_id"].as_str().map(String::from) == me {
            return;
        }
        let ours = v.channel.to_string();
        let joined = d["channel_id"].as_str() == Some(&ours);
        // A leave shows up as channel_id null (or another channel) for someone who was here.
        let was_here = self
            .client
            .store
            .read()
            .voice
            .get(&serde_json::from_value::<Snowflake>(d["user_id"].clone()).unwrap_or_default())
            .is_some_and(|vs| vs.channel_id == Some(v.channel));
        if joined && !was_here {
            dc_voice::audio::play(dc_voice::audio::Sound::Join);
        } else if !joined && was_here {
            dc_voice::audio::play(dc_voice::audio::Sound::Leave);
        }
    }

    fn set_status(&mut self, status: &str, cx: &mut Context<Self>) {
        let mut st = crate::config::Settings::load();
        st.status = status.to_string();
        st.save();
        self.client.gateway.set_presence(status, Some(&st.custom_status));
        cx.notify();
    }

    fn status_menu(&self) -> Vec<MenuItem> {
        let mut items: Vec<MenuItem> = [("online", "Online"), ("idle", "Idle"), ("dnd", "Do Not Disturb"), ("invisible", "Invisible")]
            .into_iter()
            .map(|(id, label)| item(label, None, move |this, _, cx| this.set_status(id, cx)))
            .collect();
        items.push(item("Set Custom Status", Some(Icon::edit), |this, window, cx| {
            let current = crate::config::Settings::load().custom_status;
            let input = cx.new(|cx| {
                let mut i = TextInput::new(cx, "What's happening?");
                i.set_text(current, cx);
                i
            });
            this._subs.push(cx.subscribe(&input, |this, input, _: &Submitted, cx| {
                let text = input.read(cx).text();
                let mut st = crate::config::Settings::load();
                st.custom_status = text.clone();
                st.save();
                this.client.gateway.set_presence(&st.status, Some(&text));
                this.status_input = None;
                cx.notify();
            }));
            window.focus(&input.read(cx).focus_handle(cx));
            this.status_input = Some(input);
            cx.notify();
        }));
        items
    }

    fn render_status_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let input = self.status_input.clone()?;
        Some(
            div()
                .id("status-backdrop")
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(ca(dc_themes::Color(0x000000), 0.6))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.status_input = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("status-card")
                        .w(px(440.))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_6()
                        .rounded_lg()
                        .bg(c(t.surface))
                        .shadow_lg()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(c(t.header)).child("Set a custom status"))
                        .child(ui::field(input, cx))
                        .child(div().text_xs().text_color(c(t.muted)).child("Enter to save. Leave it empty to clear.")),
                )
                .into_any_element(),
        )
    }

    fn toggle_inbox(&mut self, cx: &mut Context<Self>) {
        if self.inbox.take().is_some() {
            cx.notify();
            return;
        }
        self.inbox = Some(None);
        let rest = self.client.rest.clone();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(async move { rest.mentions().await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.inbox.is_some() {
                    this.inbox = Some(Some(r.unwrap_or_default()));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ── Menus, shortcuts, message actions ───────────────────────────────────

    fn dev_mode(&self) -> bool {
        crate::config::Settings::load().developer_mode
    }

    fn open_menu(&mut self, at: gpui::Point<gpui::Pixels>, items: Vec<MenuItem>, cx: &mut Context<Self>) {
        self.menu = Some((at, items));
        cx.notify();
    }

    fn message_menu(&self, msg: &Message) -> Vec<MenuItem> {
        let me = self.client.store.read().me.as_ref().map(|u| u.id);
        let mine = me == Some(msg.author.id);
        let (ch, id) = (msg.channel_id, msg.id);
        let guild = msg.guild_id.or(self.guild);
        let content = msg.content.clone();
        let pinned = msg.pinned;
        let mut items = vec![
            item("Add Reaction", Some(Icon::smile), move |this, _, cx| {
                this.emoji_for = Some(Some(id));
                cx.notify();
            }),
            item("Reply", Some(Icon::reply), move |this, window, cx| {
                this.reply_to = Some(id);
                window.focus(&this.composer.read(cx).focus_handle(cx));
                cx.notify();
            }),
        ];
        if mine {
            let m = msg.clone();
            items.push(item("Edit Message", Some(Icon::edit), move |this, window, cx| this.start_edit(&m, window, cx)));
        }
        items.push(item(if pinned { "Unpin Message" } else { "Pin Message" }, Some(Icon::pin), move |this, _, _| {
            let rest = this.client.rest.clone();
            runtime::handle().spawn(async move {
                let _ = rest.set_pinned(ch, id, !pinned).await;
            });
        }));
        let text = content.clone();
        items.push(item("Copy Text", Some(Icon::copy), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()))));
        let link = format!("https://discord.com/channels/{}/{ch}/{id}", guild.map(|g| g.to_string()).unwrap_or_else(|| "@me".into()));
        items.push(item("Copy Message Link", Some(Icon::link), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.clone()))));
        if self.plugins.is_enabled("Translate") {
            let text = content.clone();
            items.push(item("Translate", Some(Icon::globe), move |this, _, cx| this.translate(id, text.clone(), cx)));
        }
        if self.plugins.is_enabled("ViewRaw") {
            let text = content.clone();
            items.push(item("View Raw", Some(Icon::code), move |this, _, cx| {
                this.raw = Some(text.clone());
                cx.notify();
            }));
        }
        if self.dev_mode() {
            items.push(item("Copy Message ID", Some(Icon::copy), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(id.to_string()))));
        }
        if mine {
            let mut del = item("Delete Message", Some(Icon::trash), move |this, _, _| {
                let rest = this.client.rest.clone();
                runtime::handle().spawn(async move {
                    let _ = rest.delete_message(ch, id).await;
                });
            });
            del.danger = true;
            items.push(del);
        }
        items
    }

    fn channel_menu(&self, ch: Snowflake) -> Vec<MenuItem> {
        let (guild, muted, last) = {
            let s = self.client.store.read();
            let c = s.channels.get(&ch);
            (c.and_then(|c| c.guild_id), c.is_some_and(|c| s.is_muted(c)), c.and_then(|c| c.last_message_id))
        };
        let mut items = vec![item("Mark As Read", Some(Icon::check), move |this, _, cx| {
            if let Some(m) = last {
                this.client.store.mark_read(ch, m);
                let rest = this.client.rest.clone();
                runtime::handle().spawn(async move {
                    let _ = rest.ack(ch, m).await;
                });
            }
            cx.notify();
        })];
        if let Some(g) = guild {
            items.push(item(if muted { "Unmute Channel" } else { "Mute Channel" }, Some(if muted { Icon::bell } else { Icon::bell_off }), move |this, _, _| this.toggle_mute(g, Some(ch))));
        }
        let link = format!("https://discord.com/channels/{}/{ch}", guild.map(|g| g.to_string()).unwrap_or_else(|| "@me".into()));
        items.push(item("Copy Link", Some(Icon::link), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(link.clone()))));
        if self.dev_mode() {
            items.push(item("Copy Channel ID", Some(Icon::copy), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(ch.to_string()))));
        }
        items
    }

    fn guild_menu(&self, g: Snowflake) -> Vec<MenuItem> {
        let muted = self.client.store.read().muted_guilds.contains(&g);
        let mut items = vec![
            item("Mark As Read", Some(Icon::check), move |this, _, cx| {
                let pairs: Vec<(Snowflake, Snowflake)> = {
                    let s = this.client.store.read();
                    s.channels.values().filter(|c| c.guild_id == Some(g) && s.is_unread(c)).filter_map(|c| c.last_message_id.map(|m| (c.id, m))).collect()
                };
                for (c, m) in &pairs {
                    this.client.store.mark_read(*c, *m);
                }
                let rest = this.client.rest.clone();
                runtime::handle().spawn(async move {
                    for chunk in pairs.chunks(100) {
                        let _ = rest.bulk_ack(chunk).await;
                    }
                });
                cx.notify();
            }),
            item(if muted { "Unmute Server" } else { "Mute Server" }, Some(if muted { Icon::bell } else { Icon::bell_off }), move |this, _, _| this.toggle_mute(g, None)),
        ];
        if self.dev_mode() {
            items.push(item("Copy Server ID", Some(Icon::copy), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(g.to_string()))));
        }
        items
    }

    fn user_menu(&self, user: Snowflake) -> Vec<MenuItem> {
        let name = self.client.store.read().users.get(&user).map(|u| u.username.clone()).unwrap_or_default();
        let mut items = vec![
            item("Profile", Some(Icon::users), move |this, _, cx| this.open_profile(user, cx)),
            item("Message", Some(Icon::message), move |this, _, cx| this.message_user(user, cx)),
            item("Copy Username", Some(Icon::copy), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(name.clone()))),
        ];
        if self.dev_mode() {
            items.push(item("Copy User ID", Some(Icon::copy), move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(user.to_string()))));
        }
        items
    }

    fn render_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let (at, items) = self.menu.clone()?;
        let rows = items.into_iter().enumerate().map(|(i, it)| {
            let color = if it.danger { t.danger } else { t.text };
            let action = it.action.clone();
            div()
                .id(("menu", i))
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .px_2()
                .py(px(6.))
                .rounded_sm()
                .cursor_pointer()
                .text_sm()
                .text_color(c(color))
                .hover(move |d| d.bg(c(if it.danger { t.danger } else { t.accent })).text_color(gpui::white()))
                .child(it.label.clone())
                .children(it.icon.map(|i| icons::icon(i, 16., c(color))))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.menu = None;
                    action(this, window, cx);
                    cx.notify();
                }))
        });
        Some(
            div()
                .id("menu-backdrop")
                .absolute()
                .size_full()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }))
                .on_mouse_down(gpui::MouseButton::Right, cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }))
                .child(gpui::deferred(
                    gpui::anchored().position(at).snap_to_window_with_margin(px(8.)).child(
                        div()
                            .id("menu-panel")
                            .w(px(220.))
                            .p_1()
                            .rounded_md()
                            .bg(c(t.rail))
                            .border_1()
                            .border_color(c(t.border))
                            .shadow_lg()
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .children(rows),
                    ),
                ))
                .into_any_element(),
        )
    }

    fn edit_last(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ch) = self.channel else { return };
        let me = self.client.store.read().me.as_ref().map(|u| u.id);
        let last = self.client.store.read().messages.get(&ch).and_then(|l| l.iter().rev().find(|m| Some(m.author.id) == me).cloned());
        if let Some(m) = last {
            self.start_edit(&m, window, cx);
        }
    }

    fn close_overlay(&mut self, _: &CloseOverlay, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some()
            || self.switcher.take().is_some()
            || self.emoji_for.take().is_some()
            || self.gifs.take().is_some()
            || self.viewer.take().is_some()
            || self.raw.take().is_some()
            || self.profile.take().is_some()
            || self.picker.take().is_some()
        {
        } else if self.stickers_open {
            self.stickers_open = false;
        } else if self.editing.take().is_some() {
            self.composer.update(cx, |c, cx| c.clear(cx));
        } else if self.reply_to.take().is_some() {
        } else if self.results.take().is_some() || self.pins.take().is_some() {
        } else {
            self.mark_read(cx);
        }
        window.focus(&self.composer.read(cx).focus_handle(cx));
        cx.notify();
    }

    fn quick_switch(&mut self, _: &QuickSwitch, window: &mut Window, cx: &mut Context<Self>) {
        if self.switcher.take().is_some() {
            cx.notify();
            return;
        }
        let input = cx.new(|cx| TextInput::new(cx, "Where would you like to go?"));
        self._subs.push(cx.subscribe_in(&input, window, |this, _, _: &Submitted, window, cx| this.switch_to(0, window, cx)));
        self._subs.push(cx.observe(&input, |_, _, cx| cx.notify()));
        window.focus(&input.read(cx).focus_handle(cx));
        self.switcher = Some(input);
        cx.notify();
    }

    /// (label, guild, channel)
    fn switcher_results(&self, cx: &App) -> Vec<(String, Option<Snowflake>, Snowflake)> {
        let Some(input) = &self.switcher else { return vec![] };
        let q = input.read(cx).text().to_lowercase();
        let s = self.client.store.read();
        let mut out = Vec::new();
        for ch in s.dms() {
            let name = ch.name.clone().unwrap_or_else(|| ch.recipient_ids.iter().filter_map(|u| s.users.get(u)).map(|u| u.display_name().to_string()).collect::<Vec<_>>().join(", "));
            if name.to_lowercase().contains(&q) {
                out.push((format!("@ {name}"), None, ch.id));
            }
        }
        for g in s.guild_order.iter().filter_map(|g| s.guilds.get(g)) {
            for ch in s.guild_channels(g.id) {
                if !matches!(ch.kind, ChannelKind::Text | ChannelKind::Announcement | ChannelKind::Forum) || !s.can_view(ch) {
                    continue;
                }
                let name = ch.name.clone().unwrap_or_default();
                if name.to_lowercase().contains(&q) {
                    out.push((format!("# {name}  —  {}", g.name), Some(g.id), ch.id));
                }
            }
        }
        // Unread first when no query.
        if q.is_empty() {
            out.sort_by_key(|(_, _, ch)| !s.channels.get(ch).is_some_and(|c| s.is_unread(c)));
        }
        out.truncate(12);
        out
    }

    fn switch_to(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((_, guild, ch)) = self.switcher_results(cx).into_iter().nth(ix) else { return };
        self.switcher = None;
        self.guild = guild;
        self.select_channel(ch, cx);
        window.focus(&self.composer.read(cx).focus_handle(cx));
    }

    fn render_switcher(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let input = self.switcher.clone()?;
        let rows = self.switcher_results(cx).into_iter().enumerate().map(|(i, (label, _, _))| {
            div()
                .id(("switch", i))
                .px_3()
                .py_2()
                .rounded_md()
                .cursor_pointer()
                .when(i == 0, |d| d.bg(c(t.selected)))
                .hover(|d| d.bg(c(t.hover)))
                .text_color(c(t.text))
                .truncate()
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| this.switch_to(i, window, cx)))
        });
        Some(
            div()
                .id("switcher-backdrop")
                .absolute()
                .size_full()
                .flex()
                .justify_center()
                .pt(px(120.))
                .bg(ca(dc_themes::Color(0x000000), 0.6))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.switcher = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("switcher")
                        .w(px(560.))
                        .h_auto()
                        .max_h(px(480.))
                        .flex()
                        .flex_col()
                        .gap_2()
                        .p_4()
                        .rounded_lg()
                        .bg(c(t.surface))
                        .shadow_lg()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(div().px_3().py_2().rounded_md().bg(c(t.rail)).text_lg().child(input))
                        .children(rows)
                        .child(div().text_xs().text_color(c(t.muted)).child("Enter to jump · Esc to close")),
                )
                .into_any_element(),
        )
    }

    fn step_channel(&mut self, delta: i32, cx: &mut Context<Self>) {
        let list: Vec<Snowflake> = {
            let s = self.client.store.read();
            match self.guild {
                Some(g) => s.guild_channels(g).into_iter().filter(|c| matches!(c.kind, ChannelKind::Text | ChannelKind::Announcement | ChannelKind::Forum) && s.can_view(c)).map(|c| c.id).collect(),
                None => s.dms().into_iter().map(|c| c.id).collect(),
            }
        };
        if list.is_empty() {
            return;
        }
        let cur = self.channel.and_then(|c| list.iter().position(|x| *x == c)).unwrap_or(0) as i32;
        let next = (cur + delta).rem_euclid(list.len() as i32) as usize;
        self.select_channel(list[next], cx);
    }

    // ── Composer extras: autocomplete, GIFs, stickers ───────────────────────

    /// The word being typed before the cursor, if it's an @, : or / token.
    fn current_token(&self, cx: &App) -> Option<(char, std::ops::Range<usize>, String)> {
        let input = self.composer.read(cx);
        let text = input.text();
        let cur = input.cursor().min(text.len());
        let before = &text[..cur];
        let start = before.rfind(|c: char| c.is_whitespace()).map(|i| i + 1).unwrap_or(0);
        let word = &before[start..];
        let first = word.chars().next()?;
        match first {
            '@' | ':' if word.len() >= 2 => Some((first, start..cur, word[1..].to_lowercase())),
            '/' if start == 0 => Some(('/', start..cur, word[1..].to_lowercase())),
            _ => None,
        }
    }

    /// (label, replacement, image url)
    fn suggestions(&self, cx: &App) -> Vec<(String, String, Option<String>)> {
        let Some((kind, _, q)) = self.current_token(cx) else { return vec![] };
        let s = self.client.store.read();
        let mut out = Vec::new();
        match kind {
            '@' => {
                let mut seen = HashSet::new();
                let mut push = |u: &dc_core::User, out: &mut Vec<(String, String, Option<String>)>| {
                    if seen.insert(u.id) && (u.username.to_lowercase().starts_with(&q) || u.display_name().to_lowercase().starts_with(&q)) {
                        out.push((format!("{} @{}", u.display_name(), u.username), format!("<@{}> ", u.id), Some(u.avatar_url(32))));
                    }
                };
                if let Some(list) = self.guild.and_then(|g| s.member_lists.get(&g)) {
                    for it in list.iter().flatten() {
                        if let dc_core::store::ListItem::Member { user, .. } = it {
                            if let Some(u) = s.users.get(user) {
                                push(u, &mut out);
                            }
                        }
                    }
                }
                if let Some(msgs) = self.channel.and_then(|c| s.messages.get(&c)) {
                    for m in msgs.iter().rev() {
                        push(&m.author, &mut out);
                    }
                }
                if let Some(ch) = self.channel.and_then(|c| s.channels.get(&c)) {
                    for u in ch.recipient_ids.iter().filter_map(|u| s.users.get(u)) {
                        push(u, &mut out);
                    }
                }
            }
            ':' => {
                let guilds = self.guild.into_iter().chain(s.guild_order.iter().copied());
                for g in guilds.filter_map(|g| s.guilds.get(&g)) {
                    for e in &g.emojis {
                        let (Some(id), Some(name)) = (e.id, e.name.as_ref()) else { continue };
                        if name.to_lowercase().starts_with(&q) {
                            out.push((format!(":{name}:"), format!("{} ", crate::emoji::custom_tag(name, id.0, e.animated)), Some(crate::emoji::custom_url(id.0, e.animated, 32))));
                        }
                    }
                }
            }
            _ => {
                for c in self.commands.get(&self.guild).into_iter().flatten() {
                    let name = c["name"].as_str().unwrap_or_default();
                    if c["type"].as_u64().unwrap_or(1) == 1 && name.starts_with(&q) {
                        let opts: Vec<String> = c["options"].as_array().into_iter().flatten().filter_map(|o| o["name"].as_str().map(|n| format!("{n}:"))).collect();
                        let desc = c["description"].as_str().unwrap_or_default();
                        out.push((format!("/{name} {} — {desc}", opts.join(" ")), format!("/{name} "), None));
                    }
                }
            }
        }
        out.truncate(8);
        out
    }

    fn accept_suggestion(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((_, range, _)) = self.current_token(cx) else { return };
        let Some((_, replacement, _)) = self.suggestions(cx).into_iter().nth(ix) else { return };
        self.composer.update(cx, |c, cx| c.replace_range(range, &replacement, cx));
        cx.notify();
    }

    fn ensure_commands(&mut self, cx: &mut Context<Self>) {
        let key = self.guild;
        if self.commands.contains_key(&key) {
            return;
        }
        self.commands.insert(key, vec![]);
        let rest = self.client.rest.clone();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(async move { rest.command_index(key).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.commands.insert(key, r.unwrap_or_default());
                cx.notify();
            });
        })
        .detach();
    }

    fn render_suggestions(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let items = self.suggestions(cx);
        if items.is_empty() {
            return None;
        }
        Some(
            div()
                .mb_1()
                .p_1()
                .rounded_md()
                .bg(c(t.surface))
                .border_1()
                .border_color(c(t.border))
                .children(items.into_iter().enumerate().map(|(i, (label, _, image))| {
                    div()
                        .id(("sugg", i))
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .when(i == 0, |d| d.bg(c(t.selected)))
                        .hover(|d| d.bg(c(t.hover)))
                        .children(image.map(|u| img(u).size(px(20.)).rounded_full()))
                        .child(div().truncate().text_sm().text_color(c(t.text)).child(label))
                        .on_click(cx.listener(move |this, _, _, cx| this.accept_suggestion(i, cx)))
                }))
                .child(div().px_2().text_xs().text_color(c(t.muted)).child("Tab to pick the highlighted one"))
                .into_any_element(),
        )
    }

    fn toggle_gifs(&mut self, cx: &mut Context<Self>) {
        if self.gifs.is_some() {
            self.gifs = None;
            cx.notify();
            return;
        }
        self.stickers_open = false;
        self.load_gifs(cx);
    }

    fn load_gifs(&mut self, cx: &mut Context<Self>) {
        let q = self.gif_search.read(cx).text();
        self.gifs = Some(None);
        let rest = self.client.rest.clone();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(async move { rest.gifs(&q).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.gifs.is_some() {
                    this.gifs = Some(Some(r.unwrap_or_default()));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn send_gif(&mut self, url: String, cx: &mut Context<Self>) {
        self.gifs = None;
        let Some(ch) = self.channel else { return };
        let rest = self.client.rest.clone();
        runtime::handle().spawn(async move {
            let _ = rest.send_message(ch, &url, None).await;
        });
        cx.notify();
    }

    fn send_sticker(&mut self, sticker: Snowflake, cx: &mut Context<Self>) {
        self.stickers_open = false;
        let Some(ch) = self.channel else { return };
        let rest = self.client.rest.clone();
        runtime::handle().spawn(async move {
            let _ = rest.send_sticker(ch, sticker).await;
        });
        cx.notify();
    }

    fn render_gif_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let gifs = self.gifs.clone()?;
        let cells: Vec<AnyElement> = gifs
            .clone()
            .unwrap_or_default()
            .into_iter()
            .enumerate()
            .filter_map(|(i, g)| {
                let preview = g["gif_src"].as_str().or(g["src"].as_str()).or(g["preview"].as_str())?.to_string();
                let url = g["url"].as_str().unwrap_or(&preview).to_string();
                Some(
                    div()
                        .id(("gif", i))
                        .w(px(190.))
                        .h(px(120.))
                        .rounded_md()
                        .overflow_hidden()
                        .cursor_pointer()
                        .child(img(preview).size_full().object_fit(gpui::ObjectFit::Cover))
                        .on_click(cx.listener(move |this, _, _, cx| this.send_gif(url.clone(), cx)))
                        .into_any_element(),
                )
            })
            .collect();
        Some(picker_shell("gif-picker", cx)
            .child(div().p_2().child(div().px_2().py_1().rounded_md().bg(c(t.rail)).child(self.gif_search.clone())))
            .child(
                div()
                    .id("gif-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when(gifs.is_none(), |d| d.child(div().text_color(c(t.muted)).child("Loading…")))
                    .children(cells),
            )
            .child(div().px_3().pb_2().text_xs().text_color(c(t.muted)).child("Powered by Tenor"))
            .into_any_element())
    }

    fn render_sticker_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        if !self.stickers_open {
            return None;
        }
        let s = self.client.store.read();
        let order: Vec<Snowflake> = self.guild.into_iter().chain(s.guild_order.iter().copied().filter(|g| Some(*g) != self.guild)).collect();
        let stickers: Vec<dc_core::Sticker> = order.iter().filter_map(|g| s.guilds.get(g)).flat_map(|g| g.stickers.clone()).filter(|st| st.url(160).is_some()).collect();
        drop(s);
        let empty = stickers.is_empty();
        Some(picker_shell("sticker-picker", cx)
            .child(
                div()
                    .id("sticker-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .when(empty, |d| d.child(div().text_color(c(t.muted)).child("Your servers have no stickers.")))
                    .children(stickers.into_iter().map(|st| {
                        let id = st.id;
                        div()
                            .id(("sticker", id.0))
                            .size(px(90.))
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|d| d.bg(c(t.hover)))
                            .child(img(st.url(160).unwrap_or_default()).size_full().object_fit(gpui::ObjectFit::Contain))
                            .on_click(cx.listener(move |this, _, _, cx| this.send_sticker(id, cx)))
                    })),
            )
            .into_any_element())
    }

    fn vote(&mut self, ch: Snowflake, msg: Snowflake, poll: &dc_core::Poll, answer: u32) {
        // Toggle this answer; keep others when multiselect.
        let mut chosen: Vec<u32> = if poll.allow_multiselect {
            poll.answers.iter().map(|a| a.answer_id).filter(|id| poll.count(*id).1).collect()
        } else {
            vec![]
        };
        if poll.count(answer).1 {
            chosen.retain(|a| *a != answer);
        } else {
            chosen.push(answer);
        }
        let rest = self.client.rest.clone();
        runtime::handle().spawn(async move {
            let _ = rest.vote(ch, msg, &chosen).await;
        });
    }

    fn toggle_mute(&mut self, guild: Snowflake, channel: Option<Snowflake>) {
        let muted = {
            let s = self.client.store.read();
            match channel {
                Some(c) => s.muted_channels.contains(&c),
                None => s.muted_guilds.contains(&guild),
            }
        };
        let rest = self.client.rest.clone();
        runtime::handle().spawn(async move {
            let _ = rest.set_muted(guild, channel, !muted).await;
        });
    }

    // ── Friends, pins, search, notifications ────────────────────────────────

    fn maybe_notify(&self, d: &serde_json::Value) {
        let Ok(m) = serde_json::from_value::<Message>(d.clone()) else { return };
        let s = self.client.store.read();
        let me = s.me.as_ref().map(|u| u.id);
        if Some(m.author.id) == me {
            return;
        }
        let looking = self.window_active && self.channel == Some(m.channel_id);
        let chan = s.channels.get(&m.channel_id);
        let is_dm = chan.is_some_and(|c| c.kind.is_dm());
        let mentioned = me.is_some_and(|me| m.mentions.iter().any(|u| u.id == me)) || m.mention_everyone;
        let muted = chan.is_some_and(|c| s.is_muted(c)) && !me.is_some_and(|me| m.mentions.iter().any(|u| u.id == me));
        if looking || muted || !(is_dm || mentioned) {
            return;
        }
        if !is_dm && crate::config::Settings::with(|s| s.notify_all_dms_only) {
            return;
        }
        let where_ = match chan {
            Some(c) if !c.kind.is_dm() => format!(" (#{})", c.name.clone().unwrap_or_default()),
            _ => String::new(),
        };
        let title = format!("{}{where_}", m.author.display_name());
        let body: String = format::resolve(&m.content, &s, m.guild_id).chars().take(200).collect();
        drop(s);
        let st = crate::config::Settings::load();
        if st.status == "dnd" {
            return;
        }
        if st.message_sound {
            dc_voice::audio::play(dc_voice::audio::Sound::Message);
        }
        let (title, body) = if st.streamer_mode { ("New message".to_string(), "Streamer Mode is hiding the details.".to_string()) } else { (title, body) };
        if st.desktop_notifications {
            std::thread::spawn(move || {
                let _ = notify_rust::Notification::new().appname("Driftcord").summary(&title).body(&body).show();
            });
        }
    }

    fn set_friend(&mut self, user: Snowflake, add: bool) {
        let rest = self.client.rest.clone();
        runtime::handle().spawn(async move {
            let _ = rest.set_relationship(user, add).await;
        });
    }

    fn toggle_pins(&mut self, cx: &mut Context<Self>) {
        let Some(ch) = self.channel else { return };
        if self.pins.as_ref().is_some_and(|p| p.0 == ch) {
            self.pins = None;
            cx.notify();
            return;
        }
        self.pins = Some((ch, None));
        let rest = self.client.rest.clone();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(async move { rest.pins(ch).await }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(p) = this.pins.as_mut().filter(|p| p.0 == ch) {
                    p.1 = Some(r.unwrap_or_default());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn run_search(&mut self, cx: &mut Context<Self>) {
        let Some(ch) = self.channel else { return };
        let q = self.search.read(cx).text();
        if q.trim().is_empty() {
            self.results = None;
            cx.notify();
            return;
        }
        let guild = self.guild;
        self.results = Some((q.clone(), None));
        let rest = self.client.rest.clone();
        let query = q.clone();
        cx.spawn(async move |this, cx| {
            let r = runtime::spawn(async move { rest.search(guild, ch, &query).await }).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(res) = this.results.as_mut().filter(|r| r.0 == q) {
                    res.1 = Some(r.unwrap_or_default());
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn jump_to(&mut self, ch: Snowflake, cx: &mut Context<Self>) {
        self.inbox = None;
        self.pins = None;
        self.results = None;
        let guild = self.client.store.read().channels.get(&ch).and_then(|c| c.guild_id);
        self.guild = guild;
        self.select_channel(ch, cx);
    }

    /// Pins or search results, shown as a panel on the right.
    fn render_side_results(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let (title, msgs, loading) = if let Some(r) = &self.inbox {
            ("Mentions", r.clone().unwrap_or_default(), r.is_none())
        } else if let Some((_, r)) = &self.results {
            ("Search results", r.clone().unwrap_or_default(), r.is_none())
        } else if let Some((_, p)) = &self.pins {
            ("Pinned messages", p.clone().unwrap_or_default(), p.is_none())
        } else {
            return None;
        };
        let s = self.client.store.read();
        let rows: Vec<AnyElement> = msgs
            .iter()
            .map(|m| {
                let ch = m.channel_id;
                let text: String = format::resolve(&m.content, &s, m.guild_id).chars().take(300).collect();
                div()
                    .id(("result", m.id.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded_md()
                    .bg(c(t.chat))
                    .cursor_pointer()
                    .hover(|d| d.bg(c(t.hover)))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(m.author.display_name().to_string()))
                            .child(div().text_xs().text_color(c(t.muted)).child(format::timestamp(m.id))),
                    )
                    .child(div().text_sm().text_color(c(t.text)).child(text))
                    .on_click(cx.listener(move |this, _, _, cx| this.jump_to(ch, cx)))
                    .into_any_element()
            })
            .collect();
        drop(s);
        let empty = rows.is_empty() && !loading;
        Some(
            div()
                .w(px(360.))
                .h_full()
                .flex_none()
                .flex()
                .flex_col()
                .bg(c(t.sidebar))
                .child(
                    div()
                        .h(px(48.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_4()
                        .border_b_1()
                        .border_color(c(t.border))
                        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(title))
                        .child(
                            div()
                                .id("close-side")
                                .cursor_pointer()
                                .text_color(c(t.muted))
                                .child("✕")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.pins = None;
                                    this.results = None;
                                    this.inbox = None;
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .id("side-results")
                        .flex_1()
                        .overflow_y_scroll()
                        .p_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .when(loading, |d| d.child(div().p_4().text_color(c(t.muted)).child("Loading…")))
                        .when(empty, |d| d.child(div().p_4().text_color(c(t.muted)).child("Nothing here.")))
                        .children(rows),
                )
                .into_any_element(),
        )
    }

    /// The Friends page shown on Home when no conversation is open.
    fn render_friends(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        let s = self.client.store.read();
        let tab = self.friends_tab;
        let mut people: Vec<(Snowflake, u8)> = s
            .relationships
            .iter()
            .map(|(id, kind)| (*id, *kind))
            .filter(|(id, kind)| match tab {
                0 => *kind == 1 && !matches!(s.presence.get(id), None | Some(dc_core::Status::Offline) | Some(dc_core::Status::Invisible)),
                1 => *kind == 1,
                2 => *kind == 3 || *kind == 4,
                _ => *kind == 2,
            })
            .collect();
        people.sort_by_key(|(id, _)| s.users.get(id).map(|u| u.display_name().to_lowercase()).unwrap_or_default());
        let rows: Vec<AnyElement> = people
            .into_iter()
            .map(|(id, kind)| {
                let u = s.users.get(&id).cloned().unwrap_or_default();
                let status = s.presence.get(&id).copied().unwrap_or_default();
                let label = match kind {
                    3 => "Incoming friend request".to_string(),
                    4 => "Outgoing friend request".to_string(),
                    2 => "Blocked".to_string(),
                    _ => format!("{status:?}"),
                };
                let mut actions = div().flex().gap_2();
                match kind {
                    3 => {
                        actions = actions
                            .child(ui::button(("accept", id.0), "Accept", cx).on_click(cx.listener(move |this, _, _, _| this.set_friend(id, true))))
                            .child(ui::link_button(("decline", id.0), "Ignore", cx).on_click(cx.listener(move |this, _, _, _| this.set_friend(id, false))));
                    }
                    4 => {
                        actions = actions.child(ui::link_button(("cancel", id.0), "Cancel", cx).on_click(cx.listener(move |this, _, _, _| this.set_friend(id, false))));
                    }
                    2 => {
                        actions = actions.child(ui::link_button(("unblock", id.0), "Unblock", cx).on_click(cx.listener(move |this, _, _, _| this.set_friend(id, false))));
                    }
                    _ => {
                        actions = actions.child(ui::button(("msg", id.0), "Message", cx).on_click(cx.listener(move |this, _, _, cx| this.message_user(id, cx))));
                    }
                }
                div()
                    .id(("friend", id.0))
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .hover(|d| d.bg(c(t.hover)))
                    .child(div().relative().child(ui::avatar(u.avatar_url(64), 36.)).child(div().absolute().bottom_0().right_0().child(status_dot(status, cx))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(u.display_name().to_string()))
                            .child(div().text_xs().text_color(c(t.muted)).child(label)),
                    )
                    .child(actions)
                    .into_any_element()
            })
            .collect();
        drop(s);
        let tabs = ["Online", "All", "Pending", "Blocked"];
        div()
            .flex_1()
            .h_full()
            .flex()
            .flex_col()
            .bg(c(t.chat))
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_4()
                    .px_4()
                    .border_b_1()
                    .border_color(c(t.border))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child("Friends"))
                    .children(tabs.into_iter().enumerate().map(|(i, name)| {
                        let sel = tab == i as u8;
                        div()
                            .id(name)
                            .px_2()
                            .py(px(2.))
                            .rounded_md()
                            .cursor_pointer()
                            .when(sel, |d| d.bg(c(t.selected)))
                            .text_color(if sel { c(t.header) } else { c(t.muted) })
                            .child(name)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.friends_tab = i as u8;
                                cx.notify();
                            }))
                    })),
            )
            .child(
                div()
                    .id("friends")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_4()
                    .when(rows.is_empty(), |d| d.child(div().text_color(c(t.muted)).child("No one here yet.")))
                    .children(rows),
            )
            .into_any_element()
    }

    fn render_forum(&self, forum: Snowflake, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        let s = self.client.store.read();
        let name = s.channels.get(&forum).and_then(|c| c.name.clone()).unwrap_or_default();
        let posts: Vec<AnyElement> = s
            .threads_of(forum)
            .into_iter()
            .map(|th| {
                let tid = th.id;
                let unread = s.is_unread(th);
                let author = th.owner_id.and_then(|o| s.users.get(&o)).map(|u| u.display_name().to_string()).unwrap_or_default();
                div()
                    .id(("post", tid.0))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_4()
                    .rounded_lg()
                    .bg(c(t.surface))
                    .cursor_pointer()
                    .hover(|d| d.bg(c(t.hover)))
                    .child(
                        div()
                            .font_weight(if unread { FontWeight::BOLD } else { FontWeight::SEMIBOLD })
                            .text_color(c(t.header))
                            .child(th.name.clone().unwrap_or_default()),
                    )
                    .child(div().text_xs().text_color(c(t.muted)).child(format!("{author} · {}", format::timestamp(th.id))))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_channel(tid, cx)))
                    .into_any_element()
            })
            .collect();
        drop(s);
        let empty = posts.is_empty();
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(c(t.chat))
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_4()
                    .border_b_1()
                    .border_color(c(t.border))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(t.header))
                    .child(format!("💬 {name}")),
            )
            .child(
                div()
                    .id("forum-posts")
                    .flex_1()
                    .overflow_y_scroll()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .when(empty, |d| d.child(div().text_color(c(t.muted)).child("No active posts.")))
                    .children(posts),
            )
            .into_any_element()
    }

    fn pick_emoji(&mut self, text: String, emoji: dc_core::Emoji, window: &mut Window, cx: &mut Context<Self>) {
        match self.emoji_for.take() {
            Some(Some(msg)) => {
                if let Some(ch) = self.channel {
                    self.toggle_reaction(ch, msg, emoji, false);
                }
            }
            _ => {
                self.composer.update(cx, |c, cx| c.insert(&text, cx));
                window.focus(&self.composer.read(cx).focus_handle(cx));
            }
        }
        cx.notify();
    }

    fn render_emoji_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        self.emoji_for?;
        let s = self.client.store.read();
        // This server's emoji first, then every other server's.
        let mut custom: Vec<dc_core::Emoji> = Vec::new();
        let order: Vec<Snowflake> = self.guild.into_iter().chain(s.guild_order.iter().copied().filter(|g| Some(*g) != self.guild)).collect();
        for g in order {
            if let Some(guild) = s.guilds.get(&g) {
                custom.extend(guild.emojis.iter().filter(|e| e.id.is_some()).cloned());
            }
        }
        drop(s);
        custom.truncate(300);
        let cell = |id: gpui::ElementId| {
            div().id(id).size(px(36.)).flex().items_center().justify_center().rounded_md().cursor_pointer().hover(|d| d.bg(c(t.hover)))
        };
        let custom_cells = custom.into_iter().enumerate().map(|(i, e)| {
            let id = e.id.map(|x| x.0).unwrap_or(0);
            let tag = crate::emoji::custom_tag(e.name.as_deref().unwrap_or("_"), id, e.animated);
            cell(("cemoji", i).into())
                .child(img(crate::emoji::custom_url(id, e.animated, 48)).size(px(26.)))
                .on_click(cx.listener(move |this, _, window, cx| this.pick_emoji(tag.clone(), e.clone(), window, cx)))
        });
        let unicode_cells = crate::emoji::COMMON.iter().enumerate().map(|(i, ch)| {
            let e = dc_core::Emoji { id: None, name: Some(ch.to_string()), animated: false };
            cell(("uemoji", i).into())
                .text_xl()
                .child(ch.to_string())
                .on_click(cx.listener(move |this, _, window, cx| this.pick_emoji(e.name.clone().unwrap_or_default(), e.clone(), window, cx)))
        });
        Some(
            div()
                .id("emoji-backdrop")
                .absolute()
                .size_full()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.emoji_for = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("emoji-picker")
                        .absolute()
                        .right(px(260.))
                        .bottom(px(90.))
                        .w(px(420.))
                        .h(px(400.))
                        .flex()
                        .flex_col()
                        .rounded_lg()
                        .bg(c(t.surface))
                        .border_1()
                        .border_color(c(t.border))
                        .shadow_lg()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .id("emoji-scroll")
                                .flex_1()
                                .overflow_y_scroll()
                                .p_2()
                                .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(c(t.muted)).p_1().child("SERVER EMOJI"))
                                .child(div().flex().flex_wrap().children(custom_cells))
                                .child(div().text_xs().font_weight(FontWeight::BOLD).text_color(c(t.muted)).p_1().child("EMOJI"))
                                .child(div().flex().flex_wrap().children(unicode_cells)),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_viewer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let (url, zoomed) = self.viewer.clone()?;
        let zoom = self.plugins.is_enabled("ImageZoom");
        let reverse = self.plugins.is_enabled("ReverseImageSearch");
        let enc = |u: &str| url_encode(u);
        let engines = [
            ("Google", format!("https://lens.google.com/uploadbyurl?url={}", enc(&url))),
            ("Yandex", format!("https://yandex.com/images/search?rpt=imageview&url={}", enc(&url))),
            ("TinEye", format!("https://tineye.com/search?url={}", enc(&url))),
        ];
        let open = url.clone();
        Some(
            div()
                .id("viewer")
                .absolute()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .bg(ca(dc_themes::Color(0x000000), 0.85))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.viewer = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("viewer-img")
                        .when(zoomed, |d| d.size_full().overflow_scroll())
                        .when(!zoomed, |d| d.max_w(gpui::relative(0.9)).max_h(gpui::relative(0.8)))
                        .when(zoom, |d| d.cursor_pointer())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            if zoom {
                                if let Some(v) = this.viewer.as_mut() {
                                    v.1 = !v.1;
                                }
                                cx.notify();
                            }
                        }))
                        .child(img(url.clone()).when(!zoomed, |i| i.max_w(px(1200.)).max_h(px(800.)).object_fit(gpui::ObjectFit::Contain))),
                )
                .child(
                    div()
                        .flex()
                        .gap_4()
                        .child(ui::link_button("open-original", "Open original", cx).on_click(move |_, _, cx| cx.open_url(&open)))
                        .when(reverse, |d| {
                            d.children(engines.into_iter().map(|(name, link)| {
                                ui::link_button(name, format!("Search {name}"), cx).on_click(move |_, _, cx| cx.open_url(&link))
                            }))
                        }),
                )
                .child(div().text_xs().text_color(c(t.muted)).child("Click outside to close")),
        )
        .map(|d| d.into_any_element())
    }

    fn render_raw(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let raw = self.raw.clone()?;
        let copy = raw.clone();
        Some(
            div()
                .id("raw-backdrop")
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(ca(dc_themes::Color(0x000000), 0.6))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.raw = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("raw-card")
                        .w(px(560.))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_6()
                        .rounded_lg()
                        .bg(c(t.surface))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(div().font_weight(FontWeight::BOLD).text_color(c(t.header)).child("Raw message"))
                        .child(div().p_3().rounded_md().bg(c(t.rail)).font_family("Consolas").text_sm().child(raw))
                        .child(ui::button("copy-raw", "Copy", cx).w(px(100.)).on_click(move |_, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                        })),
                )
                .into_any_element(),
        )
    }

    fn render_members(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let g = self.guild?;
        if !self.show_members || self.watching.is_some() {
            return None;
        }
        let s = self.client.store.read();
        let guild = s.guilds.get(&g);
        let platforms = self.plugins.is_enabled("PlatformIndicators");
        let rows: Vec<AnyElement> = s
            .member_lists
            .get(&g)
            .map(|l| {
                l.iter()
                    .flatten()
                    .map(|it| match it {
                        dc_core::store::ListItem::Group { id, count } => {
                            let name = guild
                                .and_then(|g| g.roles.iter().find(|r| r.id.to_string() == *id))
                                .map(|r| r.name.clone())
                                .unwrap_or_else(|| id.clone());
                            div()
                                .pt_4()
                                .px_4()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .text_color(c(t.muted))
                                .child(format!("{} — {count}", name.to_uppercase()))
                                .into_any_element()
                        }
                        dc_core::store::ListItem::Member { user, nick, roles, status } => {
                            let u = s.users.get(user);
                            let name = nick.clone().or_else(|| u.map(|u| u.display_name().to_string())).unwrap_or_default();
                            let color = guild.and_then(|g| {
                                g.roles.iter().filter(|r| r.color != 0 && roles.contains(&r.id)).max_by_key(|r| r.position).map(|r| r.color)
                            });
                            let avatar = u.map(|u| u.avatar_url(64)).unwrap_or_default();
                            let uid = *user;
                            div()
                                .id(("member", user.0))
                                .flex()
                                .items_center()
                                .gap_3()
                                .mx_2()
                                .px_2()
                                .h(px(44.))
                                .rounded_md()
                                .cursor_pointer()
                                .hover(|d| d.bg(c(t.hover)))
                                .when(*status == dc_core::Status::Offline, |d| d.opacity(0.4))
                                .child(
                                    div()
                                        .relative()
                                        .child(ui::avatar(avatar, 32.))
                                        .child(div().absolute().bottom_0().right_0().child(status_dot(*status, cx))),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(div().truncate().font_weight(FontWeight::MEDIUM).text_color(c(color.map(dc_themes::Color).unwrap_or(t.text))).child(name))
                                        .children(s.activity.get(user).map(|a| div().truncate().text_xs().text_color(c(t.muted)).child(a.clone()))),
                                )
                                .when(platforms, |d| {
                                    let icons: String = s
                                        .client_status
                                        .get(user)
                                        .map(|p| p.iter().map(|x| match x.as_str() { "mobile" => "📱", "web" => "🌐", _ => "🖥" }).collect())
                                        .unwrap_or_default();
                                    d.child(div().text_xs().child(icons))
                                })
                                .on_click(cx.listener(move |this, _, _, cx| this.open_profile(uid, cx)))
                                .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                    let items = this.user_menu(uid);
                                    this.open_menu(ev.position, items, cx);
                                }))
                                .into_any_element()
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Some(
            div()
                .id("members")
                .w(px(240.))
                .h_full()
                .flex_none()
                .bg(c(t.sidebar))
                .overflow_y_scroll()
                .pb_4()
                .children(rows)
                .into_any_element(),
        )
    }

    fn render_profile(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let (uid, data) = self.profile.clone()?;
        let s = self.client.store.read();
        let user = data
            .as_ref()
            .and_then(|d| serde_json::from_value::<dc_core::User>(d["user"].clone()).ok())
            .or_else(|| s.users.get(&uid).cloned())
            .unwrap_or_default();
        let bio = data.as_ref().and_then(|d| d["user_profile"]["bio"].as_str().or(d["user"]["bio"].as_str()).map(String::from)).unwrap_or_default();
        let pronouns = data.as_ref().and_then(|d| d["user_profile"]["pronouns"].as_str().map(String::from)).unwrap_or_default();
        let is_me = s.me.as_ref().map(|m| m.id) == Some(uid);
        let status = s.presence.get(&uid).copied().unwrap_or_default();
        let since = s.friends_since.get(&uid).cloned().filter(|_| self.plugins.is_enabled("FriendsSince"));
        let copy_link = self.plugins.is_enabled("CopyUserURLs");
        let in_call = self.voice.as_ref().is_some_and(|v| s.voice.get(&uid).and_then(|vs| vs.channel_id) == Some(v.channel));
        drop(s);
        let volume = crate::config::Settings::load().user_volumes.get(&uid.to_string()).copied().unwrap_or(100);
        Some(
            div()
                .id("profile-backdrop")
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(ca(dc_themes::Color(0x000000), 0.5))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.profile = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("profile-card")
                        .w(px(340.))
                        .flex()
                        .flex_col()
                        .rounded_lg()
                        .overflow_hidden()
                        .bg(c(t.surface))
                        .shadow_lg()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(div().h(px(60.)).bg(c(t.accent)))
                        .child(
                            div()
                                .px_4()
                                .mt(px(-40.))
                                .child(div().relative().w(px(84.)).child(ui::avatar(user.avatar_url(160), 80.)).child(
                                    div().absolute().bottom_0().right_0().child(status_dot(status, cx)),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .p_4()
                                .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(c(t.header)).child(user.display_name().to_string()))
                                .child(div().text_sm().text_color(c(t.muted)).child(format!("@{}", user.username)))
                                .when(!pronouns.is_empty(), |d| d.child(div().text_sm().text_color(c(t.muted)).child(pronouns)))
                                .when(!bio.is_empty(), |d| {
                                    d.child(div().mt_2().text_xs().font_weight(FontWeight::BOLD).text_color(c(t.muted)).child("ABOUT ME"))
                                        .child(div().text_sm().text_color(c(t.text)).child(bio))
                                })
                                .when_some(since, |d, since| {
                                    let date = since.get(..10).unwrap_or(&since).to_string();
                                    d.child(div().mt_2().text_xs().font_weight(FontWeight::BOLD).text_color(c(t.muted)).child("FRIENDS SINCE"))
                                        .child(div().text_sm().text_color(c(t.text)).child(date))
                                })
                                .when(copy_link, |d| {
                                    d.child(ui::link_button("copy-link", "Copy profile link", cx).mt_2().on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(format!("https://discord.com/users/{uid}")));
                                    }))
                                })
                                .when(data.is_none(), |d| d.child(div().text_xs().text_color(c(t.muted)).child("Loading profile…")))
                                .when(in_call && !is_me, |d| {
                                    let step = |delta: i32| {
                                        cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _: &mut Window, cx: &mut Context<Self>| this.change_volume(uid, delta, cx))
                                    };
                                    d.child(
                                        div()
                                            .mt_2()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .text_sm()
                                            .child(div().flex_1().text_color(c(t.text)).child(format!("User volume: {volume}%")))
                                            .child(ui::link_button("vol-down", "−", cx).text_lg().on_click(step(-10)))
                                            .child(ui::link_button("vol-up", "+", cx).text_lg().on_click(step(10))),
                                    )
                                })
                                .when(!is_me, |d| {
                                    d.child(ui::button("dm-user", "Message", cx).mt_3().on_click(cx.listener(move |this, _, _, cx| this.message_user(uid, cx))))
                                }),
                        ),
                )
                .into_any_element(),
        )
    }

    fn start_edit(&mut self, msg: &Message, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = Some(msg.id);
        let content = msg.content.clone();
        self.composer.update(cx, |c, cx| c.set_text(content, cx));
        window.focus(&self.composer.read(cx).focus_handle(cx));
        cx.notify();
    }

    fn toggle_reaction(&mut self, ch: Snowflake, msg: Snowflake, emoji: dc_core::Emoji, me: bool) {
        let rest = self.client.rest.clone();
        runtime::handle().spawn(async move {
            let _ = rest.react(ch, msg, &emoji, !me).await;
        });
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let plugins = self.plugins.clone();
        let client = self.client.clone();
        let view = cx.new(|cx| SettingsView::new(client, plugins, window, cx));
        self._subs.push(cx.subscribe(&view, |this, _, ev: &crate::settings_view::Event, cx| match ev {
            crate::settings_view::Event::Close => {
                this.settings = None;
                if let Some(h) = this.voice.as_ref().and_then(|v| v.handle.as_ref()) {
                    apply_voice_settings(h, &crate::config::Settings::load());
                }
                cx.notify();
            }
            crate::settings_view::Event::LogOut => {
                dc_core::auth::forget_token();
                this.client.gateway.close();
                cx.emit(LoggedOut);
            }
        }));
        self.settings = Some(view);
        cx.notify();
    }

    // ── Voice ───────────────────────────────────────────────────────────────

    fn join_voice(&mut self, guild: Option<Snowflake>, channel: Snowflake, cx: &mut Context<Self>) {
        if self.voice.as_ref().is_some_and(|v| v.channel == channel) {
            return;
        }
        self.leave_voice(cx);
        self.voice = Some(Voice { guild, channel, session_id: None, handle: None, camera_on: false, tiles: Default::default(), _frames: None });
        self.client.gateway.voice_state(guild.map(|g| g.to_string()), Some(channel.to_string()), self.self_mute, self.self_deaf);
        // Redraw a few times a second for speaking indicators.
        // Redraw only when who's speaking changes (keeps idle calls nearly free).
        self._voice_ticker = Some(cx.spawn(async move |this, cx| {
            let mut last: Vec<u64> = Vec::new();
            loop {
                cx.background_executor().timer(Duration::from_millis(120)).await;
                let ok = this.update(cx, |this, cx| {
                    let mut now: Vec<u64> = this.voice.as_ref().and_then(|v| v.handle.as_ref()).map(|h| h.speaking()).unwrap_or_default();
                    now.sort_unstable();
                    if now != last {
                        last = now;
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    return;
                }
            }
        }));
        cx.notify();
    }

    fn call_dm(&mut self, channel: Snowflake, cx: &mut Context<Self>) {
        self.join_voice(None, channel, cx);
        let rest = self.client.rest.clone();
        runtime::handle().spawn(async move {
            let _ = rest.ring(channel).await;
        });
    }

    fn leave_voice(&mut self, cx: &mut Context<Self>) {
        self.stop_go_live(cx);
        self.stop_watching(cx);
        if let Some(v) = self.voice.take() {
            if let Some(h) = v.handle {
                h.disconnect();
            }
            self.client.gateway.voice_state(v.guild.map(|g| g.to_string()), None, self.self_mute, self.self_deaf);
        }
        self._voice_ticker = None;
        cx.notify();
    }

    fn set_mute(&mut self, mute: bool, cx: &mut Context<Self>) {
        self.self_mute = mute;
        if !mute {
            self.self_deaf = false;
        }
        self.push_voice_flags(cx);
    }

    fn set_deaf(&mut self, deaf: bool, cx: &mut Context<Self>) {
        self.self_deaf = deaf;
        self.push_voice_flags(cx);
    }

    fn push_voice_flags(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &self.voice {
            if let Some(h) = &v.handle {
                h.set_mute(self.self_mute);
                h.set_deaf(self.self_deaf);
            }
            self.client.gateway.send(dc_core::gateway::GatewayCommand::VoiceState {
                guild_id: v.guild.map(|g| g.to_string()),
                channel_id: Some(v.channel.to_string()),
                self_mute: self.self_mute,
                self_deaf: self.self_deaf,
                self_video: v.camera_on,
            });
        }
        cx.notify();
    }

    pub fn hotkey(&mut self, key: crate::desktop::Hotkey, cx: &mut Context<Self>) {
        match key {
            crate::desktop::Hotkey::ToggleMute => {
                let m = !self.self_mute;
                self.set_mute(m, cx);
            }
            crate::desktop::Hotkey::ToggleDeafen => {
                let d = !self.self_deaf;
                self.set_deaf(d, cx);
            }
        }
    }

    fn toggle_camera(&mut self, cx: &mut Context<Self>) {
        let index = crate::config::Settings::load().camera;
        let me = self.client.store.read().me.as_ref().map(|u| u.id.0);
        if let Some(v) = self.voice.as_mut() {
            v.camera_on = !v.camera_on;
            if let Some(h) = &v.handle {
                h.set_camera(v.camera_on.then_some(index));
            }
            if !v.camera_on {
                if let Some(old) = me.and_then(|m| v.tiles.remove(&m)) {
                    cx.drop_image(old, None);
                }
            }
        }
        self.push_voice_flags(cx);
    }

    /// The call grid: everyone in the voice channel, with camera video when on.
    fn render_call(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let v = self.voice.as_ref()?;
        if self.channel != Some(v.channel) {
            return None;
        }
        let s = self.client.store.read();
        let name = s.channels.get(&v.channel).and_then(|c| c.name.clone()).unwrap_or_else(|| "Call".into());
        let speaking: Vec<u64> = v.handle.as_ref().map(|h| h.speaking()).unwrap_or_default();
        let mut people: Vec<(u64, String, String)> = s
            .voice_members(v.channel)
            .into_iter()
            .map(|vs| {
                let u = s.users.get(&vs.user_id);
                (vs.user_id.0, u.map(|u| u.display_name().to_string()).unwrap_or_default(), u.map(|u| u.avatar_url(128)).unwrap_or_default())
            })
            .collect();
        people.sort_by(|a, b| a.1.cmp(&b.1));
        drop(s);
        let tiles = people.into_iter().map(|(uid, name, avatar)| {
            let talking = speaking.contains(&uid);
            div()
                .w(px(320.))
                .h(px(180.))
                .relative()
                .rounded_lg()
                .overflow_hidden()
                .bg(c(t.rail))
                .border_2()
                .border_color(if talking { c(t.success) } else { c(t.border) })
                .flex()
                .items_center()
                .justify_center()
                .child(match v.tiles.get(&uid) {
                    Some(frame) => img(frame.clone()).size_full().object_fit(gpui::ObjectFit::Cover).into_any_element(),
                    None => ui::avatar(avatar, 72.).into_any_element(),
                })
                .child(div().absolute().bottom(px(6.)).left(px(8.)).px_2().rounded_md().bg(ca(dc_themes::Color(0x000000), 0.6)).text_sm().text_color(gpui::white()).child(name))
        });
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .bg(gpui::black())
                .child(
                    div()
                        .h(px(48.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .px_4()
                        .bg(c(t.chat))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c(t.header))
.child(div().flex().items_center().gap_2().child(icons::icon(Icon::volume, 20., c(t.muted))).child(name)),
                )
                .child(div().id("call-grid").flex_1().overflow_y_scroll().p_4().flex().flex_wrap().gap_3().justify_center().content_center().children(tiles))
                .into_any_element(),
        )
    }

    fn on_voice_dispatch(&mut self, name: &str, d: &serde_json::Value, cx: &mut Context<Self>) {
        let me = self.client.store.read().me.as_ref().map(|u| u.id);
        let Some(me) = me else { return };
        let Some(v) = self.voice.as_mut() else { return };
        if name == "VOICE_STATE_UPDATE" {
            if d["user_id"].as_str() != Some(&me.to_string()) {
                return;
            }
            if d["channel_id"].is_null() {
                // Moved out or disconnected elsewhere.
                if let Some(h) = v.handle.take() {
                    h.disconnect();
                }
                self.voice = None;
                self._voice_ticker = None;
                cx.notify();
                return;
            }
            v.session_id = d["session_id"].as_str().map(String::from);
            if let Some(key) = self.pending_watch.take() {
                self.watch_stream(key, cx);
            }
            return;
        }
        // VOICE_SERVER_UPDATE
        let (Some(token), Some(endpoint)) = (d["token"].as_str(), d["endpoint"].as_str()) else { return };
        let Some(session_id) = v.session_id.clone() else { return };
        let server_id = d["guild_id"].as_str().or_else(|| d["channel_id"].as_str()).unwrap_or_default().to_string();
        let server = dc_voice::VoiceServer {
            server_id,
            user_id: me.to_string(),
            session_id,
            token: token.to_string(),
            endpoint: endpoint.to_string(),
        };
        if let Some(old) = v.handle.take() {
            old.disconnect();
        }
        let settings = crate::config::Settings::load();
        let devices = dc_voice::audio::Devices { input: settings.input_device.clone(), output: settings.output_device.clone() };
        let _g = runtime::handle().enter();
        let (vtx, mut vrx) = tokio::sync::mpsc::unbounded_channel::<(u64, dc_voice::screen::VideoFrame)>();
        v._frames = Some(cx.spawn(async move |this, cx| {
            while let Some((user, f)) = vrx.recv().await {
                let Some(buf) = image::RgbaImage::from_raw(f.width, f.height, f.bgra) else { continue };
                let img = Arc::new(gpui::RenderImage::new(smallvec::smallvec![image::Frame::new(buf)]));
                let ok = this.update(cx, |this, cx| {
                    if let Some(v) = this.voice.as_mut() {
                        if let Some(old) = v.tiles.insert(user, img) {
                            cx.drop_image(old, None);
                        }
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    return;
                }
            }
        }));
        let h = dc_voice::connect(server, v.channel.0, devices, self.self_mute, self.self_deaf, dc_voice::Media::Call { video: Some(vtx) });
        apply_voice_settings(&h, &settings);
        v.handle = Some(h);
        cx.notify();
    }

    // ── Go Live ─────────────────────────────────────────────────────────────

    fn stream_key(&self, user: Snowflake) -> Option<String> {
        let v = self.voice.as_ref()?;
        Some(match v.guild {
            Some(g) => format!("guild:{g}:{}:{user}", v.channel),
            None => format!("call:{}:{user}", v.channel),
        })
    }

    fn open_picker(&mut self, cx: &mut Context<Self>) {
        let sources = dc_voice::screen::sources();
        self.picker = Some(sources);
        cx.notify();
    }

    fn start_go_live(&mut self, source: dc_voice::screen::Source, cx: &mut Context<Self>) {
        self.picker = None;
        let me = self.client.store.read().me.as_ref().map(|u| u.id);
        let (Some(me), Some(v)) = (me, self.voice.as_ref()) else { return };
        let Some(key) = self.stream_key(me) else { return };
        let config = dc_voice::screen::StreamConfig::preset(self.stream_quality);
        let (kind, guild) = match v.guild {
            Some(g) => ("guild", Some(g.to_string())),
            None => ("call", None),
        };
        self.client.gateway.send(dc_core::gateway::GatewayCommand::Raw(serde_json::json!({
            "op": dc_core::gateway::op::STREAM_CREATE,
            "d": { "type": kind, "guild_id": guild, "channel_id": v.channel.to_string(), "preferred_region": null }
        })));
        self.going_live = Some(StreamConn { key, rtc_server_id: None, handle: None, send: Some((source, config)), frame: None, _frames: None });
        cx.notify();
    }

    fn stop_go_live(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.going_live.take() {
            if let Some(h) = s.handle {
                h.disconnect();
            }
            self.client.gateway.send(dc_core::gateway::GatewayCommand::Raw(serde_json::json!({
                "op": dc_core::gateway::op::STREAM_DELETE, "d": { "stream_key": s.key }
            })));
        }
        cx.notify();
    }

    fn watch_user(&mut self, guild: Option<Snowflake>, channel: Snowflake, user: Snowflake, cx: &mut Context<Self>) {
        let in_channel = self.voice.as_ref().is_some_and(|v| v.channel == channel && v.session_id.is_some());
        if !in_channel {
            self.join_voice(guild, channel, cx);
        }
        let key = match guild {
            Some(g) => format!("guild:{g}:{channel}:{user}"),
            None => format!("call:{channel}:{user}"),
        };
        if in_channel {
            self.watch_stream(key, cx);
        } else {
            self.pending_watch = Some(key);
        }
    }

    fn watch_stream(&mut self, key: String, cx: &mut Context<Self>) {
        self.stop_watching(cx);
        self.client.gateway.send(dc_core::gateway::GatewayCommand::Raw(serde_json::json!({
            "op": dc_core::gateway::op::STREAM_WATCH, "d": { "stream_key": key }
        })));
        self.watching = Some(StreamConn { key, rtc_server_id: None, handle: None, send: None, frame: None, _frames: None });
        cx.notify();
    }

    fn stop_watching(&mut self, cx: &mut Context<Self>) {
        if let Some(s) = self.watching.take() {
            if let Some(h) = s.handle {
                h.disconnect();
            }
            if let Some(img) = s.frame {
                cx.drop_image(img, None);
            }
            self.client.gateway.send(dc_core::gateway::GatewayCommand::Raw(serde_json::json!({
                "op": dc_core::gateway::op::STREAM_DELETE, "d": { "stream_key": s.key }
            })));
        }
        cx.notify();
    }

    fn on_stream_dispatch(&mut self, name: &str, d: &serde_json::Value, cx: &mut Context<Self>) {
        let Some(key) = d["stream_key"].as_str() else { return };
        let mine = self.going_live.as_ref().is_some_and(|s| s.key == key);
        let watching = self.watching.as_ref().is_some_and(|s| s.key == key);
        if !mine && !watching {
            return;
        }
        match name {
            "STREAM_CREATE" => {
                let id = d["rtc_server_id"].as_str().map(String::from);
                if let Some(s) = if mine { self.going_live.as_mut() } else { self.watching.as_mut() } {
                    s.rtc_server_id = id;
                }
            }
            "STREAM_SERVER_UPDATE" => {
                let me = self.client.store.read().me.as_ref().map(|u| u.id);
                let session = self.voice.as_ref().and_then(|v| v.session_id.clone());
                let channel = self.voice.as_ref().map(|v| v.channel.0).unwrap_or(0);
                let (Some(me), Some(session), Some(token), Some(endpoint)) =
                    (me, session, d["token"].as_str(), d["endpoint"].as_str())
                else {
                    return;
                };
                let settings = crate::config::Settings::load();
                let devices = dc_voice::audio::Devices { input: settings.input_device, output: settings.output_device };
                let slot = if mine { self.going_live.as_mut() } else { self.watching.as_mut() };
                let Some(s) = slot else { return };
                let Some(server_id) = s.rtc_server_id.clone() else { return };
                let server = dc_voice::VoiceServer {
                    server_id,
                    user_id: me.to_string(),
                    session_id: session,
                    token: token.to_string(),
                    endpoint: endpoint.to_string(),
                };
                let media = match s.send.clone() {
                    Some((source, config)) => dc_voice::Media::GoLive { source, config },
                    None => {
                        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u64, dc_voice::screen::VideoFrame)>();
                        s._frames = Some(cx.spawn(async move |this, cx| {
                            while let Some((_, mut f)) = rx.recv().await {
                                // Only show the newest frame if we fell behind.
                                while let Ok((_, newer)) = rx.try_recv() {
                                    f = newer;
                                }
                                let Some(buf) = image::RgbaImage::from_raw(f.width, f.height, f.bgra) else { continue };
                                let img = Arc::new(gpui::RenderImage::new(smallvec::smallvec![image::Frame::new(buf)]));
                                let ok = this.update(cx, |this, cx| {
                                    if let Some(w) = this.watching.as_mut() {
                                        if let Some(old) = w.frame.replace(img) {
                                            cx.drop_image(old, None);
                                        }
                                        cx.notify();
                                    }
                                });
                                if ok.is_err() {
                                    return;
                                }
                            }
                        }));
                        dc_voice::Media::Watch { frames: tx }
                    }
                };
                if let Some(old) = s.handle.take() {
                    old.disconnect();
                }
                let _g = runtime::handle().enter();
                s.handle = Some(dc_voice::connect(server, channel, devices, false, false, media));
            }
            "STREAM_DELETE" => {
                if mine {
                    if let Some(s) = self.going_live.take() {
                        if let Some(h) = s.handle {
                            h.disconnect();
                        }
                    }
                } else if let Some(s) = self.watching.take() {
                    if let Some(h) = s.handle {
                        h.disconnect();
                    }
                    if let Some(img) = s.frame {
                        cx.drop_image(img, None);
                    }
                }
            }
            _ => {}
        }
        cx.notify();
    }

    fn render_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let sources = self.picker.clone()?;
        let qualities = ["720p30", "720p60", "1080p30", "1080p60"];
        Some(
            div()
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(ca(dc_themes::Color(0x000000), 0.6))
                .child(
                    div()
                        .w(px(560.))
                        .max_h(px(560.))
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_6()
                        .rounded_lg()
                        .bg(c(t.chat))
                        .shadow_lg()
                        .child(div().text_xl().font_weight(FontWeight::BOLD).text_color(c(t.header)).child("Go Live"))
                        .child(
                            div().flex().gap_2().children(qualities.into_iter().map(|q| {
                                let sel = self.stream_quality == q;
                                div()
                                    .id(q)
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(if sel { c(t.accent) } else { c(t.surface) })
                                    .text_color(if sel { c(t.on_accent) } else { c(t.text) })
                                    .child(q)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.stream_quality = q;
                                        cx.notify();
                                    }))
                            })),
                        )
                        .child(if sources.is_empty() {
                            div().text_color(c(t.muted)).child("Nothing to share was found. Screen sharing needs Windows 10 or later.").into_any_element()
                        } else {
                            div()
                                .id("sources")
                                .flex()
                                .flex_col()
                                .gap_1()
                                .overflow_y_scroll()
                                .max_h(px(360.))
                                .children(sources.into_iter().enumerate().map(|(i, src)| {
                                    let label = format!("{} {}", if src.is_window { "🗔" } else { "🖥" }, src.name);
                                    div()
                                        .id(("src", i))
                                        .px_3()
                                        .py_2()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .bg(c(t.surface))
                                        .hover(|d| d.bg(c(t.hover)))
                                        .text_color(c(t.text))
                                        .truncate()
                                        .child(label)
                                        .on_click(cx.listener(move |this, _, _, cx| this.start_go_live(src.clone(), cx)))
                                }))
                                .into_any_element()
                        })
                        .child(ui::link_button("cancel-live", "Cancel", cx).on_click(cx.listener(|this, _, _, cx| {
                            this.picker = None;
                            cx.notify();
                        }))),
                )
                .into_any_element(),
        )
    }

    fn render_stream_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let w = self.watching.as_ref()?;
        let who = w.key.rsplit(':').next().and_then(|u| u.parse().ok()).map(Snowflake);
        let name = who
            .and_then(|u| self.client.store.read().users.get(&u).map(|u| u.display_name().to_string()))
            .unwrap_or_else(|| "Stream".into());
        let status = match w.handle.as_ref().map(|h| h.status()) {
            Some(dc_voice::Status::Disconnected(r)) => Some(r),
            _ if w.frame.is_none() => Some("Waiting for video…".into()),
            _ => None,
        };
        Some(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .bg(gpui::black())
                .child(
                    div()
                        .h(px(48.))
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_4()
                        .bg(c(t.chat))
                        .child(live_badge(cx))
                        .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(name))
                        .child(ui::button("stop-watching", "Stop Watching", cx).on_click(cx.listener(|this, _, _, cx| this.stop_watching(cx)))),
                )
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .children(w.frame.clone().map(|f| img(f).size_full().object_fit(gpui::ObjectFit::Contain)))
                        .children(status.map(|s| div().text_color(gpui::white()).child(s))),
                )
                .into_any_element(),
        )
    }

    fn render_voice_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = tokens(cx);
        let v = self.voice.as_ref()?;
        let s = self.client.store.read();
        let chan = s.channels.get(&v.channel);
        let place = match (chan.and_then(|c| c.name.clone()), v.guild.and_then(|g| s.guilds.get(&g))) {
            (Some(n), Some(g)) => format!("{n} / {}", g.name),
            (Some(n), None) => n,
            (None, _) => "Call".into(),
        };
        drop(s);
        let (label, color) = match v.handle.as_ref().map(|h| h.status()) {
            Some(dc_voice::Status::Connected) => ("Voice Connected", t.success),
            Some(dc_voice::Status::Disconnected(_)) => ("Voice Disconnected", t.danger),
            _ => ("Connecting…", t.warning),
        };
        let extra = v.handle.as_ref().and_then(|h| {
            let mut parts = vec![];
            if self.plugins.is_enabled("CallTimer") && h.status() == dc_voice::Status::Connected {
                let secs = h.connected_for().as_secs();
                parts.push(format!("{:02}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60));
            }
            if let Some(code) = h.privacy_code() {
                parts.push(format!("🔒 {code}"));
            }
            if let dc_voice::Status::Disconnected(r) = h.status() {
                parts.push(r);
            }
            (!parts.is_empty()).then(|| parts.join(" · "))
        });
        let pill = |id: &'static str, icon: Icon, tip: &'static str, on: bool, cx: &App| {
            let t = tokens(cx);
            div()
                .id(id)
                .flex_1()
                .h(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_md()
                .cursor_pointer()
                .bg(if on { ca(t.success, 0.25) } else { c(t.surface).into() })
                .hover(move |d| d.bg(c(t.hover)))
                .child(icons::icon(icon, 18., c(if on { t.success } else { t.header })))
                .tooltip(ui::tooltip(tip))
        };
        let live = self.going_live.is_some();
        let cam = v.camera_on;
        let ns = crate::config::Settings::load().noise_suppression;
        let channel = v.channel;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .px_2()
                .pt_2()
                .pb_2()
                .border_b_1()
                .border_color(c(t.border))
                .bg(c(t.rail.mix(t.sidebar, 0.5)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(icons::icon(Icon::volume, 18., c(color)))
                        .child(
                            div()
                                .id("voice-where")
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .cursor_pointer()
                                .child(div().text_sm().font_weight(FontWeight::BOLD).text_color(c(color)).child(label))
                                .child(div().text_xs().text_color(c(t.muted)).truncate().hover(|d| d.underline()).child(place))
                                .when_some(extra, |d, e| d.child(div().text_xs().text_color(c(t.muted)).truncate().child(e)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.channel = Some(channel);
                                    cx.notify();
                                })),
                        )
                        .child(
                            ui::icon_button("leave-voice", Icon::phone_off, "Disconnect", Some(t.danger), cx)
                                .on_click(cx.listener(|this, _, _, cx| this.leave_voice(cx))),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(pill("camera", if cam { Icon::video } else { Icon::video_off }, if cam { "Turn Off Camera" } else { "Turn On Camera" }, cam, cx).on_click(cx.listener(|this, _, _, cx| this.toggle_camera(cx))))
                        .child(pill("go-live", Icon::monitor_up, if live { "Stop Streaming" } else { "Share Your Screen" }, live, cx).on_click(cx.listener(move |this, _, _, cx| {
                            if live {
                                this.stop_go_live(cx)
                            } else {
                                this.open_picker(cx)
                            }
                        })))
                        .child(pill("noise", Icon::mic, if ns { "Noise Suppression: On" } else { "Noise Suppression: Off" }, ns, cx).on_click(cx.listener(|this, _, _, cx| {
                            let mut st = crate::config::Settings::load();
                            st.noise_suppression = !st.noise_suppression;
                            st.save();
                            if let Some(h) = this.voice.as_ref().and_then(|v| v.handle.as_ref()) {
                                h.set_noise_suppression(st.noise_suppression);
                            }
                            cx.notify();
                        })))
                        .child(pill("call-view", Icon::users, "Open Call", false, cx).on_click(cx.listener(move |this, _, _, cx| {
                            this.channel = Some(channel);
                            cx.notify();
                        }))),
                )
                .into_any_element(),
        )
    }

    // ── Rendering ───────────────────────────────────────────────────────────

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let s = self.client.store.read();
        let home_selected = self.guild.is_none();
        let dm_mentions: u32 = s.dms().iter().filter_map(|c| s.mentions.get(&c.id)).sum();
        let guild_button = |g: &dc_core::Guild, cx: &mut Context<Self>| -> AnyElement {
            let id = g.id;
            let selected = self.guild == Some(id);
            let muted = s.muted_guilds.contains(&id);
            let unread = !muted && s.guild_channels(id).iter().any(|c| s.is_unread(c) && !s.is_muted(c));
            let mentions: u32 = s.channels.values().filter(|c| c.guild_id == Some(id)).filter_map(|c| s.mentions.get(&c.id)).sum();
            let icon: AnyElement = match g.icon_url(96) {
                // Images aren't clipped by their parent's corners, so round them directly.
                Some(url) => img(url).size(px(48.)).rounded(px(if selected { 16. } else { 24. })).into_any_element(),
                None => div().text_color(c(t.text)).text_sm().font_weight(FontWeight::SEMIBOLD).child(ui::initials(&g.name)).into_any_element(),
            };
            rail_item(("guild", id.0), icon, selected, unread, mentions, cx)
                .tooltip(ui::tooltip(g.name.clone()))
                .on_click(cx.listener(move |this, _, _, cx| this.select_guild(Some(id), cx)))
                .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    let items = this.guild_menu(id);
                    this.open_menu(ev.position, items, cx);
                }))
                .into_any_element()
        };
        let mut guilds: Vec<AnyElement> = Vec::new();
        let mut placed: HashSet<Snowflake> = HashSet::new();
        for f in &s.folders {
            let members: Vec<&dc_core::Guild> = f.guilds.iter().filter_map(|g| s.guilds.get(g)).collect();
            placed.extend(members.iter().map(|g| g.id));
            match f.id {
                Some(fid) if members.len() > 1 => {
                    let open = self.open_folders.contains(&fid);
                    let color = f.color.map(dc_themes::Color).unwrap_or(t.accent);
                    let mentions: u32 = members
                        .iter()
                        .flat_map(|g| s.channels.values().filter(move |c| c.guild_id == Some(g.id)))
                        .filter_map(|c| s.mentions.get(&c.id))
                        .sum();
                    let preview = div()
                        .size(px(48.))
                        .rounded(px(16.))
                        .bg(ca(color, 0.35))
                        .p(px(5.))
                        .flex()
                        .flex_wrap()
                        .content_start()
                        .gap(px(2.))
                        .children(members.iter().take(4).map(|g| -> AnyElement {
                            match g.icon_url(32) {
                                Some(u) => img(u).size(px(18.)).rounded_full().into_any_element(),
                                None => div().size(px(18.)).rounded_full().bg(c(t.surface)).into_any_element(),
                            }
                        }));
                    let face: AnyElement = if open {
                        icons::icon(Icon::folder, 22., c(color)).into_any_element()
                    } else {
                        preview.into_any_element()
                    };
                    let name = f.name.clone().unwrap_or_else(|| members.iter().take(3).map(|g| g.name.clone()).collect::<Vec<_>>().join(", "));
                    let mut col = div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .w_full()
                        .when(open, |d| d.mx_3().w(px(56.)).py_1().bg(ca(color, 0.18)).rounded(px(16.)))
                        .child(
                            rail_item(("folder", fid as u64), face, false, false, if open { 0 } else { mentions }, cx)
                                .tooltip(ui::tooltip(name))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.open_folders.remove(&fid) {
                                        this.open_folders.insert(fid);
                                    }
                                    cx.notify();
                                })),
                        );
                    if open {
                        for g in &members {
                            col = col.child(guild_button(g, cx));
                        }
                    }
                    guilds.push(col.into_any_element());
                }
                _ => {
                    for g in members {
                        guilds.push(guild_button(g, cx));
                    }
                }
            }
        }
        for id in &s.guild_order {
            if placed.contains(id) {
                continue;
            }
            if let Some(g) = s.guilds.get(id) {
                guilds.push(guild_button(g, cx));
            }
        }
        let home_icon = icons::icon(Icon::message, 24., c(if home_selected { t.on_accent } else { t.header })).into_any_element();
        div()
            .id("rail")
            .w(px(72.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .py_3()
            .bg(c(t.rail))
            .overflow_y_scroll()
            .child(
                rail_item("home", home_icon, home_selected, false, dm_mentions, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.select_guild(None, cx))),
            )
            .when(self.plugins.is_enabled("ServerListIndicators"), |d| {
                let online = s
                    .relationships
                    .iter()
                    .filter(|(id, k)| **k == 1 && s.presence.get(id).is_some_and(|p| !matches!(p, dc_core::Status::Offline | dc_core::Status::Invisible)))
                    .count();
                d.child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(c(t.muted)).child(format!("{online} online")))
            })
            .when(self.plugins.is_enabled("ReadAllNotificationsButton"), |d| {
                d.child(
                    div()
                        .id("read-all")
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .cursor_pointer()
                        .text_xs()
                        .text_color(c(t.muted))
                        .hover(|d| d.bg(c(t.hover)))
                        .child("Read all")
                        .on_click(cx.listener(|this, _, _, cx| this.mark_all_read(cx))),
                )
            })
            .child(div().w(px(32.)).h(px(2.)).rounded_full().bg(c(t.border)))
            .children(guilds)
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let s = self.client.store.read();
        let title: SharedString = match self.guild.and_then(|g| s.guilds.get(&g)) {
            Some(g) => g.name.clone().into(),
            None => "Direct Messages".into(),
        };
        let show_hidden = self.plugins.is_enabled("ShowHiddenChannels");
        let hide_muted = crate::config::Settings::with(|s| s.hide_muted_channels);
        let typing_dots_on = self.plugins.is_enabled("TypingIndicator");
        let animate_dots = !self.plugins.is_enabled("NoTypingAnimation");
        let rows: Vec<AnyElement> = match self.guild {
            Some(g) => {
                let all = s.guild_channels(g);
                // Hide what we can't see (or grey it out with ShowHiddenChannels),
                // and categories left empty.
                let visible: Vec<_> = all
                    .iter()
                    .copied()
                    .filter(|c| c.kind == ChannelKind::Category || show_hidden || s.can_view(c))
                    .collect();
                let visible: Vec<_> = visible
                    .iter()
                    .copied()
                    .filter(|c| c.kind != ChannelKind::Category || visible.iter().any(|x| x.parent_id == Some(c.id)))
                    .collect();
                visible
                .into_iter()
                .map(|ch| {
                    let locked = !s.can_view(ch);
                    let id = ch.id;
                    let name = ch.name.clone().unwrap_or_default();
                    match ch.kind {
                        ChannelKind::Category => div()
                            .pt_4()
                            .pb_1()
                            .px_2()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(c(t.muted))
                            .child(icons::icon(Icon::chevron_down, 12., c(t.muted)))
                            .child(name.to_uppercase())
                            .into_any_element(),
                        k if k.is_voice() => {
                            let guild = ch.guild_id;
                            let speaking: Vec<u64> = self.voice.as_ref().and_then(|v| v.handle.as_ref()).map(|h| h.speaking()).unwrap_or_default();
                            let members: Vec<AnyElement> = s
                                .voice_members(id)
                                .into_iter()
                                .map(|v| {
                                    let user = s.users.get(&v.user_id);
                                    let uname = user.map(|u| u.display_name().to_string()).unwrap_or_default();
                                    let url = user.map(|u| u.avatar_url(32)).unwrap_or_default();
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .pl_8()
                                        .py(px(2.))
                                        .text_sm()
                                        .text_color(c(t.muted))
                                        .child(
                                            div()
                                                .rounded_full()
                                                .border_2()
                                                .border_color(if speaking.contains(&v.user_id.0) { c(t.success) } else { gpui::transparent_black().into() })
                                                .child(ui::avatar(url, 20.)),
                                        )
                                        .child(uname)
                                        .when(v.self_mute || v.mute, |d| d.child("🔇"))
                                        .when(v.self_stream, |d| {
                                            let user = v.user_id;
                                            d.child(
                                                div()
                                                    .id(("watch", user.0))
                                                    .cursor_pointer()
                                                    .child(live_badge(cx))
                                                    .on_click(cx.listener(move |this, _, _, cx| this.watch_user(guild, id, user, cx))),
                                            )
                                        })
                                        .into_any_element()
                                })
                                .collect();
                            let in_it = self.voice.as_ref().is_some_and(|v| v.channel == id);
                            div()
                                .child(
                                    channel_row_icon(("vc", id.0), Some(Icon::volume), name.clone(), in_it, false, 0, cx)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.join_voice(guild, id, cx);
                                            this.channel = Some(id);
                                            cx.notify();
                                        })),
                                )
                                .children(members)
                                .into_any_element()
                        }
                        _ if locked => channel_row_icon(("ch", id.0), Some(Icon::lock), name.clone(), false, false, 0, cx).opacity(0.5).into_any_element(),
                        kind => {
                            let selected = self.channel == Some(id);
                            let muted = s.is_muted(ch);
                            let unread = s.is_unread(ch) && !muted;
                            let mentions = s.mentions.get(&id).copied().unwrap_or(0);
                            if muted && !selected && mentions == 0 && hide_muted {
                                return div().into_any_element();
                            }
                            let someone_typing = typing_dots_on && {
                                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                                let me = s.me.as_ref().map(|m| m.id);
                                s.typing.get(&id).is_some_and(|v| v.iter().any(|(u, ts)| now.saturating_sub(*ts) < 10 && Some(*u) != me))
                            };
                            let icon = match kind {
                                ChannelKind::Forum | ChannelKind::Media => Icon::forum,
                                ChannelKind::Announcement => Icon::megaphone,
                                _ => Icon::hash,
                            };
                            // Active threads under text channels (forum posts open in the forum view).
                            let threads: Vec<AnyElement> = if kind == ChannelKind::Forum || kind == ChannelKind::Media {
                                vec![]
                            } else {
                                s.threads_of(id)
                                    .into_iter()
                                    .take(5)
                                    .map(|th| {
                                        let tid = th.id;
                                        let tsel = self.channel == Some(tid);
                                        channel_row_icon(("th", tid.0), Some(Icon::thread), th.name.clone().unwrap_or_default(), tsel, s.is_unread(th), 0, cx)
                                            .pl_6()
                                            .text_sm()
                                            .on_click(cx.listener(move |this, _, _, cx| this.select_channel(tid, cx)))
                                            .into_any_element()
                                    })
                                    .collect()
                            };
                            div()
                                .child(
                                    channel_row_icon(("ch", id.0), Some(icon), name.clone(), selected, unread, mentions, cx)
                                        .when(someone_typing, |d| d.child(typing_dots(SharedString::from(format!("ct-{}", id.0)), animate_dots, cx)))
                                        .when(muted && !selected, |d| d.opacity(0.5))
                                        .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                            let items = this.channel_menu(id);
                                            this.open_menu(ev.position, items, cx);
                                        }))
                                        .on_click(cx.listener(move |this, _, _, cx| this.select_channel(id, cx))),
                                )
                                .children(threads)
                                .into_any_element()
                        }
                    }
                })
                .collect()
            }
            None => {
                let pin_dms = self.plugins.is_enabled("PinDMs");
                let pinned: Vec<String> = if pin_dms { crate::config::Settings::load().pinned_dms } else { vec![] };
                let mut dms = s.dms();
                dms.sort_by_key(|c| !pinned.contains(&c.id.to_string()));
                dms
                .into_iter()
                .map(|ch| {
                    let is_pinned = pinned.contains(&ch.id.to_string());
                    let id = ch.id;
                    let users: Vec<_> = ch.recipient_ids.iter().filter_map(|u| s.users.get(u)).collect();
                    let name = ch.name.clone().unwrap_or_else(|| users.iter().map(|u| u.display_name()).collect::<Vec<_>>().join(", "));
                    let avatar = users.first().map(|u| u.avatar_url(64)).unwrap_or_default();
                    let selected = self.channel == Some(id);
                    let mentions = s.mentions.get(&id).copied().unwrap_or(0);
                    div()
                        .id(("dm", id.0))
                        .flex()
                        .items_center()
                        .gap_3()
                        .px_2()
                        .py_1()
                        .mx_2()
                        .rounded_md()
                        .cursor_pointer()
                        .when(selected, |d| d.bg(c(t.selected)))
                        .hover(|d| d.bg(c(t.hover)))
                        .child({
                            let st = (ch.recipient_ids.len() == 1).then(|| s.presence.get(&ch.recipient_ids[0]).copied()).flatten();
                            div().relative().child(ui::avatar(avatar, 32.)).children(st.map(|st| div().absolute().bottom(px(-2.)).right(px(-2.)).child(status_dot(st, cx))))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().text_color(if selected || mentions > 0 { c(t.header) } else { c(t.muted) }).child(name))
                                .children(
                                    (ch.recipient_ids.len() == 1)
                                        .then(|| s.activity.get(&ch.recipient_ids[0]).cloned())
                                        .flatten()
                                        .map(|a| div().truncate().text_xs().text_color(c(t.muted)).child(a)),
                                ),
                        )
                        .when(mentions > 0, |d| d.child(mention_pill(mentions, cx)))
                        .when(pin_dms, |d| {
                            d.child(
                                div()
                                    .id(("pin-dm", id.0))
                                    .text_xs()
                                    .when(!is_pinned, |d| d.invisible().group_hover("dm-row", |s| s.visible()))
                                    .child("📌")
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        let mut st = crate::config::Settings::load();
                                        let key = id.to_string();
                                        if let Some(i) = st.pinned_dms.iter().position(|x| *x == key) {
                                            st.pinned_dms.remove(i);
                                        } else {
                                            st.pinned_dms.push(key);
                                        }
                                        st.save();
                                        cx.stop_propagation();
                                        cx.notify();
                                    })),
                            )
                        })
                        .group("dm-row")
                        .on_click(cx.listener(move |this, _, _, cx| this.select_channel(id, cx)))
                        .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                            let items = this.channel_menu(id);
                            this.open_menu(ev.position, items, cx);
                        }))
                        .into_any_element()
                })
                .collect()
            }
        };
        let me = s.me.clone();
        drop(s);
        div()
            .w(px(240.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(c(t.sidebar))
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_4()
                    .border_b_1()
                    .border_color(c(t.border))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c(t.header))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(div().truncate().child(title))
                            .when(self.guild.is_some(), |d| d.child(icons::icon(Icon::chevron_down, 16., c(t.header)))),
                    )
                    .when_some(self.guild, |d, g| {
                        let muted = self.client.store.read().muted_guilds.contains(&g);
                        d.child(
                            ui::icon_button("mute-guild", if muted { Icon::bell_off } else { Icon::bell }, if muted { "Unmute Server" } else { "Mute Server" }, muted.then_some(t.danger), cx)
                                .on_click(cx.listener(move |this, _, _, _| this.toggle_mute(g, None))),
                        )
                    }),
            )
            .child(
                div()
                    .id("channels")
                    .flex_1()
                    .overflow_y_scroll()
                    .py_2()
                    .when(self.guild.is_none(), |d| {
                        d.child(
                            channel_row_icon("friends-row", Some(Icon::users), "Friends".into(), self.channel.is_none(), false, 0, cx).on_click(cx.listener(|this, _, _, cx| {
                                this.channel = None;
                                this.list.reset(0);
                                cx.notify();
                            })),
                        )
                    })
                    .children(rows),
            )
            .children(self.render_voice_panel(cx))
            .child(self.render_user_panel(me, cx))
    }

    fn render_user_panel(&self, me: Option<dc_core::User>, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let (name, avatar) = me.map(|u| (u.display_name().to_string(), u.avatar_url(64))).unwrap_or_default();
        div()
            .h(px(56.))
            .flex_none()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .bg(c(t.rail.mix(t.sidebar, 0.5)))
            .child({
                let st = crate::config::Settings::load();
                let status = match st.status.as_str() {
                    "idle" => dc_core::Status::Idle,
                    "dnd" => dc_core::Status::Dnd,
                    "invisible" => dc_core::Status::Invisible,
                    _ => dc_core::Status::Online,
                };
                div()
                    .id("me-status")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|d| d.bg(c(t.hover)))
                    .child(div().relative().child(ui::avatar(avatar, 32.)).child(div().absolute().bottom(px(-2.)).right(px(-2.)).child(status_dot(status, cx))))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().truncate().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(name))
                            .child(div().truncate().text_xs().text_color(c(t.muted)).child(if st.custom_status.is_empty() {
                                match status {
                                    dc_core::Status::Idle => "Idle".to_string(),
                                    dc_core::Status::Dnd => "Do Not Disturb".to_string(),
                                    dc_core::Status::Invisible => "Invisible".to_string(),
                                    _ => "Online".to_string(),
                                }
                            } else {
                                st.custom_status.clone()
                            })),
                    )
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                        let items = this.status_menu();
                        this.open_menu(ev.position, items, cx);
                    }))
            })
            .child(ui::icon_button("mute", if self.self_mute { Icon::mic_off } else { Icon::mic }, if self.self_mute { "Unmute" } else { "Mute" }, self.self_mute.then_some(t.danger), cx).on_click(cx.listener(|this, _, _, cx| {
                let m = !this.self_mute;
                this.set_mute(m, cx)
            })))
            .child(ui::icon_button("deaf", if self.self_deaf { Icon::headphones_off } else { Icon::headphones }, if self.self_deaf { "Undeafen" } else { "Deafen" }, self.self_deaf.then_some(t.danger), cx).on_click(cx.listener(|this, _, _, cx| {
                let d = !this.self_deaf;
                this.set_deaf(d, cx)
            })))
            .child(ui::icon_button("open-settings", Icon::settings, "User Settings", None, cx).on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx))))
    }

    fn render_message(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = tokens(cx);
        let Some(ch) = self.channel else { return div().into_any_element() };
        let (msg, grouped, blocks, reply_preview, author_name, author_color, new_day, first_unread) = {
            let s = self.client.store.read();
            let Some(list) = s.messages.get(&ch) else { return div().into_any_element() };
            let Some(m) = list.get(ix) else { return div().into_any_element() };
            let prev = ix.checked_sub(1).and_then(|i| list.get(i));
            let new_day = prev.is_none_or(|p| format::day(p.id) != format::day(m.id));
            let first_unread = self.unread_marker.is_some_and(|mk| prev.is_some_and(|p| p.id <= mk) && m.id > mk);
            let grouped = format::continues(prev, m) && !new_day && !first_unread;
            let guild = m.guild_id.or_else(|| s.channels.get(&ch).and_then(|c| c.guild_id));
            let resolver = |tok: &str| format::render_token(tok, &s, guild).map(|t| (t, tok.starts_with('@') || tok.starts_with('#')));
            let blocks = crate::markdown::parse(&m.content, &resolver);
            let reply = m.referenced_message.as_ref().map(|r| {
                let short: String = r.content.chars().take(80).collect();
                format!("↪ {} {}", r.author.display_name(), format::resolve(&short, &s, None))
            });
            let (author_name, author_color) = s.author_style(m);
            (m.clone(), grouped, blocks, reply, author_name, author_color, new_day, first_unread)
        };
        let deco = self.plugins.decorate(&msg);
        if deco.hidden {
            return div().into_any_element();
        }
        let (compact, show_embeds, inline_media, show_reactions, reveal_all, role_colors, spacing, font_size) =
            crate::config::Settings::with(|s| (s.compact, s.show_embeds, s.inline_media, s.show_reactions, s.reveal_spoilers, s.role_colors, s.message_spacing, s.chat_font_size));
        let author_color = if role_colors { author_color } else { None };
        let me = self.client.store.read().me.as_ref().map(|u| u.id);
        let mine = me == Some(msg.author.id);
        let click_actions = self.plugins.is_enabled("MessageClickActions");
        let editing = self.editing == Some(msg.id);
        let msg_for_edit = msg.clone();
        let msg_id = msg.id;

        let mut body = div().flex().flex_col().gap_1().min_w_0().flex_1();
        if !grouped {
            body = body.child(
                div()
                    .flex()
                    .items_baseline()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(author_color.map(dc_themes::Color).unwrap_or(t.header)))
                            .child(author_name),
                    )
                    .when(self.plugins.is_enabled("ShowMeYourName") && msg.author.global_name.is_some(), |d| {
                        d.child(div().text_sm().text_color(c(t.muted)).child(format!("@{}", msg.author.username)))
                    })
                    .when(msg.author.bot, |d| d.child(div().px_1().rounded_sm().bg(c(t.accent)).text_xs().text_color(c(t.on_accent)).child("APP")))
                    .child(div().text_xs().text_color(c(t.muted)).child(format::timestamp(msg.id))),
            );
        }
        if let Some(big) = crate::emoji::jumbo(&msg.content) {
            body = body.child(div().flex().flex_wrap().gap_1().children(
                big.into_iter().map(|(id, anim)| img(crate::emoji::custom_url(id, anim, 96)).size(px(48.))),
            ));
        } else if !blocks.is_empty() {
            let revealed = reveal_all || self.revealed.contains(&msg.id);
            let has_spoiler = msg.content.contains("||");
            body = body.child(
                div()
                    .id(("content", msg.id.0))
                    .child(render_blocks(msg.id, &blocks, deco.deleted, msg.edited_timestamp.is_some(), revealed, cx))
                    .when(has_spoiler && !revealed, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            this.revealed.insert(msg_id);
                            cx.notify();
                        }))
                    }),
            );
        }
        if !deco.edit_history.is_empty() {
            body = body.child(
                div()
                    .text_xs()
                    .text_color(c(t.muted))
                    .children(deco.edit_history.iter().map(|old| div().line_through().child(old.clone()))),
            );
        }
        for a in &msg.attachments {
            let is_image = a.content_type.as_deref().is_some_and(|c| c.starts_with("image/"));
            if is_image && inline_media {
                let (w, h) = fit(a.width.unwrap_or(400), a.height.unwrap_or(300), 400, 300);
                let src = a.proxy_url.clone().unwrap_or_else(|| a.url.clone());
                let full = a.url.clone();
                body = body.child(
                    div()
                        .id(("img", a.id.0))
                        .cursor_pointer()
                        .child(img(format!("{src}?width={w}&height={h}")).w(px(w as f32)).h(px(h as f32)).rounded_md())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.viewer = Some((full.clone(), false));
                            cx.notify();
                        })),
                );
            } else {
                let url = a.url.clone();
                body = body.child(
                    div()
                        .id(("att", a.id.0))
                        .flex()
                        .gap_2()
                        .p_3()
                        .w(px(400.))
                        .rounded_md()
                        .bg(c(t.surface))
                        .border_1()
                        .border_color(c(t.border))
                        .cursor_pointer()
                        .child(div().text_color(c(t.link)).truncate().child(a.filename.clone()))
                        .child(div().text_xs().text_color(c(t.muted)).child(format::file_size(a.size)))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            }
        }
        for st in &msg.sticker_items {
            body = body.child(match st.url(320) {
                Some(u) => img(u).size(px(160.)).into_any_element(),
                None => div().text_color(c(t.muted)).child(format!("[sticker: {}]", st.name)).into_any_element(),
            });
        }
        if let Some(poll) = msg.poll.clone() {
            let total: u32 = poll.answers.iter().map(|a| poll.count(a.answer_id).0).sum();
            let closed = poll.results.as_ref().is_some_and(|r| r.is_finalized);
            let mut card = div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .w(px(440.))
                .rounded_lg()
                .bg(c(t.surface))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(poll.question.text.clone().unwrap_or_default()))
                .child(div().text_xs().text_color(c(t.muted)).child(if poll.allow_multiselect { "Select one or more answers" } else { "Select one answer" }));
            for a in &poll.answers {
                let (count, mine) = poll.count(a.answer_id);
                let pct = if total > 0 { count as f32 / total as f32 } else { 0.0 };
                let label = format!("{}{}", a.poll_media.emoji.as_ref().and_then(|e| e.name.clone()).map(|e| format!("{e} ")).unwrap_or_default(), a.poll_media.text.clone().unwrap_or_default());
                let answer = a.answer_id;
                let p2 = poll.clone();
                card = card.child(
                    div()
                        .id(("poll", msg.id.0.wrapping_add(answer as u64)))
                        .relative()
                        .h(px(36.))
                        .rounded_md()
                        .overflow_hidden()
                        .border_1()
                        .border_color(if mine { c(t.accent) } else { c(t.border) })
                        .when(!closed, |d| d.cursor_pointer())
                        .child(div().absolute().left_0().top_0().h_full().w(gpui::relative(pct)).bg(ca(t.accent, 0.25)))
                        .child(
                            div()
                                .absolute()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_between()
                                .px_3()
                                .child(div().text_color(c(t.text)).child(label))
                                .child(div().text_sm().text_color(c(t.muted)).child(format!("{count} · {:.0}%", pct * 100.0))),
                        )
                        .when(!closed, |d| d.on_click(cx.listener(move |this, _, _, _| this.vote(ch, msg_id, &p2, answer)))),
                );
            }
            card = card.child(div().text_xs().text_color(c(t.muted)).child(format!("{total} votes{}", if closed { " · Poll closed" } else { "" })));
            body = body.child(card);
        }
        if let Some(card) = self.message_link_card(&msg, cx) {
            body = body.child(card);
        }
        if show_embeds {
            for e in &msg.embeds {
                body = body.child(render_embed(e, cx));
            }
        }
        if show_reactions && !msg.reactions.is_empty() {
            let reactions = msg.reactions.iter().enumerate().map(|(i, r)| {
                let emoji = r.emoji.clone();
                let me_reacted = r.me;
                let label: AnyElement = match r.emoji.id {
                    Some(eid) => img(format!("https://cdn.discordapp.com/emojis/{eid}.webp?size=48")).size(px(16.)).into_any_element(),
                    None => div().child(r.emoji.name.clone().unwrap_or_default()).into_any_element(),
                };
                div()
                    .id(("react", msg.id.0.wrapping_add(i as u64)))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py(px(2.))
                    .rounded_md()
                    .cursor_pointer()
                    .bg(if me_reacted { ca(t.accent, 0.25) } else { c(t.surface).into() })
                    .border_1()
                    .border_color(if me_reacted { c(t.accent) } else { c(t.border) })
                    .text_sm()
                    .text_color(c(t.text))
                    .child(label)
                    .child(r.count.to_string())
                    .on_click(cx.listener(move |this, _, _, _| this.toggle_reaction(ch, msg_id, emoji.clone(), me_reacted)))
            });
            body = body.child(div().flex().flex_wrap().gap_1().children(reactions));
        }

        if let Some(tr) = self.translations.get(&msg.id) {
            body = body.child(div().text_sm().italic().text_color(c(t.muted)).child(tr.clone()));
        }
        let menu_items = self.message_menu(&msg);
        let msg_for_bar = msg.clone();
        let toolbar = div()
            .absolute()
            .top(px(-14.))
            .right(px(16.))
            .invisible()
            .group_hover("msg-row", |s| s.visible())
            .flex()
            .p(px(2.))
            .rounded_md()
            .bg(c(t.surface))
            .border_1()
            .border_color(c(t.border))
            .shadow_md()
            .child(ui::icon_button(("bar-react", msg.id.0), Icon::smile, "Add Reaction", None, cx).on_click(cx.listener(move |this, _, _, cx| {
                this.emoji_for = Some(Some(msg_id));
                cx.notify();
            })))
            .child(ui::icon_button(("bar-reply", msg.id.0), Icon::reply, "Reply", None, cx).on_click(cx.listener(move |this, _, window, cx| {
                this.reply_to = Some(msg_id);
                window.focus(&this.composer.read(cx).focus_handle(cx));
                cx.notify();
            })))
            .when(mine, |d| {
                d.child(ui::icon_button(("bar-edit", msg.id.0), Icon::edit, "Edit", None, cx).on_click(cx.listener(move |this, _, window, cx| this.start_edit(&msg_for_bar, window, cx))))
            })
            .child({
                let items = menu_items.clone();
                ui::icon_button(("bar-more", msg.id.0), Icon::more, "More", None, cx).on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_menu(ev.position, items.clone(), cx);
                }))
            });
        let gutter: AnyElement = if compact {
            div().w(px(56.)).flex_none().pt(px(2.)).text_xs().text_color(c(t.muted)).child(format::short_time(msg.id)).into_any_element()
        } else if grouped {
            div().w(px(40.)).flex_none().into_any_element()
        } else {
            let author = msg.author.id;
            div()
                .id(("author", msg.id.0))
                .cursor_pointer()
                .child(ui::avatar(msg.author.avatar_url(80), 40.))
                .on_click(cx.listener(move |this, _, _, cx| this.open_profile(author, cx)))
                .into_any_element()
        };

        let _ = window;
        let separator = (new_day || first_unread).then(|| {
            let color = if first_unread { t.danger } else { t.border };
            div()
                .flex()
                .items_center()
                .gap_2()
                .mx_4()
                .mt_4()
                .child(div().flex_1().h(px(1.)).bg(c(color)))
                .when(new_day, |d| d.child(div().text_xs().font_weight(FontWeight::SEMIBOLD).text_color(c(t.muted)).child(format::day_label(msg.id))))
                .when(new_day, |d| d.child(div().flex_1().h(px(1.)).bg(c(color))))
                .when(first_unread, |d| d.child(div().px_1().rounded_sm().bg(c(t.danger)).text_xs().font_weight(FontWeight::BOLD).text_color(gpui::white()).child("NEW")))
        });
        let row = div()
            .id(("msg", msg.id.0))
            .flex()
            .flex_col()
            .px_4()
            .when(!grouped, |d| d.mt(px(spacing)))
            .py(px(2.))
            .text_size(px(font_size))
            .when(editing, |d| d.bg(ca(t.accent, 0.08)))
            .hover(|d| d.bg(c(t.hover)))
            .when_some(reply_preview, |d, r| d.child(div().pl(px(56.)).text_xs().text_color(c(t.muted)).truncate().child(r)))
            .group("msg-row")
            .relative()
            .child(div().flex().gap_4().child(gutter).child(body))
            .child(toolbar)
            .on_mouse_down(gpui::MouseButton::Right, cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| this.open_menu(ev.position, menu_items.clone(), cx)))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                if ev.click_count() == 2 {
                    if mine && click_actions {
                        this.start_edit(&msg_for_edit, window, cx);
                    } else {
                        this.reply_to = Some(msg_id);
                        cx.notify();
                    }
                }
            }))
            ;
        div().flex().flex_col().children(separator).child(row).into_any_element()
    }

    fn render_chat(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        let s = self.client.store.read();
        let chan = self.channel.and_then(|c| s.channels.get(&c));
        let title = chan
            .map(|ch| match ch.kind {
                k if k.is_dm() => {
                    let names: Vec<&str> = ch.recipient_ids.iter().filter_map(|u| s.users.get(u)).map(|u| u.display_name()).collect();
                    format!("@ {}", ch.name.clone().unwrap_or_else(|| names.join(", ")))
                }
                _ => format!("# {}", ch.name.clone().unwrap_or_default()),
            })
            .unwrap_or_default();
        let topic = chan.and_then(|c| c.topic.clone()).unwrap_or_default();
        let is_dm = chan.is_some_and(|c| c.kind.is_dm());
        let typing_avatars: Vec<String> = if self.plugins.is_enabled("TypingTweaks") {
            self.channel
                .and_then(|ch| s.typing.get(&ch))
                .map(|v| v.iter().filter(|(u, _)| Some(*u) != s.me.as_ref().map(|m| m.id)).filter_map(|(u, _)| s.users.get(u).map(|u| u.avatar_url(32))).collect())
                .unwrap_or_default()
        } else {
            vec![]
        };
        let typing: Vec<String> = self
            .channel
            .and_then(|ch| s.typing.get(&ch))
            .map(|v| {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                v.iter()
                    .filter(|(u, ts)| now.saturating_sub(*ts) < 10 && Some(*u) != s.me.as_ref().map(|m| m.id))
                    .filter_map(|(u, _)| s.users.get(u).map(|u| u.display_name().to_string()))
                    .collect()
            })
            .unwrap_or_default();
        let typing: Vec<String> = if crate::config::Settings::with(|s| s.show_typing) { typing } else { vec![] };
        let reply_name = self.reply_to.and_then(|id| {
            self.channel
                .and_then(|ch| s.messages.get(&ch))
                .and_then(|l| l.iter().find(|m| m.id == id))
                .map(|m| m.author.display_name().to_string())
        });
        drop(s);

        if self.channel.is_none() && self.guild.is_none() && !self.connecting {
            return self.render_friends(cx);
        }
        if let Some(forum) = self.channel.filter(|ch| {
            self.client.store.read().channels.get(ch).is_some_and(|c| matches!(c.kind, ChannelKind::Forum | ChannelKind::Media))
        }) {
            return self.render_forum(forum, cx);
        }
        if self.channel.is_none() {
            return div()
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(c(t.chat))
                .text_color(c(t.muted))
                .child(if self.connecting { "Connecting to Discord…" } else { "Pick a channel or conversation." })
                .into_any_element();
        }

        let banner = |text: &str, color| div().px_4().py_1().text_sm().bg(color).text_color(gpui::white()).child(text.to_string());

        div()
            .id("chat")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(c(t.chat))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| this.upload(paths.paths().to_vec(), cx)))
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_3()
                    .px_4()
                    .border_b_1()
                    .border_color(c(t.border))
                    .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(title))
                    .when(!topic.is_empty(), |d| d.child(div().max_w(px(400.)).truncate().text_sm().text_color(c(t.muted)).child(topic)))
                    .child(div().flex_1())
                    .when_some(self.guild.zip(self.channel), |d, (g, chn)| {
                        let muted = self.client.store.read().channels.get(&chn).is_some_and(|ch| self.client.store.read().is_muted(ch));
                        d.child(
                            ui::icon_button("mute-channel", if muted { Icon::bell_off } else { Icon::bell }, if muted { "Unmute Channel" } else { "Mute Channel" }, muted.then_some(t.danger), cx)
                                .on_click(cx.listener(move |this, _, _, _| this.toggle_mute(g, Some(chn)))),
                        )
                    })
                    .child(
                        ui::icon_button("inbox", Icon::inbox, "Mentions", self.inbox.is_some().then_some(t.header), cx)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_inbox(cx))),
                    )
                    .child(
                        ui::icon_button("pins", Icon::pin, "Pinned Messages", self.pins.is_some().then_some(t.header), cx)
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_pins(cx))),
                    )
                    .child(
                        div()
                            .w(px(200.))
                            .h(px(28.))
                            .flex()
                            .items_center()
                            .gap_1()
                            .px_2()
                            .rounded_md()
                            .bg(c(t.rail))
                            .text_sm()
                            .child(div().flex_1().child(self.search.clone()))
                            .child(icons::icon(Icon::search, 16., c(t.muted))),
                    )
                    .when(!is_dm, |d| {
                        let on = self.show_members;
                        d.child(
                            ui::icon_button("toggle-members", Icon::users, if on { "Hide Member List" } else { "Show Member List" }, on.then_some(t.header), cx)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.show_members = !on;
                                    crate::config::Settings::update(|s| s.show_member_list = !on);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(is_dm, |d| {
                        let ch = self.channel.unwrap();
                        d.child(
                            ui::icon_button("start-call", Icon::phone, "Start Voice Call", None, cx)
                                .on_click(cx.listener(move |this, _, _, cx| this.call_dm(ch, cx))),
                        )
                    }),
            )
            .when(self.reconnecting, |d| d.child(banner("Reconnecting…", c(t.warning))))
            .when_some(self.update_ready.clone(), |d, v| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_4()
                        .py_1()
                        .bg(c(t.success))
                        .text_sm()
                        .text_color(gpui::white())
                        .child(format!("Driftcord {v} is ready."))
                        .child(
                            div()
                                .id("restart-update")
                                .px_2()
                                .rounded_md()
                                .cursor_pointer()
                                .font_weight(FontWeight::SEMIBOLD)
                                .hover(|d| d.bg(ca(dc_themes::Color(0x000000), 0.2)))
                                .child("Restart now")
                                .on_click(|_, _, cx| restart_into_update(cx)),
                        ),
                )
            })
            .child(
                div()
                    .flex_1()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(list(self.list.clone(), cx.processor(|this, ix, window, cx| this.render_message(ix, window, cx))).flex_1().pb_2())
                    .when(self.scrolled_up, |d| {
                        d.child(
                            div()
                                .id("jump-present")
                                .absolute()
                                .bottom(px(8.))
                                .right(px(16.))
                                .flex()
                                .items_center()
                                .gap_1()
                                .px_3()
                                .py_1()
                                .rounded_full()
                                .bg(c(t.accent))
                                .text_color(c(t.on_accent))
                                .text_sm()
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .shadow_md()
                                .child(icons::icon(Icon::arrow_down, 14., c(t.on_accent)))
                                .child("Jump to Present")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let n = this.list.item_count();
                                    if n > 0 {
                                        this.list.scroll_to_reveal_item(n - 1);
                                    }
                                    this.scrolled_up = false;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .px_4()
                    .pb_6()
                    .child(
                        div()
                            .h(px(18.))
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(c(t.muted))
                            .when(!typing.is_empty(), |d| d.child(typing_dots("typing-line", !self.plugins.is_enabled("NoTypingAnimation"), cx)).children(typing_avatars.into_iter().take(3).map(|u| ui::avatar(u, 14.))))
                            .child(match typing.len() {
                                0 => String::new(),
                                1 => format!("{} is typing…", typing[0]),
                                2 => format!("{} and {} are typing…", typing[0], typing[1]),
                                _ => "Several people are typing…".into(),
                            }),
                    )
                    .when_some(reply_name, |d, name| {
                        d.child(
                            div()
                                .id("cancel-reply")
                                .flex()
                                .justify_between()
                                .px_3()
                                .py_1()
                                .rounded_t_md()
                                .bg(c(t.surface))
                                .text_sm()
                                .text_color(c(t.muted))
                                .child(format!("Replying to {name}"))
                                .child("✕")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.reply_to = None;
                                    cx.notify();
                                })),
                        )
                    })
                    .when(self.editing.is_some(), |d| {
                        d.child(
                            div()
                                .id("cancel-edit")
                                .flex()
                                .justify_between()
                                .px_3()
                                .py_1()
                                .rounded_t_md()
                                .bg(c(t.surface))
                                .text_sm()
                                .text_color(c(t.muted))
                                .child("Editing message — Enter to save")
                                .child("✕")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.editing = None;
                                    this.composer.update(cx, |c, cx| c.clear(cx));
                                    cx.notify();
                                })),
                        )
                    })
                    .children(self.render_suggestions(cx))
                    .children(self.notice.clone().map(|n| div().text_sm().text_color(c(t.danger)).pb_1().child(n)))
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap_3()
                            .px_4()
                            .py_3()
                            .rounded_lg()
                            .bg(c(t.input))
                            .child(ui::icon_button("attach", Icon::plus_circle, "Upload a File", None, cx).on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))))
                            .child(div().flex_1().child(self.composer.clone()))
                            .child(
                                ui::icon_button("gif-btn", Icon::gif, "GIFs", self.gifs.is_some().then_some(t.header), cx)
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_gifs(cx))),
                            )
                            .child(
                                ui::icon_button("sticker-btn", Icon::sticker, "Stickers", self.stickers_open.then_some(t.header), cx)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.gifs = None;
                                        this.stickers_open = !this.stickers_open;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                ui::icon_button("emoji-btn", Icon::smile, "Emoji", self.emoji_for.is_some().then_some(t.header), cx)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.emoji_for = if this.emoji_for.is_some() { None } else { Some(None) };
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for MainView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = tokens(cx);
        // Title bar center: where you are, like Discord.
        let center: AnyElement = {
            let s = self.client.store.read();
            match self.guild.and_then(|g| s.guilds.get(&g)) {
                Some(g) => div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(g.icon_url(32).map(|u| img(u).size(px(16.)).rounded(px(4.))))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(g.name.clone()))
                    .into_any_element(),
                None => div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icons::icon(if self.channel.is_some() { Icon::message } else { Icon::users }, 14., c(t.muted)))
                    .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(if self.channel.is_some() { "Direct Messages" } else { "Friends" }))
                    .into_any_element(),
            }
        };
        let center: AnyElement = if crate::config::Settings::with(|s| s.streamer_mode) {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(center)
                .child(div().px_2().rounded_sm().bg(gpui::rgb(0x593695)).text_xs().font_weight(FontWeight::BOLD).text_color(gpui::white()).child("STREAMER MODE"))
                .into_any_element()
        } else {
            center
        };
        let body = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .relative()
            .flex()
            .on_action(cx.listener(Self::close_overlay))
            .on_action(cx.listener(Self::quick_switch))
            .on_action(cx.listener(|this, _: &PrevChannel, _, cx| this.step_channel(-1, cx)))
            .on_action(cx.listener(|this, _: &NextChannel, _, cx| this.step_channel(1, cx)))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)))
            .text_color(c(t.text))
            .child(self.render_rail(cx))
            .child(self.render_sidebar(cx))
            .child(match self.render_stream_view(cx).or_else(|| self.render_call(cx)) {
                Some(v) => v,
                None => self.render_chat(cx).into_any_element(),
            })
            .children(self.render_side_results(cx).or_else(|| self.render_members(cx)))
            .children(fade_in("anim-picker", self.render_picker(cx)))
            .children(fade_in("anim-emoji_picker", self.render_emoji_picker(cx)))
            .children(fade_in("anim-gif_picker", self.render_gif_picker(cx)))
            .children(fade_in("anim-sticker_picker", self.render_sticker_picker(cx)))
            .children(fade_in("anim-viewer", self.render_viewer(cx)))
            .children(fade_in("anim-raw", self.render_raw(cx)))
            .children(fade_in("anim-profile", self.render_profile(cx)))
            .children(fade_in("anim-switcher", self.render_switcher(cx)))
            .children(fade_in("anim-status_dialog", self.render_status_dialog(cx)))
            .children(self.render_menu(cx))
            .children(fade_in("anim-settings", self.settings.clone().map(|s| div().absolute().size_full().child(s).into_any_element())));
        div().size_full().flex().flex_col().child(ui::title_bar(Some(center), cx)).child(body)
    }
}

// ── Helpers ─────────────────────────────────────────────────────────────────

fn fit(w: u32, h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let scale = (max_w as f32 / w.max(1) as f32).min(max_h as f32 / h.max(1) as f32).min(1.0);
    (((w as f32) * scale).round().max(1.0) as u32, ((h as f32) * scale).round().max(1.0) as u32)
}

fn rail_item(
    id: impl Into<gpui::ElementId>,
    icon: AnyElement,
    selected: bool,
    unread: bool,
    mentions: u32,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let t = tokens(cx);
    div()
        .id(id)
        .relative()
        .w_full()
        .flex()
        .justify_center()
        .cursor_pointer()
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(if selected { 4. } else { 18. }))
                .w(px(4.))
                .h(px(if selected { 40. } else if unread { 8. } else { 0. }))
                .rounded_r_md()
                .bg(c(t.header)),
        )
        .child(
            div()
                .size(px(48.))
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .bg(if selected { c(t.accent) } else { c(t.surface) })
                .when(selected, |d| d.rounded_xl())
                .when(!selected, |d| d.rounded_full())
                .hover(|d| d.rounded_xl())
                .child(icon),
        )
        .when(mentions > 0, |d| d.child(div().absolute().bottom_0().right(px(10.)).child(mention_pill(mentions, cx))))
}

fn channel_row_icon(
    id: impl Into<gpui::ElementId>,
    icon: Option<Icon>,
    label: String,
    selected: bool,
    unread: bool,
    mentions: u32,
    cx: &App,
) -> gpui::Stateful<gpui::Div> {
    let t = tokens(cx);
    let text = if selected || unread { t.header } else { t.muted };
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .gap_2()
        .mx_2()
        .px_2()
        .h(px(32.))
        .rounded_md()
        .cursor_pointer()
        .when(selected, |d| d.bg(c(t.selected)))
        .hover(move |d| d.bg(c(t.hover)))
        // Unread pip on the left edge, like Discord.
        .when(unread && !selected, |d| d.child(div().absolute().left(px(-8.)).w(px(4.)).h(px(8.)).rounded_r_md().bg(c(t.header))))
        .children(icon.map(|i| icons::icon(i, 18., c(t.muted))))
        .child(div().flex_1().truncate().text_color(c(text)).when(unread, |d| d.font_weight(FontWeight::SEMIBOLD)).child(label))
        .when(mentions > 0, |d| d.child(mention_pill(mentions, cx)))
}

fn picker_shell(id: &'static str, cx: &App) -> gpui::Stateful<gpui::Div> {
    let t = tokens(cx);
    div()
        .id(id)
        .absolute()
        .right(px(260.))
        .bottom(px(90.))
        .w(px(420.))
        .h(px(440.))
        .flex()
        .flex_col()
        .rounded_lg()
        .bg(c(t.surface))
        .border_1()
        .border_color(c(t.border))
        .shadow_lg()
}

/// Swap in the downloaded update and start it, then quit this copy.
pub(crate) fn restart_into_update(cx: &mut App) {
    let Ok(exe) = std::env::current_exe() else { return };
    if dc_updater::apply_on_restart(&exe).is_ok() {
        let _ = std::process::Command::new(&exe).arg("--after-update").spawn();
        cx.quit();
    }
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn apply_voice_settings(h: &dc_voice::VoiceHandle, s: &crate::config::Settings) {
    h.set_noise_suppression(s.noise_suppression);
    h.set_push_to_talk(s.ptt_key);
    h.set_sensitivity(s.sensitivity);
    for (user, pct) in &s.user_volumes {
        if let Ok(u) = user.parse() {
            h.set_user_volume(u, *pct);
        }
    }
}

fn status_dot(status: dc_core::Status, cx: &App) -> impl IntoElement {
    let t = tokens(cx);
    let color = match status {
        dc_core::Status::Online => t.success,
        dc_core::Status::Idle => t.warning,
        dc_core::Status::Dnd => t.danger,
        _ => t.muted,
    };
    div().size(px(12.)).rounded_full().border_2().border_color(c(t.sidebar)).bg(c(color))
}

/// (channel, message) from the first discord.com/channels/… link in a message.
fn find_message_link(content: &str) -> Option<(Snowflake, Snowflake)> {
    for (i, _) in content.match_indices("/channels/") {
        let before = &content[..i];
        if !(before.ends_with("discord.com") || before.ends_with("discordapp.com")) {
            continue;
        }
        let mut parts = content[i + "/channels/".len()..].split('/');
        let _guild = parts.next()?;
        let ch: u64 = parts.next()?.parse().ok()?;
        let id_part = parts.next()?;
        let digits: String = id_part.chars().take_while(|c| c.is_ascii_digit()).collect();
        let id: u64 = digits.parse().ok()?;
        return Some((Snowflake(ch), Snowflake(id)));
    }
    None
}

/// Fade an overlay in when it opens (skipped with Reduce motion).
fn fade_in(id: &'static str, el: Option<AnyElement>) -> Option<AnyElement> {
    let el = el?;
    if crate::config::Settings::with(|s| s.reduce_motion) {
        return Some(el);
    }
    Some(
        div()
            .absolute()
            .size_full()
            .child(el)
            .with_animation(id, gpui::Animation::new(Duration::from_millis(140)).with_easing(gpui::ease_out_quint()), |d, v| d.opacity(v))
            .into_any_element(),
    )
}

/// Three bouncing dots, Discord's "someone is typing" mark.
fn typing_dots(id: impl Into<SharedString>, animate: bool, cx: &App) -> AnyElement {
    let t = tokens(cx);
    let animate = animate && !crate::config::Settings::with(|s| s.reduce_motion);
    let id: SharedString = id.into();
    let dots = div().flex().items_center().gap(px(3.)).flex_none();
    if !animate {
        return dots.children((0..3).map(|_| div().size(px(5.)).rounded_full().bg(c(t.header)))).into_any_element();
    }
    dots.children((0..3).map(|i| {
        div().size(px(5.)).rounded_full().bg(c(t.header)).with_animation(
            SharedString::from(format!("{id}-{i}")),
            gpui::Animation::new(Duration::from_millis(1200)).repeat(),
            move |d, delta| {
                // Each dot peaks a third of a cycle after the one before it.
                let phase = (delta - i as f32 / 3.0).rem_euclid(1.0);
                let v = (phase * std::f32::consts::TAU).sin().max(0.0);
                d.opacity(0.35 + 0.65 * v).mt(px(-2.0 * v))
            },
        )
    }))
    .into_any_element()
}

fn mention_pill(n: u32, cx: &App) -> impl IntoElement {
    let t = tokens(cx);
    div()
        .px(px(5.))
        .rounded_full()
        .bg(c(t.danger))
        .text_xs()
        .font_weight(FontWeight::BOLD)
        .text_color(gpui::white())
        .child(if n > 99 { "99+".to_string() } else { n.to_string() })
}

fn live_badge(cx: &App) -> impl IntoElement {
    let t = tokens(cx);
    div().px_1().rounded_sm().bg(c(t.danger)).text_xs().font_weight(FontWeight::BOLD).text_color(gpui::white()).child("LIVE")
}

fn highlight(fmt: u16, t: &dc_themes::Tokens) -> gpui::HighlightStyle {
    use crate::markdown::*;
    let mut h = gpui::HighlightStyle::default();
    if fmt & BOLD != 0 {
        h.font_weight = Some(FontWeight::BOLD);
    }
    if fmt & ITALIC != 0 {
        h.font_style = Some(gpui::FontStyle::Italic);
    }
    if fmt & UNDERLINE != 0 || (fmt & LINK != 0 && crate::config::Settings::with(|s| s.underline_links)) {
        h.underline = Some(gpui::UnderlineStyle { thickness: px(1.), color: None, wavy: false });
    }
    if fmt & STRIKE != 0 {
        h.strikethrough = Some(gpui::StrikethroughStyle { thickness: px(1.), color: None });
    }
    if fmt & CODE != 0 {
        h.background_color = Some(c(t.rail).into());
    }
    if fmt & SPOILER != 0 {
        h.background_color = Some(c(t.surface).into());
    }
    if fmt & MENTION != 0 {
        h.color = Some(c(t.link).into());
        h.background_color = Some(ca(t.accent, 0.18));
    }
    if fmt & LINK != 0 {
        h.color = Some(c(t.link).into());
    }
    h
}

fn render_inline(id: (&'static str, u64), inline: &crate::markdown::Inline, revealed: bool, cx: &App) -> AnyElement {
    let t = tokens(cx);
    if !inline.emojis.is_empty() {
        // Split around emoji: text pieces flow with emoji images between them.
        let mut row = div().flex().flex_wrap().items_center();
        let mut pos = 0;
        for (k, (range, eid, anim)) in inline.emojis.iter().enumerate() {
            if range.start > pos {
                row = row.child(render_piece(inline, pos..range.start, (id.0, id.1.wrapping_mul(97).wrapping_add(k as u64)), revealed, cx));
            }
            row = row.child(img(crate::emoji::custom_url(*eid, *anim, 48)).size(px(22.)).mx(px(1.)));
            pos = range.end;
        }
        if pos < inline.text.len() {
            row = row.child(render_piece(inline, pos..inline.text.len(), (id.0, id.1.wrapping_mul(97).wrapping_add(999)), revealed, cx));
        }
        return row.into_any_element();
    }
    let styled = gpui::StyledText::new(inline.text.clone()).with_highlights(inline.spans.iter().map(|(r, f)| {
        let mut h = highlight(*f, &t);
        // Hidden spoilers: text the same color as its background until clicked.
        if f & crate::markdown::SPOILER != 0 && !revealed {
            h.color = Some(c(t.surface).into());
        }
        (r.clone(), h)
    }));
    if inline.links.is_empty() {
        return div().child(styled).into_any_element();
    }
    let urls: Vec<String> = inline.links.iter().map(|(_, u)| u.clone()).collect();
    gpui::InteractiveText::new(id, styled)
        .on_click(inline.links.iter().map(|(r, _)| r.clone()).collect(), move |ix, _, cx| cx.open_url(&urls[ix]))
        .into_any_element()
}

/// A slice of an inline run (used between emoji images).
fn render_piece(inline: &crate::markdown::Inline, r: std::ops::Range<usize>, id: (&'static str, u64), revealed: bool, cx: &App) -> AnyElement {
    let clip = |x: &std::ops::Range<usize>| -> Option<std::ops::Range<usize>> {
        let a = x.start.max(r.start);
        let b = x.end.min(r.end);
        (a < b).then(|| a - r.start..b - r.start)
    };
    let piece = crate::markdown::Inline {
        text: inline.text[r.clone()].to_string(),
        spans: inline.spans.iter().filter_map(|(x, f)| clip(x).map(|c| (c, *f))).collect(),
        links: inline.links.iter().filter_map(|(x, u)| clip(x).map(|c| (c, u.clone()))).collect(),
        emojis: vec![],
    };
    render_inline(id, &piece, revealed, cx)
}

/// Message body: paragraphs, quotes, headings, lists and code blocks.
fn render_blocks(msg: Snowflake, blocks: &[crate::markdown::Block], deleted: bool, edited: bool, revealed: bool, cx: &App) -> AnyElement {
    use crate::markdown::Block;
    let t = tokens(cx);
    let mut parts = div().flex().flex_col().gap_1().text_color(if deleted { c(t.danger) } else { c(t.text) });
    for (i, b) in blocks.iter().enumerate() {
        let id = ("md", msg.0.wrapping_mul(64).wrapping_add(i as u64));
        parts = parts.child(match b {
            Block::Paragraph(inl) => render_inline(id, inl, revealed, cx),
            Block::Quote(inl) => div().flex().gap_2().child(div().w(px(4.)).rounded_sm().bg(c(t.border))).child(render_inline(id, inl, revealed, cx)).into_any_element(),
            Block::Heading(level, inl) => {
                let d = div().font_weight(FontWeight::BOLD).text_color(c(t.header));
                match level {
                    1 => d.text_2xl(),
                    2 => d.text_xl(),
                    _ => d.text_lg(),
                }
                .child(render_inline(id, inl, revealed, cx))
                .into_any_element()
            }
            Block::Subtext(inl) => div().text_xs().text_color(c(t.muted)).child(render_inline(id, inl, revealed, cx)).into_any_element(),
            Block::ListItem(inl) => div().flex().gap_2().child("•").child(render_inline(id, inl, revealed, cx)).into_any_element(),
            Block::Code { code, .. } => div()
                .p_2()
                .rounded_md()
                .bg(c(t.rail))
                .border_1()
                .border_color(c(t.border))
                .font_family("Consolas")
                .text_sm()
                .child(code.clone())
                .into_any_element(),
        });
    }
    if edited {
        parts = parts.child(div().text_xs().text_color(c(t.muted)).child("(edited)"));
    }
    parts.into_any_element()
}

fn render_embed(e: &dc_core::Embed, cx: &App) -> AnyElement {
    let t = tokens(cx);
    let bar = e.color.map(dc_themes::Color).unwrap_or(t.border);
    let mut inner = div().flex().flex_col().gap_1().p_3();
    if let Some(title) = &e.title {
        inner = inner.child(div().font_weight(FontWeight::SEMIBOLD).text_color(if e.url.is_some() { c(t.link) } else { c(t.header) }).child(title.clone()));
    }
    if let Some(d) = &e.description {
        inner = inner.child(div().text_sm().text_color(c(t.text)).child(d.clone()));
    }
    for f in &e.fields {
        inner = inner.child(
            div()
                .flex()
                .flex_col()
                .child(div().text_sm().font_weight(FontWeight::SEMIBOLD).text_color(c(t.header)).child(f.name.clone()))
                .child(div().text_sm().child(f.value.clone())),
        );
    }
    let image = e.image.as_ref().or(e.thumbnail.as_ref()).and_then(|m| m.proxy_url.clone().or_else(|| m.url.clone()));
    if let Some(src) = image {
        let m = e.image.as_ref().or(e.thumbnail.as_ref()).unwrap();
        let (w, h) = fit(m.width.unwrap_or(400), m.height.unwrap_or(225), 400, 300);
        inner = inner.child(img(src).w(px(w as f32)).h(px(h as f32)).rounded_md());
    }
    div()
        .flex()
        .max_w(px(520.))
        .rounded_md()
        .overflow_hidden()
        .bg(c(t.surface))
        .child(div().w(px(4.)).flex_none().bg(c(bar)))
        .child(inner)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    #[test]
    fn fit_keeps_aspect() {
        assert_eq!(super::fit(800, 600, 400, 300), (400, 300));
        assert_eq!(super::fit(100, 50, 400, 300), (100, 50));
        assert_eq!(super::fit(1000, 2000, 400, 300), (150, 300));
    }
}

#[cfg(test)]
mod link_tests {
    use super::*;

    #[test]
    fn finds_discord_message_links() {
        let t = "look https://discord.com/channels/1/22/333 and more";
        assert_eq!(find_message_link(t), Some((Snowflake(22), Snowflake(333))));
        assert_eq!(find_message_link("https://ptb.discord.com/channels/1/2/3?x"), Some((Snowflake(2), Snowflake(3))));
        assert_eq!(find_message_link("https://example.com/channels/1/2/3"), None);
        assert_eq!(find_message_link("https://discord.com/channels/1/2"), None);
    }
}
