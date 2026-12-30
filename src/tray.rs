//! Tray icon (red while someone is connected) and the Ctrl+Alt+K panic hotkey.
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, TrayIconBuilder};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, SetTimer, TranslateMessage, MSG};

fn icon(rgb: [u8; 3]) -> Result<Icon, tray_icon::BadIcon> {
    Icon::from_rgba([rgb[0], rgb[1], rgb[2], 255].repeat(256), 16, 16)
}

/// Runs the message loop. `viewers` gives the count, `set_locked` locks or unlocks.
pub fn run(viewers: impl Fn() -> usize, set_locked: impl Fn(bool)) -> Result<(), Box<dyn std::error::Error>> {
    let menu = Menu::new();
    let show = MenuItem::new("Open Tervia Connect", true, None);
    let lock = MenuItem::new("Disconnect all and lock (Ctrl+Alt+K)", true, None);
    let unlock = MenuItem::new("Unlock", true, None);
    let quit = MenuItem::new("Quit Tervia Connect", true, None);
    menu.append_items(&[&show, &lock, &unlock, &quit])?;
    let tray = TrayIconBuilder::new().with_menu(Box::new(menu)).with_icon(icon([15, 118, 110])?).build()?;
    let hotkeys = GlobalHotKeyManager::new()?;
    if let Err(e) = hotkeys.register(HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyK)) {
        eprintln!("panic hotkey unavailable: {e}");
    }
    let mut shown = usize::MAX;
    let mut msg = MSG::default();
    unsafe {
        SetTimer(None, 0, 300, None);
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
            while let Ok(e) = MenuEvent::receiver().try_recv() {
                if e.id == *show.id() {
                    crate::gui::show();
                } else if e.id == *lock.id() {
                    set_locked(true);
                } else if e.id == *unlock.id() {
                    set_locked(false);
                } else if e.id == *quit.id() {
                    return Ok(());
                }
            }
            while let Ok(e) = GlobalHotKeyEvent::receiver().try_recv() {
                if e.state == HotKeyState::Pressed {
                    set_locked(true);
                }
            }
            let now = viewers();
            if now != shown {
                shown = now;
                tray.set_icon(Some(icon(if now > 0 { [220, 38, 38] } else { [15, 118, 110] })?))?;
                tray.set_tooltip(Some(format!("Tervia Connect: {now} connected")))?;
            }
        }
    }
    Ok(())
}
