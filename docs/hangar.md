# Adding Driftcord-Rust to Hangar

Driftcord-Rust is ready to be managed by [Hangar](https://github.com/larosa023/Hangar):

- Releases include `Driftcord.exe`, `Driftcord-Setup.exe` and `SHA256SUMS.txt`.
- It installs to `%LOCALAPPDATA%\Programs\Driftcord-Rust` (the installer and Hangar use the same folder).
- `Driftcord.exe --quit` closes a running copy; `Driftcord.exe --uninstall` removes its startup entry, its Apps & features entry and the saved login.

Once the first release is published, add this entry to Hangar's `manifest.json` `apps` list:

```json
{
  "id": "driftcord-rust",
  "name": "Driftcord Native",
  "repo": "larosa023/Driftcord-Rust",
  "description": "A fully native, lightweight Discord client written in Rust.",
  "category": "media",
  "icon": "https://raw.githubusercontent.com/larosa023/Driftcord-Rust/main/assets/driftcord-256.png",
  "exe": "Driftcord.exe",
  "install": {
    "type": "portable",
    "asset": "Driftcord.exe",
    "checksums": "SHA256SUMS.txt",
    "dir": "%LOCALAPPDATA%\\Programs\\Driftcord-Rust"
  },
  "args": { "quit": "--quit", "uninstall": "--uninstall" }
}
```
