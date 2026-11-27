# Driftcord-Rust

A fully native Discord client for Windows, written in Rust and drawn on the GPU
with [GPUI](https://www.gpui.rs/). No Electron and no web view for the app
itself. It's the native sibling of [Driftcord](https://github.com/larosa023/Driftcord).

**Status: in development. There is no public release yet.** The first release
ships once everything in [docs/design.md](docs/design.md) works: chat, voice,
streaming, themes, plugins and the updater.

> ⚠️ Third-party Discord clients are against Discord's Terms of Service. Use at
> your own risk. Not affiliated with Discord.

## What's in the repo

| Path | What it does |
| --- | --- |
| `app/` | The Driftcord window: login, servers, channels, chat, settings |
| `crates/dc-core` | Talking to Discord: login (password, 2FA, QR), API, real-time gateway, state |
| `crates/dc-voice` | Voice/video transport: voice gateway, RTP, encryption, DAVE |
| `crates/dc-themes` | 16 built-in themes plus your own `.json` themes |
| `crates/dc-plugins` | Built-in Vencord plugin ports, each toggleable, plus Vencord settings import |
| `crates/dc-updater` | Self-updater using this repo's GitHub Releases |

## Test builds

Every push builds a Windows exe. Open the latest run under **Actions → Build**
and download the `Driftcord-test-build-…` artifact.

## Building yourself (Windows)

Install [Rust](https://rustup.rs) (it sets up the Visual Studio C++ tools), then:

```
cargo build --release -p driftcord
target\release\Driftcord.exe
```
