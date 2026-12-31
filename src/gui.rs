//! Desktop window (system WebView2): this computer's link and code, or connect to another one.
use std::borrow::Cow;
use std::process::Command;
use std::sync::OnceLock;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
#[cfg(windows)]
use tao::platform::windows::EventLoopBuilderExtWindows;
#[cfg(target_os = "linux")]
use tao::platform::unix::{EventLoopBuilderExtUnix, WindowExtUnix};
use tao::window::WindowBuilder;
use wry::http::Response;
use wry::WebViewBuilder;
#[cfg(windows)]
use wry::WebViewBuilderExtWindows;
#[cfg(target_os = "linux")]
use wry::WebViewBuilderExtUnix;

static PROXY: OnceLock<EventLoopProxy<()>> = OnceLock::new();
#[cfg(windows)]
const HOME: &str = "http://tervia.localhost/";
#[cfg(not(windows))]
const HOME: &str = "tervia://localhost/";

fn open_outside(url: &str) {
    let _ = if cfg!(windows) { Command::new("rundll32").args(["url.dll,FileProtocolHandler", url]).spawn() } else { Command::new("xdg-open").arg(url).spawn() };
}

/// Brings the window back, on its home page.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn show() {
    if let Some(p) = PROXY.get() {
        let _ = p.send_event(());
    }
}

pub fn run(link: &str, code: &str, flags: &str) -> Result<(), Box<dyn std::error::Error>> {
    let qr = qrcode::QrCode::new(link)?.render::<qrcode::render::svg::Color>().min_dimensions(180, 180).build();
    let page = include_str!("home.html")
        .replace("{{LINK}}", link)
        .replace("{{CODE}}", code)
        .replace("{{QR}}", &qr)
        .replace("{{FLAGS}}", flags)
        .replace("{{VERSION}}", env!("CARGO_PKG_VERSION"))
        .replace("{{REPO}}", option_env!("GITHUB_REPOSITORY").unwrap_or("YOUR_GITHUB_USERNAME/tervia-connect"));
    let mut builder = EventLoopBuilder::new();
    builder.with_any_thread(true);
    let event_loop = builder.build();
    let _ = PROXY.set(event_loop.create_proxy());
    let window = WindowBuilder::new().with_title("Tervia Connect").with_inner_size(LogicalSize::new(980.0, 660.0)).build(&event_loop)?;
    let builder = WebViewBuilder::new()
        .with_custom_protocol("tervia".into(), move |_, request| {
            let (kind, body): (&str, Cow<'static, [u8]>) = match request.uri().path() {
                "/logo.png" => ("image/png", Cow::Borrowed(include_bytes!("logo.png"))),
                "/links.js" => ("text/javascript", Cow::Borrowed(include_bytes!("links.js"))),
                _ => ("text/html; charset=utf-8", Cow::Owned(page.clone().into_bytes())),
            };
            let mut response = Response::new(body);
            if let Ok(value) = kind.parse() {
                response.headers_mut().insert("Content-Type", value);
            }
            response
        })
        .with_url(HOME)
        .with_ipc_handler(|request| {
            // Only the built-in home page may change settings.
            if request.uri().to_string().starts_with(HOME) {
                if let Err(e) = super::apply_setting(request.body()) {
                    super::show_error(&e.to_string());
                }
            }
        })
        .with_new_window_req_handler(|url| {
            // Outside links open in the default browser.
            if url.starts_with("https://") {
                open_outside(&url);
            }
            false
        })
        ;
    #[cfg(windows)]
    let webview = builder.with_https_scheme(false).build(&window)?;
    #[cfg(target_os = "linux")]
    let webview = builder.build_gtk(window.default_vbox().ok_or("no window area")?)?;
    event_loop.run(move |event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            // Closing keeps sharing available from the tray.
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                // Linux has no tray here, so closing ends the app.
                if cfg!(windows) {
                    window.set_visible(false);
                } else {
                    std::process::exit(0);
                }
            }
            Event::UserEvent(()) => {
                let _ = webview.load_url(HOME);
                window.set_visible(true);
                window.set_focus();
            }
            _ => {}
        }
    })
}
