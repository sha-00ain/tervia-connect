//! Black screen: a click-through window over the desktop that screen capture does not see.
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::channel;
use std::sync::Arc;
use windows::core::w;
use windows::Win32::Foundation::COLORREF;
use windows::Win32::UI::WindowsAndMessaging::*;

pub struct Curtain(Arc<AtomicBool>);

impl Drop for Curtain {
    fn drop(&mut self) {
        self.0.store(true, SeqCst);
    }
}

pub fn show() -> Result<Curtain, String> {
    let stop = Arc::new(AtomicBool::new(false));
    let done = stop.clone();
    let (ready, wait) = channel();
    std::thread::spawn(move || unsafe {
        let style = WS_EX_TOPMOST | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let window = CreateWindowExW(
            style, w!("STATIC"), w!(""), WS_POPUP | WINDOW_STYLE(4), // SS_BLACKRECT
            GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN),
            None, None, None, None,
        );
        let result = window.and_then(|h| {
            // Without capture exclusion the viewer would see only black, so fail instead.
            let set = SetLayeredWindowAttributes(h, COLORREF(0), 255, LWA_ALPHA).and_then(|()| SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE));
            if set.is_err() {
                let _ = DestroyWindow(h);
            }
            set.map(|()| h)
        });
        match result {
            Ok(h) => {
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
                let _ = ready.send(Ok(()));
                let mut msg = MSG::default();
                while !done.load(SeqCst) {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        DispatchMessageW(&msg);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                let _ = DestroyWindow(h);
            }
            Err(e) => {
                let _ = ready.send(Err(e.to_string()));
            }
        }
    });
    wait.recv().map_err(|e| e.to_string())??;
    Ok(Curtain(stop))
}
