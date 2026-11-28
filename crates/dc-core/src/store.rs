//! In-memory state built from gateway events. The UI reads from here and
//! redraws when it receives a [`Change`].

use crate::model::*;
use parking_lot::RwLock;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use tokio::sync::broadcast;

/// Messages kept per channel in memory. Older history is re-fetched on scroll.
pub const MESSAGE_CACHE: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Ready,
    Guilds,
    Channels(Option<Snowflake>),
    Messages(Snowflake),
    Typing(Snowflake),
    Voice(Option<Snowflake>),
    Presence(Snowflake),
    ReadState(Snowflake),
    Relationships,
    Members(Snowflake),
}

/// One row of a server's member list sidebar.
#[derive(Debug, Clone, PartialEq)]
pub enum ListItem {
    Group { id: String, count: u64 },
    Member { user: Snowflake, nick: Option<String>, roles: Vec<Snowflake>, status: Status },
}

#[derive(Default)]
pub struct State {
    pub me: Option<User>,
    pub session_id: Option<String>,
    pub guilds: HashMap<Snowflake, Guild>,
    pub guild_order: Vec<Snowflake>,
    pub channels: HashMap<Snowflake, Channel>,
    pub users: HashMap<Snowflake, User>,
    pub messages: HashMap<Snowflake, VecDeque<Message>>,
    /// channel -> (user, unix secs started)
    pub typing: HashMap<Snowflake, Vec<(Snowflake, u64)>>,
    /// user -> voice state
    pub voice: HashMap<Snowflake, VoiceState>,
    pub presence: HashMap<Snowflake, Status>,
    /// channel -> last read message id
    pub read_states: HashMap<Snowflake, Snowflake>,
    /// channel -> mention count
    pub mentions: HashMap<Snowflake, u32>,
    /// user id -> relationship type (1 friend, 2 blocked, 3 incoming, 4 outgoing)
    pub relationships: HashMap<Snowflake, u8>,
    /// Raw `user_settings_proto` and friends, kept for settings screens.
    pub user_settings: Value,
    /// guild → our role ids
    pub my_roles: HashMap<Snowflake, Vec<Snowflake>>,
    /// Server folders, in sidebar order.
    pub folders: Vec<crate::proto::Folder>,
    /// Muted servers and channels.
    pub muted_guilds: std::collections::HashSet<Snowflake>,
    pub muted_channels: std::collections::HashSet<Snowflake>,
    /// user → what they're doing ("Playing Forza Horizon 6", custom status…)
    pub activity: HashMap<Snowflake, String>,
    /// user → platforms they're online on ("desktop", "mobile", "web")
    pub client_status: HashMap<Snowflake, Vec<String>>,
    /// user → when you became friends (ISO 8601)
    pub friends_since: HashMap<Snowflake, String>,
    /// guild → member list rows (from GUILD_MEMBER_LIST_UPDATE)
    pub member_lists: HashMap<Snowflake, Vec<Option<ListItem>>>,
}

/// One line describing a presence's activities, Discord-style.
pub fn activity_text(activities: &Value) -> Option<String> {
    let list = activities.as_array()?;
    // Prefer a game/stream/music over a custom status.
    let pick = list.iter().find(|a| a["type"].as_u64() != Some(4)).or_else(|| list.first())?;
    let name = pick["name"].as_str().unwrap_or_default();
    let text = match pick["type"].as_u64().unwrap_or(0) {
        0 => format!("Playing {name}"),
        1 => format!("Streaming {}", pick["details"].as_str().unwrap_or(name)),
        2 => format!("Listening to {name}"),
        3 => format!("Watching {name}"),
        4 => {
            let emoji = pick["emoji"]["name"].as_str().filter(|_| pick["emoji"]["id"].is_null()).map(|e| format!("{e} ")).unwrap_or_default();
            format!("{emoji}{}", pick["state"].as_str().unwrap_or_default()).trim().to_string()
        }
        5 => format!("Competing in {name}"),
        _ => name.to_string(),
    };
    (!text.is_empty()).then_some(text)
}

impl State {
    pub fn dms(&self) -> Vec<&Channel> {
        let mut v: Vec<&Channel> = self.channels.values().filter(|c| c.kind.is_dm()).collect();
        v.sort_by(|a, b| b.last_message_id.cmp(&a.last_message_id));
        v
    }

    /// Channels of a guild sorted like Discord: uncategorized first, then each
    /// category followed by its children; text before voice inside a group.
    pub fn guild_channels(&self, guild: Snowflake) -> Vec<&Channel> {
        let mut all: Vec<&Channel> = self
            .channels
            .values()
            .filter(|c| c.guild_id == Some(guild) && !c.kind.is_thread())
            .collect();
        let key = |c: &Channel| (c.kind.is_voice(), c.position, c.id);
        all.sort_by_key(|c| key(c));
        let mut cats: Vec<&Channel> = all.iter().copied().filter(|c| c.kind == ChannelKind::Category).collect();
        cats.sort_by_key(|c| (c.position, c.id));
        let mut out: Vec<&Channel> = all.iter().copied().filter(|c| c.kind != ChannelKind::Category && c.parent_id.is_none()).collect();
        for cat in cats {
            out.push(cat);
            out.extend(all.iter().copied().filter(|c| c.parent_id == Some(cat.id)));
        }
        out
    }

    fn parse_bits(s: &str) -> u64 {
        s.parse().unwrap_or(0)
    }

    /// Our effective permissions in a channel (DMs: everything).
    pub fn permissions(&self, channel: &Channel) -> u64 {
        let Some(gid) = channel.guild_id else { return perm::ALL };
        let Some(g) = self.guilds.get(&gid) else { return perm::ALL };
        let Some(me) = self.me.as_ref().map(|u| u.id) else { return perm::ALL };
        if g.owner_id == Some(me) {
            return perm::ALL;
        }
        // Not loaded yet: don't hide anything.
        let Some(my_roles) = self.my_roles.get(&gid) else { return perm::ALL };
        let role_bits = |id: Snowflake| g.roles.iter().find(|r| r.id == id).map(|r| Self::parse_bits(&r.permissions)).unwrap_or(0);
        let mut base = role_bits(gid); // @everyone has the guild's id
        for r in my_roles {
            base |= role_bits(*r);
        }
        if base & perm::ADMINISTRATOR != 0 {
            return perm::ALL;
        }
        // Threads inherit from their parent.
        let ch = if channel.kind.is_thread() {
            channel.parent_id.and_then(|p| self.channels.get(&p)).unwrap_or(channel)
        } else {
            channel
        };
        let ow = &ch.permission_overwrites;
        let mut p = base;
        if let Some(o) = ow.iter().find(|o| o.id == gid) {
            p &= !Self::parse_bits(&o.deny);
            p |= Self::parse_bits(&o.allow);
        }
        let (mut allow, mut deny) = (0u64, 0u64);
        for o in ow.iter().filter(|o| o.kind == 0 && my_roles.contains(&o.id)) {
            allow |= Self::parse_bits(&o.allow);
            deny |= Self::parse_bits(&o.deny);
        }
        p &= !deny;
        p |= allow;
        if let Some(o) = ow.iter().find(|o| o.kind == 1 && o.id == me) {
            p &= !Self::parse_bits(&o.deny);
            p |= Self::parse_bits(&o.allow);
        }
        p
    }

    pub fn can_view(&self, channel: &Channel) -> bool {
        self.permissions(channel) & perm::VIEW_CHANNEL != 0
    }

    /// Display name and role color for a message author.
    pub fn author_style(&self, msg: &Message) -> (String, Option<u32>) {
        let name = msg
            .member
            .as_ref()
            .and_then(|m| m.nick.clone())
            .unwrap_or_else(|| msg.author.display_name().to_string());
        let color = msg.guild_id.and_then(|g| self.guilds.get(&g)).and_then(|g| {
            let roles = &msg.member.as_ref()?.roles;
            g.roles
                .iter()
                .filter(|r| r.color != 0 && roles.contains(&r.id))
                .max_by_key(|r| r.position)
                .map(|r| r.color)
        });
        (name, color)
    }

    /// Active threads (and forum posts) under a channel, newest first.
    pub fn threads_of(&self, parent: Snowflake) -> Vec<&Channel> {
        let mut v: Vec<&Channel> = self.channels.values().filter(|c| c.kind.is_thread() && c.parent_id == Some(parent)).collect();
        v.sort_by(|a, b| b.last_message_id.unwrap_or(b.id).cmp(&a.last_message_id.unwrap_or(a.id)));
        v
    }

    pub fn is_unread(&self, channel: &Channel) -> bool {
        match (channel.last_message_id, self.read_states.get(&channel.id)) {
            (Some(last), Some(read)) => last > *read,
            (Some(_), None) => !channel.kind.is_voice(),
            _ => false,
        }
    }

    pub fn voice_members(&self, channel: Snowflake) -> Vec<&VoiceState> {
        self.voice.values().filter(|v| v.channel_id == Some(channel)).collect()
    }

    fn insert_channel(&mut self, mut c: Channel, guild: Option<Snowflake>) {
        if c.guild_id.is_none() {
            c.guild_id = guild;
        }
        for u in c.recipients.drain(..) {
            if !c.recipient_ids.contains(&u.id) {
                c.recipient_ids.push(u.id);
            }
            self.users.insert(u.id, u);
        }
        self.channels.insert(c.id, c);
    }

    fn apply_guild_settings(&mut self, e: &Value) {
        if let Ok(g) = serde_json::from_value::<Snowflake>(e["guild_id"].clone()) {
            if e["muted"].as_bool() == Some(true) {
                self.muted_guilds.insert(g);
            } else {
                self.muted_guilds.remove(&g);
            }
        }
        let overrides: Vec<Value> = match &e["channel_overrides"] {
            Value::Array(a) => a.clone(),
            Value::Object(m) => m.iter().map(|(k, v)| { let mut v = v.clone(); v["channel_id"] = Value::String(k.clone()); v }).collect(),
            _ => vec![],
        };
        for o in overrides {
            if let Ok(c) = serde_json::from_value::<Snowflake>(o["channel_id"].clone()) {
                if o["muted"].as_bool() == Some(true) {
                    self.muted_channels.insert(c);
                } else {
                    self.muted_channels.remove(&c);
                }
            }
        }
    }

    /// Muted directly, or its server or category is muted.
    pub fn is_muted(&self, channel: &Channel) -> bool {
        self.muted_channels.contains(&channel.id)
            || channel.parent_id.is_some_and(|p| self.muted_channels.contains(&p))
            || channel.guild_id.is_some_and(|g| self.muted_guilds.contains(&g))
    }

    fn insert_guild(&mut self, raw: Value) {
        // Newer user-account payloads put name/icon under "properties".
        let mut raw = raw;
        if let Some(props) = raw.get("properties").cloned() {
            if let (Some(obj), Some(p)) = (raw.as_object_mut(), props.as_object()) {
                for (k, v) in p {
                    obj.entry(k.clone()).or_insert(v.clone());
                }
            }
        }
        let Ok(mut g) = serde_json::from_value::<Guild>(raw.clone()) else { return };
        for c in std::mem::take(&mut g.channels).into_iter().chain(std::mem::take(&mut g.threads)) {
            self.insert_channel(c, Some(g.id));
        }
        if let Some(states) = raw["voice_states"].as_array() {
            for vs in states {
                if let Ok(mut v) = serde_json::from_value::<VoiceState>(vs.clone()) {
                    v.guild_id = Some(g.id);
                    self.voice.insert(v.user_id, v);
                }
            }
        }
        if !self.guild_order.contains(&g.id) {
            self.guild_order.push(g.id);
        }
        self.guilds.insert(g.id, g);
    }
}

#[derive(Clone)]
pub struct Store {
    state: Arc<RwLock<State>>,
    tx: broadcast::Sender<Change>,
}

impl Default for Store {
    fn default() -> Self {
        let (tx, _) = broadcast::channel(1024);
        Self { state: Arc::default(), tx }
    }
}

impl Store {
    pub fn read(&self) -> parking_lot::RwLockReadGuard<'_, State> {
        self.state.read()
    }
    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.tx.subscribe()
    }
    fn emit(&self, c: Change) {
        let _ = self.tx.send(c);
    }

    /// Insert history fetched over REST (any order). Keeps the cache sorted oldest → newest.
    pub fn add_history(&self, channel: Snowflake, msgs: Vec<Message>) {
        {
            let mut s = self.state.write();
            for m in &msgs {
                s.users.insert(m.author.id, m.author.clone());
            }
            let list = s.messages.entry(channel).or_default();
            for m in msgs {
                if !list.iter().any(|x| x.id == m.id) {
                    list.push_back(m);
                }
            }
            list.make_contiguous().sort_by_key(|m| m.id);
        }
        self.emit(Change::Messages(channel));
    }

    pub fn mark_read(&self, channel: Snowflake, message: Snowflake) {
        {
            let mut s = self.state.write();
            s.read_states.insert(channel, message);
            s.mentions.remove(&channel);
        }
        self.emit(Change::ReadState(channel));
    }

    /// Apply one gateway dispatch.
    pub fn apply(&self, name: &str, d: &Value) {
        let mut s = self.state.write();
        let change = match name {
            "READY" => {
                *s = State::default();
                s.me = serde_json::from_value(d["user"].clone()).ok();
                s.session_id = d["session_id"].as_str().map(String::from);
                for u in d["users"].as_array().into_iter().flatten() {
                    if let Ok(u) = serde_json::from_value::<User>(u.clone()) {
                        s.users.insert(u.id, u);
                    }
                }
                let mut guild_ids = Vec::new();
                for g in d["guilds"].as_array().into_iter().flatten() {
                    if let Ok(id) = serde_json::from_value::<Snowflake>(g["id"].clone()) {
                        guild_ids.push(id);
                    }
                    s.insert_guild(g.clone());
                }
                // merged_members[i] holds our member object for guilds[i].
                for (i, members) in d["merged_members"].as_array().into_iter().flatten().enumerate() {
                    if let (Some(gid), Some(m)) = (guild_ids.get(i), members.as_array().and_then(|a| a.first())) {
                        let roles: Vec<Snowflake> = serde_json::from_value(m["roles"].clone()).unwrap_or_default();
                        s.my_roles.insert(*gid, roles);
                    }
                }
                if let Some(b64) = d["user_settings_proto"].as_str() {
                    s.folders = crate::proto::guild_folders(b64);
                    let order: Vec<Snowflake> = s.folders.iter().flat_map(|f| f.guilds.clone()).collect();
                    if !order.is_empty() {
                        let mut rest: Vec<Snowflake> = s.guild_order.iter().copied().filter(|g| !order.contains(g)).collect();
                        let mut new: Vec<Snowflake> = order.into_iter().filter(|g| s.guilds.contains_key(g)).collect();
                        new.append(&mut rest);
                        s.guild_order = new;
                    }
                }
                // Respect the user's folder order when present.
                if let Some(folders) = d["user_settings"]["guild_folders"].as_array() {
                    let order: Vec<Snowflake> = folders
                        .iter()
                        .flat_map(|f| f["guild_ids"].as_array().cloned().unwrap_or_default())
                        .filter_map(|v| serde_json::from_value(v).ok())
                        .collect();
                    if !order.is_empty() {
                        let mut rest: Vec<Snowflake> = s.guild_order.iter().copied().filter(|g| !order.contains(g)).collect();
                        let mut new = order;
                        new.append(&mut rest);
                        s.guild_order = new;
                    }
                }
                for c in d["private_channels"].as_array().into_iter().flatten() {
                    if let Ok(c) = serde_json::from_value::<Channel>(c.clone()) {
                        s.insert_channel(c, None);
                    }
                }
                let entries = d["read_state"]["entries"].as_array().or_else(|| d["read_state"].as_array());
                for r in entries.into_iter().flatten() {
                    if let (Ok(ch), Ok(last)) = (
                        serde_json::from_value::<Snowflake>(r["id"].clone()),
                        serde_json::from_value::<Snowflake>(r["last_message_id"].clone()),
                    ) {
                        s.read_states.insert(ch, last);
                        if let Some(n) = r["mention_count"].as_u64().filter(|n| *n > 0) {
                            s.mentions.insert(ch, n as u32);
                        }
                    }
                }
                for r in d["relationships"].as_array().into_iter().flatten() {
                    if let Ok(id) = serde_json::from_value::<Snowflake>(r["id"].clone()) {
                        s.relationships.insert(id, r["type"].as_u64().unwrap_or(0) as u8);
                        if let Some(since) = r["since"].as_str() {
                            s.friends_since.insert(id, since.to_string());
                        }
                        if let Ok(u) = serde_json::from_value::<User>(r["user"].clone()) {
                            s.users.insert(u.id, u);
                        }
                    }
                }
                s.user_settings = d["user_settings"].clone();
                let entries = d["user_guild_settings"]["entries"].as_array().or_else(|| d["user_guild_settings"].as_array()).cloned().unwrap_or_default();
                for e in entries {
                    s.apply_guild_settings(&e);
                }
                Change::Ready
            }
            "READY_SUPPLEMENTAL" => {
                for p in d["merged_presences"]["friends"].as_array().into_iter().flatten() {
                    if let (Ok(id), Ok(st)) = (
                        serde_json::from_value::<Snowflake>(p["user_id"].clone()),
                        serde_json::from_value::<Status>(p["status"].clone()),
                    ) {
                        s.presence.insert(id, st);
                        if let Some(cs) = p["client_status"].as_object() {
                            s.client_status.insert(id, cs.keys().cloned().collect());
                        }
                        if let Some(a) = activity_text(&p["activities"]) {
                            s.activity.insert(id, a);
                        }
                    }
                }
                Change::Relationships
            }
            "GUILD_CREATE" | "GUILD_UPDATE" => {
                if name == "GUILD_UPDATE" {
                    if let Ok(g) = serde_json::from_value::<Guild>(d.clone()) {
                        if let Some(old) = s.guilds.get_mut(&g.id) {
                            old.name = g.name;
                            old.icon = g.icon;
                            old.roles = g.roles;
                            old.emojis = g.emojis;
                        }
                    }
                } else {
                    s.insert_guild(d.clone());
                    let me = s.me.as_ref().map(|u| u.id);
                    if let (Ok(gid), Some(me)) = (serde_json::from_value::<Snowflake>(d["id"].clone()), me) {
                        for m in d["members"].as_array().into_iter().flatten() {
                            if serde_json::from_value::<Snowflake>(m["user"]["id"].clone()).ok() == Some(me) {
                                let roles = serde_json::from_value(m["roles"].clone()).unwrap_or_default();
                                s.my_roles.insert(gid, roles);
                            }
                        }
                    }
                }
                Change::Guilds
            }
            "GUILD_DELETE" => {
                if let Ok(id) = serde_json::from_value::<Snowflake>(d["id"].clone()) {
                    s.guilds.remove(&id);
                    s.guild_order.retain(|g| *g != id);
                    s.channels.retain(|_, c| c.guild_id != Some(id));
                }
                Change::Guilds
            }
            "CHANNEL_CREATE" | "CHANNEL_UPDATE" | "THREAD_CREATE" | "THREAD_UPDATE" => {
                let Ok(c) = serde_json::from_value::<Channel>(d.clone()) else { return };
                let g = c.guild_id;
                s.insert_channel(c, g);
                Change::Channels(g)
            }
            "THREAD_LIST_SYNC" => {
                let gid = serde_json::from_value::<Snowflake>(d["guild_id"].clone()).ok();
                for t in d["threads"].as_array().into_iter().flatten() {
                    if let Ok(c) = serde_json::from_value::<Channel>(t.clone()) {
                        s.insert_channel(c, gid);
                    }
                }
                Change::Channels(gid)
            }
            "CHANNEL_DELETE" | "THREAD_DELETE" => {
                let Ok(id) = serde_json::from_value::<Snowflake>(d["id"].clone()) else { return };
                let g = s.channels.remove(&id).and_then(|c| c.guild_id);
                s.messages.remove(&id);
                Change::Channels(g)
            }
            "MESSAGE_CREATE" => {
                let Ok(m) = serde_json::from_value::<Message>(d.clone()) else { return };
                let ch = m.channel_id;
                let mine = s.me.as_ref().map(|u| u.id) == Some(m.author.id);
                let mentions_me = s.me.as_ref().is_some_and(|me| m.mentions.iter().any(|u| u.id == me.id));
                if let Some(c) = s.channels.get_mut(&ch) {
                    c.last_message_id = Some(m.id);
                }
                if mine {
                    s.read_states.insert(ch, m.id);
                } else if mentions_me || s.channels.get(&ch).is_some_and(|c| c.kind.is_dm()) {
                    *s.mentions.entry(ch).or_default() += 1;
                }
                s.users.insert(m.author.id, m.author.clone());
                if let Some(t) = s.typing.get_mut(&ch) {
                    t.retain(|(u, _)| *u != m.author.id);
                }
                // Only append to channels we've loaded; others are fetched on open.
                if let Some(list) = s.messages.get_mut(&ch) {
                    // Replace our optimistic copy if the nonce matches.
                    if let Some(pos) = list.iter().position(|x| x.nonce.is_some() && x.nonce == m.nonce && x.id != m.id) {
                        list.remove(pos);
                    }
                    if !list.iter().any(|x| x.id == m.id) {
                        list.push_back(m);
                    }
                    while list.len() > MESSAGE_CACHE {
                        list.pop_front();
                    }
                }
                Change::Messages(ch)
            }
            "MESSAGE_UPDATE" => {
                let Ok(ch) = serde_json::from_value::<Snowflake>(d["channel_id"].clone()) else { return };
                let Ok(id) = serde_json::from_value::<Snowflake>(d["id"].clone()) else { return };
                if let Some(m) = s.messages.get_mut(&ch).and_then(|l| l.iter_mut().find(|m| m.id == id)) {
                    // Partial update: overwrite only fields that are present.
                    let mut cur = serde_json::to_value(&*m).unwrap_or_default();
                    if let (Some(cur_obj), Some(new)) = (cur.as_object_mut(), d.as_object()) {
                        for (k, v) in new {
                            cur_obj.insert(k.clone(), v.clone());
                        }
                    }
                    if let Ok(updated) = serde_json::from_value(cur) {
                        *m = updated;
                    }
                }
                Change::Messages(ch)
            }
            "MESSAGE_DELETE" | "MESSAGE_DELETE_BULK" => {
                let Ok(ch) = serde_json::from_value::<Snowflake>(d["channel_id"].clone()) else { return };
                let ids: Vec<Snowflake> = if name == "MESSAGE_DELETE" {
                    serde_json::from_value(d["id"].clone()).into_iter().collect()
                } else {
                    serde_json::from_value(d["ids"].clone()).unwrap_or_default()
                };
                if let Some(l) = s.messages.get_mut(&ch) {
                    l.retain(|m| !ids.contains(&m.id));
                }
                Change::Messages(ch)
            }
            "MESSAGE_REACTION_ADD" | "MESSAGE_REACTION_REMOVE" => {
                let add = name.ends_with("ADD");
                let Ok(ch) = serde_json::from_value::<Snowflake>(d["channel_id"].clone()) else { return };
                let Ok(mid) = serde_json::from_value::<Snowflake>(d["message_id"].clone()) else { return };
                let Ok(uid) = serde_json::from_value::<Snowflake>(d["user_id"].clone()) else { return };
                let Ok(emoji) = serde_json::from_value::<Emoji>(d["emoji"].clone()) else { return };
                let me = s.me.as_ref().map(|u| u.id) == Some(uid);
                if let Some(m) = s.messages.get_mut(&ch).and_then(|l| l.iter_mut().find(|m| m.id == mid)) {
                    let key = emoji.reaction_key();
                    match m.reactions.iter().position(|r| r.emoji.reaction_key() == key) {
                        Some(i) => {
                            let r = &mut m.reactions[i];
                            if add {
                                r.count += 1;
                                r.me |= me;
                            } else {
                                r.count = r.count.saturating_sub(1);
                                if me {
                                    r.me = false;
                                }
                                if r.count == 0 {
                                    m.reactions.remove(i);
                                }
                            }
                        }
                        None if add => m.reactions.push(Reaction { emoji, count: 1, me }),
                        None => {}
                    }
                }
                Change::Messages(ch)
            }
            "TYPING_START" => {
                let Ok(ch) = serde_json::from_value::<Snowflake>(d["channel_id"].clone()) else { return };
                let Ok(uid) = serde_json::from_value::<Snowflake>(d["user_id"].clone()) else { return };
                let ts = d["timestamp"].as_u64().unwrap_or(0);
                if let Ok(u) = serde_json::from_value::<User>(d["member"]["user"].clone()) {
                    s.users.insert(u.id, u);
                }
                let list = s.typing.entry(ch).or_default();
                list.retain(|(u, _)| *u != uid);
                list.push((uid, ts));
                Change::Typing(ch)
            }
            "VOICE_STATE_UPDATE" => {
                let Ok(v) = serde_json::from_value::<VoiceState>(d.clone()) else { return };
                let g = v.guild_id;
                if v.channel_id.is_none() {
                    s.voice.remove(&v.user_id);
                } else {
                    s.voice.insert(v.user_id, v);
                }
                Change::Voice(g)
            }
            "PRESENCE_UPDATE" => {
                let Ok(uid) = serde_json::from_value::<Snowflake>(d["user"]["id"].clone()) else { return };
                if let Ok(st) = serde_json::from_value::<Status>(d["status"].clone()) {
                    s.presence.insert(uid, st);
                }
                if let Some(cs) = d["client_status"].as_object() {
                    s.client_status.insert(uid, cs.keys().cloned().collect());
                }
                match activity_text(&d["activities"]) {
                    Some(a) => s.activity.insert(uid, a),
                    None => s.activity.remove(&uid),
                };
                Change::Presence(uid)
            }
            "MESSAGE_ACK" => {
                let Ok(ch) = serde_json::from_value::<Snowflake>(d["channel_id"].clone()) else { return };
                if let Ok(mid) = serde_json::from_value::<Snowflake>(d["message_id"].clone()) {
                    s.read_states.insert(ch, mid);
                }
                s.mentions.remove(&ch);
                Change::ReadState(ch)
            }
            "RELATIONSHIP_ADD" | "RELATIONSHIP_UPDATE" => {
                if let Ok(id) = serde_json::from_value::<Snowflake>(d["id"].clone()) {
                    s.relationships.insert(id, d["type"].as_u64().unwrap_or(0) as u8);
                    if let Ok(u) = serde_json::from_value::<User>(d["user"].clone()) {
                        s.users.insert(u.id, u);
                    }
                }
                Change::Relationships
            }
            "GUILD_MEMBER_UPDATE" => {
                let me = s.me.as_ref().map(|u| u.id);
                let Ok(uid) = serde_json::from_value::<Snowflake>(d["user"]["id"].clone()) else { return };
                let Ok(gid) = serde_json::from_value::<Snowflake>(d["guild_id"].clone()) else { return };
                if Some(uid) == me {
                    let roles: Vec<Snowflake> = serde_json::from_value(d["roles"].clone()).unwrap_or_default();
                    s.my_roles.insert(gid, roles);
                }
                Change::Channels(Some(gid))
            }
            "GUILD_MEMBER_LIST_UPDATE" => {
                let Ok(gid) = serde_json::from_value::<Snowflake>(d["guild_id"].clone()) else { return };
                let parse_item = |s: &mut State, v: &Value| -> Option<ListItem> {
                    if let Some(g) = v.get("group") {
                        return Some(ListItem::Group {
                            id: g["id"].as_str().unwrap_or_default().to_string(),
                            count: g["count"].as_u64().unwrap_or(0),
                        });
                    }
                    let m = v.get("member")?;
                    let user: User = serde_json::from_value(m["user"].clone()).ok()?;
                    let id = user.id;
                    s.users.insert(id, user);
                    let status = serde_json::from_value(m["presence"]["status"].clone()).unwrap_or_default();
                    s.presence.insert(id, status);
                    match activity_text(&m["presence"]["activities"]) {
                        Some(a) => s.activity.insert(id, a),
                        None => s.activity.remove(&id),
                    };
                    Some(ListItem::Member {
                        user: id,
                        nick: m["nick"].as_str().map(String::from),
                        roles: serde_json::from_value(m["roles"].clone()).unwrap_or_default(),
                        status,
                    })
                };
                for o in d["ops"].as_array().into_iter().flatten() {
                    match o["op"].as_str().unwrap_or_default() {
                        "SYNC" => {
                            let start = o["range"][0].as_u64().unwrap_or(0) as usize;
                            let items: Vec<Option<ListItem>> =
                                o["items"].as_array().into_iter().flatten().map(|v| parse_item(&mut s, v)).collect();
                            let list = s.member_lists.entry(gid).or_default();
                            if list.len() < start + items.len() {
                                list.resize(start + items.len(), None);
                            }
                            for (i, it) in items.into_iter().enumerate() {
                                list[start + i] = it;
                            }
                        }
                        "INSERT" => {
                            let idx = o["index"].as_u64().unwrap_or(0) as usize;
                            let it = parse_item(&mut s, &o["item"]);
                            let list = s.member_lists.entry(gid).or_default();
                            list.insert(idx.min(list.len()), it);
                        }
                        "UPDATE" => {
                            let idx = o["index"].as_u64().unwrap_or(0) as usize;
                            let it = parse_item(&mut s, &o["item"]);
                            let list = s.member_lists.entry(gid).or_default();
                            if idx < list.len() {
                                list[idx] = it;
                            }
                        }
                        "DELETE" => {
                            let idx = o["index"].as_u64().unwrap_or(0) as usize;
                            let list = s.member_lists.entry(gid).or_default();
                            if idx < list.len() {
                                list.remove(idx);
                            }
                        }
                        "INVALIDATE" => {
                            let (a, b) = (o["range"][0].as_u64().unwrap_or(0) as usize, o["range"][1].as_u64().unwrap_or(0) as usize);
                            let list = s.member_lists.entry(gid).or_default();
                            for i in a..=b.min(list.len().saturating_sub(1)) {
                                list[i] = None;
                            }
                        }
                        _ => {}
                    }
                }
                // Group counts come separately; refresh group rows.
                if let Some(groups) = d["groups"].as_array() {
                    let counts: HashMap<String, u64> = groups
                        .iter()
                        .map(|g| (g["id"].as_str().unwrap_or_default().to_string(), g["count"].as_u64().unwrap_or(0)))
                        .collect();
                    if let Some(list) = s.member_lists.get_mut(&gid) {
                        for it in list.iter_mut().flatten() {
                            if let ListItem::Group { id, count } = it {
                                if let Some(c) = counts.get(id) {
                                    *count = *c;
                                }
                            }
                        }
                    }
                }
                Change::Members(gid)
            }
            "USER_GUILD_SETTINGS_UPDATE" => {
                s.apply_guild_settings(d);
                Change::Channels(serde_json::from_value(d["guild_id"].clone()).ok())
            }
            "MESSAGE_POLL_VOTE_ADD" | "MESSAGE_POLL_VOTE_REMOVE" => {
                let add = name.ends_with("ADD");
                let Ok(ch) = serde_json::from_value::<Snowflake>(d["channel_id"].clone()) else { return };
                let Ok(mid) = serde_json::from_value::<Snowflake>(d["message_id"].clone()) else { return };
                let mine = serde_json::from_value::<Snowflake>(d["user_id"].clone()).ok() == s.me.as_ref().map(|u| u.id);
                let answer = d["answer_id"].as_u64().unwrap_or(0) as u32;
                if let Some(poll) = s.messages.get_mut(&ch).and_then(|l| l.iter_mut().find(|m| m.id == mid)).and_then(|m| m.poll.as_mut()) {
                    poll.apply_vote(answer, add, mine);
                }
                Change::Messages(ch)
            }
            "RELATIONSHIP_REMOVE" => {
                if let Ok(id) = serde_json::from_value::<Snowflake>(d["id"].clone()) {
                    s.relationships.remove(&id);
                }
                Change::Relationships
            }
            _ => return,
        };
        drop(s);
        self.emit(change);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ready(store: &Store) {
        store.apply(
            "READY",
            &json!({
                "session_id": "abc",
                "user": { "id": "1", "username": "me" },
                "users": [{ "id": "2", "username": "friend" }],
                "guilds": [{
                    "id": "10",
                    "properties": { "name": "Home", "icon": null },
                    "channels": [
                        { "id": "100", "type": 4, "name": "Text", "position": 0 },
                        { "id": "101", "type": 0, "name": "general", "position": 0, "parent_id": "100", "last_message_id": "500" },
                        { "id": "102", "type": 2, "name": "Lounge", "position": 1, "parent_id": "100" },
                        { "id": "103", "type": 0, "name": "rules", "position": 0 }
                    ]
                }],
                "private_channels": [{ "id": "200", "type": 1, "recipient_ids": ["2"], "last_message_id": "600" }],
                "read_state": { "entries": [{ "id": "101", "last_message_id": "400", "mention_count": 2 }] }
            }),
        );
    }

    #[test]
    fn ready_builds_state() {
        let st = Store::default();
        ready(&st);
        let s = st.read();
        assert_eq!(s.guilds[&Snowflake(10)].name, "Home");
        let order: Vec<u64> = s.guild_channels(Snowflake(10)).iter().map(|c| c.id.0).collect();
        assert_eq!(order, vec![103, 100, 101, 102]);
        assert!(s.is_unread(&s.channels[&Snowflake(101)]));
        assert_eq!(s.mentions[&Snowflake(101)], 2);
        assert_eq!(s.dms().len(), 1);
    }

    #[test]
    fn messages_and_reactions() {
        let st = Store::default();
        ready(&st);
        st.add_history(Snowflake(101), vec![]);
        st.apply("MESSAGE_CREATE", &json!({ "id": "700", "channel_id": "101", "author": { "id": "2", "username": "friend" }, "content": "yo" }));
        st.apply("MESSAGE_REACTION_ADD", &json!({ "channel_id": "101", "message_id": "700", "user_id": "1", "emoji": { "name": "👍" } }));
        st.apply("MESSAGE_UPDATE", &json!({ "id": "700", "channel_id": "101", "content": "yo!" }));
        {
            let s = st.read();
            let m = &s.messages[&Snowflake(101)][0];
            assert_eq!(m.content, "yo!");
            assert_eq!(m.reactions[0].count, 1);
            assert!(m.reactions[0].me);
        }
        st.apply("MESSAGE_DELETE", &json!({ "id": "700", "channel_id": "101" }));
        assert!(st.read().messages[&Snowflake(101)].is_empty());
    }

    #[test]
    fn permissions_hide_denied_channels() {
        let st = Store::default();
        st.apply(
            "READY",
            &json!({
                "user": { "id": "1", "username": "me" },
                "guilds": [{
                    "id": "10", "owner_id": "99",
                    "properties": { "name": "G" },
                    "roles": [
                        { "id": "10", "name": "@everyone", "permissions": "1024" },
                        { "id": "20", "name": "Mods", "permissions": "0", "color": 255, "position": 2 }
                    ],
                    "channels": [
                        { "id": "100", "type": 0, "name": "open" },
                        { "id": "101", "type": 0, "name": "staff", "permission_overwrites": [
                            { "id": "10", "type": 0, "allow": "0", "deny": "1024" },
                            { "id": "20", "type": 0, "allow": "1024", "deny": "0" }
                        ]},
                        { "id": "102", "type": 0, "name": "secret", "permission_overwrites": [
                            { "id": "10", "type": 0, "allow": "0", "deny": "1024" }
                        ]}
                    ]
                }],
                "merged_members": [[{ "user_id": "1", "roles": ["20"] }]]
            }),
        );
        let s = st.read();
        let v = |id: u64| s.can_view(&s.channels[&Snowflake(id)]);
        assert!(v(100));
        assert!(v(101));
        assert!(!v(102));
        let msg: Message = serde_json::from_value(json!({
            "id": "5", "channel_id": "100", "guild_id": "10",
            "author": { "id": "2", "username": "bob" },
            "member": { "nick": "Bobby", "roles": ["20"] }
        }))
        .unwrap();
        assert_eq!(s.author_style(&msg), ("Bobby".to_string(), Some(255)));
    }

    #[test]
    fn member_list_sync_and_updates() {
        let st = Store::default();
        ready(&st);
        st.apply("GUILD_MEMBER_LIST_UPDATE", &json!({
            "guild_id": "10", "id": "everyone",
            "groups": [{ "id": "online", "count": 2 }],
            "ops": [{ "op": "SYNC", "range": [0, 99], "items": [
                { "group": { "id": "online", "count": 2 } },
                { "member": { "user": { "id": "2", "username": "friend" }, "roles": [], "presence": { "status": "online" } } },
                { "member": { "user": { "id": "3", "username": "c" }, "roles": [], "presence": { "status": "dnd" } } }
            ]}]
        }));
        st.apply("GUILD_MEMBER_LIST_UPDATE", &json!({
            "guild_id": "10", "id": "everyone", "groups": [{ "id": "online", "count": 1 }],
            "ops": [{ "op": "DELETE", "index": 2 }]
        }));
        let s = st.read();
        let list = &s.member_lists[&Snowflake(10)];
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], Some(ListItem::Group { id: "online".into(), count: 1 }));
        assert!(matches!(&list[1], Some(ListItem::Member { user, status: Status::Online, .. }) if user.0 == 2));
    }

    #[test]
    fn mute_and_poll_votes() {
        let st = Store::default();
        ready(&st);
        st.apply("USER_GUILD_SETTINGS_UPDATE", &json!({ "guild_id": "10", "muted": false, "channel_overrides": [{ "channel_id": "100", "muted": true }] }));
        {
            let s = st.read();
            assert!(s.is_muted(&s.channels[&Snowflake(101)])); // via its category
            assert!(!s.is_muted(&s.channels[&Snowflake(103)]));
        }
        st.add_history(Snowflake(101), vec![serde_json::from_value(json!({
            "id": "800", "channel_id": "101", "author": { "id": "2", "username": "f" },
            "poll": { "question": { "text": "Pizza?" }, "answers": [{ "answer_id": 1, "poll_media": { "text": "Yes" } }] }
        })).unwrap()]);
        st.apply("MESSAGE_POLL_VOTE_ADD", &json!({ "user_id": "1", "channel_id": "101", "message_id": "800", "answer_id": 1 }));
        let s = st.read();
        let poll = s.messages[&Snowflake(101)][0].poll.clone().unwrap();
        assert_eq!(poll.count(1), (1, true));
    }

    #[test]
    fn activity_lines() {
        assert_eq!(activity_text(&json!([{ "type": 0, "name": "Forza Horizon 6" }])).unwrap(), "Playing Forza Horizon 6");
        assert_eq!(
            activity_text(&json!([{ "type": 4, "name": "Custom Status", "state": "busy", "emoji": { "name": "🔥" } }, { "type": 2, "name": "Spotify" }])).unwrap(),
            "Listening to Spotify"
        );
        assert_eq!(activity_text(&json!([{ "type": 4, "name": "Custom Status", "state": "afk" }])).unwrap(), "afk");
        assert!(activity_text(&json!([])).is_none());
    }

    #[test]
    fn voice_states_track_join_leave() {
        let st = Store::default();
        ready(&st);
        st.apply("VOICE_STATE_UPDATE", &json!({ "guild_id": "10", "channel_id": "102", "user_id": "2", "session_id": "x" }));
        assert_eq!(st.read().voice_members(Snowflake(102)).len(), 1);
        st.apply("VOICE_STATE_UPDATE", &json!({ "guild_id": "10", "channel_id": null, "user_id": "2", "session_id": "x" }));
        assert!(st.read().voice_members(Snowflake(102)).is_empty());
    }
}
