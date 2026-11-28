# Progress toward v1.0

The single public release is cut when every box is checked.

## Done
- [x] Workspace, Windows CI test builds, gated release workflow
- [x] Discord models, rate-limited REST client, desktop client identity
- [x] Gateway: zlib-stream, heartbeat, resume, reconnect with backoff
- [x] State store: guilds, channels, DMs, messages, reactions, typing, voice states, read states, relationships
- [x] Login: saved token (Credential Manager), password, 2FA (app/SMS/backup), QR code
- [x] Themes: 16 built-ins + user `.json` themes, live switching
- [x] Plugin system: toggles, master switch, persistence, Vencord/Equicord import
- [x] Plugins: ClearURLs, SilentTyping, NoReplyMention, Unindent, TextReplace, MessageLogger, NoBlockedMessages, VolumeBooster, MessageClickActions (+ UI-flag plugins registered)
- [x] Updater: GitHub release check, SHA-256 verify, swap on restart
- [x] Voice transport: voice gateway v8 payloads, IP discovery, RTP, xchacha20 rtpsize encryption
- [x] Voice calls: voice gateway, UDP, xchacha20 transport, DAVE E2EE (davey), Opus, WASAPI mic/speakers via cpal with resampling, voice-activity detection, mute/deafen, per-user volume, speaking indicators, DM calls with ring, device picker, call timer + privacy code
- [x] Go Live: screen/window picker, Windows Graphics Capture, OpenH264 encode with quality presets, system audio via WASAPI loopback, H.264 RTP packetizing, DAVE video encryption; watching streams with depacketizing, keyframe requests (PLI), decode and live view
- [x] App: login screen, server rail, channel list with categories/unreads/mentions, DM list, voice members, chat with grouping, replies, edits, attachments, embeds, reactions, typing, infinite history scroll, settings (themes, plugins, updates, log out)

## Polish pass (after first test)
- [x] Line icons with tooltips, custom title bar, Discord-style channel rows, date separators, NEW line, Jump to Present
- [x] Right-click menus (messages, channels, servers, people), message hover toolbar, Ctrl+K switcher, keyboard shortcuts
- [x] Status picker and custom status, mentions inbox, server folders, sounds, compact mode, zoom, accent colors
- [x] Settings: My Account, Profile editing, Notifications, Keybinds, Advanced (Developer Mode)

## To do
- [x] Captcha window (WebView2 + hCaptcha) for password login
- [x] Markdown: bold, italic, underline, strikethrough, spoilers, inline code, code blocks, quotes, headings, subtext, lists, links and masked links, mentions
- [x] Spoiler click-to-reveal, big custom emoji for emoji-only messages
- [x] Custom emoji as images inside sentences
- [x] File uploads (button and drag-and-drop)
- [x] Emoji picker (server + common emoji) for messages and reactions
- [x] Multi-line composer (Shift+Enter), GIF picker (Tenor), sticker picker and sticker display, paste images to upload, @mention and :emoji: autocomplete (Tab), slash commands with name:value options
- [x] Permissions (hide unreadable channels; ShowHiddenChannels plugin), server nicknames, role colors
- [x] Member list (live, with role groups and presence), profile cards with bio and Message button
- [x] Threads under channels, forum post lists, pinned messages, message search, Friends page (online/all/pending/blocked, accept/ignore), desktop notifications for DMs and mentions
- [x] Polls (results and voting), mute servers and channels (dimmed, no notifications)
- [x] Voice extras: noise suppression (RNNoise), push-to-talk, input sensitivity, per-user volume (VolumeBooster raises the cap)
- [x] Camera in calls with a call grid showing everyone's video; Go Live audio leaves out Driftcord's own sound (Windows process loopback)
- [x] More Vencord ports: SendTimestamps, AnonymiseFileNames, SilentMessageToggle, ReadAllNotificationsButton, TypingTweaks, Translate; every listed plugin works
- [x] Tray icon, close-to-tray, open on startup (minimized), single instance
- [x] Remember window size/position, global mute/deafen shortcuts
- [x] Installer (per-user NSIS setup with Start menu entry and uninstaller), app icon, Hangar-ready (--quit, --uninstall, SHA256SUMS.txt; see docs/hangar.md)
- [x] Real-account test pass by Anthony (it works)
- [x] Releases: every push to main publishes v0.1.<n>; the built-in updater installs them
