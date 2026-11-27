# Driftcord-Rust — Design

## Intent

A fully native Discord client for Windows, written in Rust. It's the sibling of
[Driftcord](https://github.com/larosa023/Driftcord), which wraps Discord's web
app in a Tauri shell. Driftcord-Rust runs **no Discord web code**: it talks to
Discord's API, gateway, CDN and voice servers directly and draws its own UI on
the GPU.

Anthony's requirements (stated):

- true Rust build
- everything Discord has: chat, voice calls, streaming (Go Live), etc.
- built-in themes
- built-in auto-updater
- Vencord plugins built in, each one toggleable
- seamless login
- super smooth and fast
- **one release**: nothing is published until the whole feature set is in

## Goals / non-goals / anti-goals

- **Goals:** parity with the official desktop client for everyday use; lower
  memory and faster startup than Electron Discord or Driftcord; every plugin
  can be turned off, with a master switch.
- **Non-goals:** macOS/Linux builds (code stays portable where free);
  purchasing Nitro/Shop items in-app (links open in the browser).
- **Anti-goals:** anything that makes the account look like a bot (no
  automation, no scraping, no unusual request rates); storing the token in
  plain text; a WebView-rendered main UI.

## Constraints

- Third-party clients break Discord's Terms of Service. Ban risk is low but
  real, so the client identifies like the official desktop client and respects
  rate limits strictly.
- hCaptcha at login and Activities are web-only; they run in a small, separate
  WebView2 window. Nothing else uses a web view.
- Vencord is JavaScript that patches Discord's web bundle, so it can't run
  here. Its plugins are **re-implemented natively** behind a plugin trait.
- Voice/video calls require DAVE end-to-end encryption (`davey` crate).

## Approaches considered

| Option | Trade-off | Decision |
| --- | --- | --- |
| **GPUI** (Zed's GPU UI framework) | Smoothest for huge, rich lists; proven by other native Discord clients; changes often so it's pinned | **Chosen** |
| iced | More stable API; harder to make long rich message lists feel as smooth | Rejected |
| egui | Fastest to build; tool-like look; redraws constantly | Rejected |
| Tauri/WebView UI | Not a true Rust build | Rejected (that's Driftcord) |

## Architecture

```
app/                 driftcord.exe — GPUI window, views, settings
crates/dc-core       models, REST (rate-limited), gateway (zlib-stream,
                     resume), state store, login (password/MFA/QR), token vault
crates/dc-voice      voice gateway, UDP/RTP, Opus, DAVE, WASAPI, video/Go Live
crates/dc-themes     theme palettes (Driftcord's 15 + Stock), custom accent/CSS-like overrides
crates/dc-plugins    Plugin trait, registry, toggles, settings, Vencord settings import
crates/dc-updater    GitHub Releases check, download, verify, swap-on-restart
```

Data flow: gateway events → `Store` (single source of truth) → UI subscribes
to store change notifications. UI actions → REST calls → gateway confirms.
Plugins hook into three points: incoming events (before the store), outgoing
messages (before REST), and message rendering.

### Identity

Client properties match the official Windows desktop client
(`os: Windows`, `browser: Discord Client`, `release_channel: stable`, current
`client_build_number`). The build number is fetched at startup with a pinned
fallback.

### Login

1. Stored token in Windows Credential Manager → straight in.
2. Otherwise: QR code (remote auth gateway, RSA-OAEP) shown next to an
   email/password form; MFA (TOTP / backup code / SMS) when asked; hCaptcha
   in a WebView2 popup only when Discord demands it.

### Release

- Every push builds a Windows exe as a private CI artifact (test builds).
- The single public release (installer + portable exe + update manifest) is
  cut only when the full feature set is done.

## Feature checklist (release gate)

Chat: servers, channels, categories, threads, forums, DMs, group DMs, markdown,
embeds, attachments/uploads, reactions, emoji/stickers/GIF picker, replies,
edits/deletes, pins, mentions, unread/ack, search, slash commands, polls,
typing indicators, presence, member list, profiles, friends, notifications.
Voice: join/leave, mute/deafen, push-to-talk, input/output devices, per-user
volume, noise suppression, DAVE. Video: camera, Go Live send + watch.
App: themes, plugins (toggleable, master switch), updater, tray,
start-with-Windows, settings, keybinds.

## Left to the builder

Exact layout spacing, animation curves, which Vencord plugins port first
(most used first), cache-on-disk format.
