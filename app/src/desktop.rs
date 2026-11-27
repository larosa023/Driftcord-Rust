//! Windows desktop integration: tray icon, close-to-tray, start with Windows,
//! and focusing the running copy when launched twice. No-ops elsewhere.

use gpui::Window;

pub const WINDOW_TITLE: &str = "Driftcord";

#[cfg_attr(not(windows), allow(dead_code))]
pub enum TrayAction {
    Open,
    Quit,
}

/// System-wide shortcuts that work even when Driftcord isn't focused.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Hotkey {
    /// Ctrl+Shift+M
    ToggleMute,
    /// Ctrl+Shift+D
    ToggleDeafen,
}

pub struct Hotkeys {
    #[cfg(windows)]
    _manager: global_hotkey::GlobalHotKeyManager,
    #[cfg(windows)]
    ids: Vec<(u32, Hotkey)>,
}

impl Hotkeys {
    #[cfg(windows)]
    pub fn new() -> Option<Self> {
        use global_hotkey::hotkey::{Code, HotKey, Modifiers};
        let manager = global_hotkey::GlobalHotKeyManager::new().ok()?;
        let mut ids = Vec::new();
        for (code, action) in [(Code::KeyM, Hotkey::ToggleMute), (Code::KeyD, Hotkey::ToggleDeafen)] {
            let hk = HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), code);
            if manager.register(hk).is_ok() {
                ids.push((hk.id(), action));
            }
        }
        Some(Self { _manager: manager, ids })
    }

    #[cfg(not(windows))]
    pub fn new() -> Option<Self> {
        None
    }

    pub fn poll(&self) -> Vec<Hotkey> {
        #[cfg(windows)]
        {
            let mut out = Vec::new();
            while let Ok(ev) = global_hotkey::GlobalHotKeyEvent::receiver().try_recv() {
                if ev.state == global_hotkey::HotKeyState::Pressed {
                    if let Some((_, a)) = self.ids.iter().find(|(id, _)| *id == ev.id) {
                        out.push(*a);
                    }
                }
            }
            out
        }
        #[cfg(not(windows))]
        Vec::new()
    }
}

/// A simple round tray icon in the Drift accent color.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn icon_rgba(size: u32) -> Vec<u8> {
    let mut v = Vec::with_capacity((size * size * 4) as usize);
    let r = size as f32 / 2.0;
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f32 + 0.5 - r).powi(2) + (y as f32 + 0.5 - r).powi(2)).sqrt();
            let a = ((r - d).clamp(0.0, 1.0) * 255.0) as u8;
            // Hollow center reads as a "D"-ish ring at small sizes.
            let inner = d < r * 0.45;
            v.extend_from_slice(if inner { &[0x0b, 0x12, 0x20] } else { &[0x4f, 0xa3, 0xff] });
            v.push(a);
        }
    }
    v
}

pub struct Tray {
    #[cfg(windows)]
    _icon: tray_icon::TrayIcon,
    #[cfg(windows)]
    open_id: tray_icon::menu::MenuId,
    #[cfg(windows)]
    quit_id: tray_icon::menu::MenuId,
}

impl Tray {
    #[cfg(windows)]
    pub fn new() -> Option<Self> {
        use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
        let menu = Menu::new();
        let open = MenuItem::new("Open Driftcord", true, None);
        let quit = MenuItem::new("Quit Driftcord", true, None);
        menu.append_items(&[&open, &PredefinedMenuItem::separator(), &quit]).ok()?;
        let icon = tray_icon::Icon::from_rgba(icon_rgba(32), 32, 32).ok()?;
        let tray = tray_icon::TrayIconBuilder::new()
            .with_tooltip("Driftcord")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .ok()?;
        Some(Self { _icon: tray, open_id: open.id().clone(), quit_id: quit.id().clone() })
    }

    #[cfg(not(windows))]
    pub fn new() -> Option<Self> {
        None
    }

    /// Drain pending tray clicks and menu picks.
    pub fn poll(&self) -> Option<TrayAction> {
        #[cfg(windows)]
        {
            use tray_icon::menu::MenuEvent;
            use tray_icon::{MouseButton, MouseButtonState, TrayIconEvent};
            let mut action = None;
            while let Ok(ev) = MenuEvent::receiver().try_recv() {
                if ev.id == self.quit_id {
                    return Some(TrayAction::Quit);
                }
                if ev.id == self.open_id {
                    action = Some(TrayAction::Open);
                }
            }
            while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
                match ev {
                    TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. }
                    | TrayIconEvent::DoubleClick { .. } => action = Some(TrayAction::Open),
                    _ => {}
                }
            }
            action
        }
        #[cfg(not(windows))]
        None
    }
}

#[cfg(windows)]
fn hwnd(window: &Window) -> Option<windows::Win32::Foundation::HWND> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(windows::Win32::Foundation::HWND(h.hwnd.get() as *mut core::ffi::c_void)),
        _ => None,
    }
}

pub fn hide(window: &Window) {
    #[cfg(windows)]
    if let Some(h) = hwnd(window) {
        use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
    #[cfg(not(windows))]
    window.minimize_window();
}

pub fn show(window: &Window) {
    #[cfg(windows)]
    if let Some(h) = hwnd(window) {
        use windows::Win32::UI::WindowsAndMessaging::{SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW};
        unsafe {
            let _ = ShowWindow(h, SW_SHOW);
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
    }
    #[cfg(not(windows))]
    window.activate_window();
}

/// Bring the already-running copy to the front (called before exiting).
pub fn focus_existing() {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE, SW_SHOW};
        let title: Vec<u16> = WINDOW_TITLE.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            if let Ok(h) = FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) {
                let _ = ShowWindow(h, SW_SHOW);
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
        }
    }
}

/// Close every other running Driftcord (used by `--quit` from Hangar/installers).
pub fn quit_other_instances() {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let me = std::process::id();
        let _ = std::process::Command::new("taskkill")
            .args(["/IM", "Driftcord.exe", "/F", "/FI", &format!("PID ne {me}")])
            .creation_flags(0x0800_0000) // no console window
            .status();
    }
}

/// Remove the "Apps & features" entry the installer created.
pub fn remove_uninstall_entry() {
    #[cfg(windows)]
    {
        use winreg::enums::HKEY_CURRENT_USER;
        let _ = winreg::RegKey::predef(HKEY_CURRENT_USER)
            .delete_subkey_all(r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Driftcord-Rust");
    }
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Add or remove Driftcord from Windows startup (starts minimized to the tray).
pub fn set_start_with_windows(on: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
        let key = winreg::RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE).map_err(|e| e.to_string())?;
        if on {
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            key.set_value("Driftcord", &format!("\"{}\" --minimized", exe.display())).map_err(|e| e.to_string())
        } else {
            let _ = key.delete_value("Driftcord");
            Ok(())
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (on, RUN_KEY);
        Err("Only available on Windows.".into())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_is_rgba_sized() {
        let v = super::icon_rgba(32);
        assert_eq!(v.len(), 32 * 32 * 4);
        assert_eq!(v[3], 0); // corner is transparent
    }
}
