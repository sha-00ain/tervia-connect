//! Lets the viewer draw on this screen: a click-through window where black is transparent.
use std::sync::mpsc::{channel, Sender, TryRecvError};
use windows::core::w;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// A point in desktop pixels; `false` starts a new line. `None` clears.
pub type Stroke = Option<(i32, i32, bool)>;

pub fn start() -> Sender<Stroke> {
    let (tx, rx) = channel::<Stroke>();
    std::thread::spawn(move || unsafe {
        let style = WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let (left, top) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let Ok(window) = CreateWindowExW(
            style, w!("STATIC"), w!(""), WS_POPUP | WS_VISIBLE | WINDOW_STYLE(4), left, top,
            GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN), None, None, None, None,
        ) else {
            return;
        };
        if SetLayeredWindowAttributes(window, COLORREF(0), 0, LWA_COLORKEY).is_ok() {
            let pen = CreatePen(PS_SOLID, 5, COLORREF(0x0000_00ff));
            let (mut last, mut msg) = ((0, 0), MSG::default());
            'run: loop {
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&msg);
                }
                loop {
                    match rx.try_recv() {
                        Ok(Some((x, y, joined))) => {
                            let point = (x - left, y - top);
                            if joined {
                                let dc = GetDC(window);
                                let old = SelectObject(dc, pen);
                                let _ = MoveToEx(dc, last.0, last.1, None);
                                let _ = LineTo(dc, point.0, point.1);
                                SelectObject(dc, old);
                                ReleaseDC(window, dc);
                            }
                            last = point;
                        }
                        Ok(None) => {
                            let _ = InvalidateRect(window, None, true);
                        }
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => break 'run,
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            let _ = DeleteObject(pen);
        }
        let _ = DestroyWindow(window);
    });
    tx
}
