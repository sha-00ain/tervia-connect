#![cfg_attr(windows, windows_subsystem = "windows")]
use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use rustls::pki_types::PrivateKeyDer;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tervia_connect::{base32, dirty_rect, shrink, magic_packet, parse, password_hash, Gate, Msg, Power};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};
use xcap::Monitor;

type Res = Result<(), Box<dyn std::error::Error>>;

mod api;
mod tools;
#[cfg(not(windows))]
mod ffmpeg;
#[cfg(not(windows))]
use ffmpeg::Encoder;
#[cfg(windows)]
use tervia_connect::h264::Encoder;
#[cfg(target_os = "linux")]
mod gui;
#[cfg_attr(not(windows), allow(dead_code))]
mod rtc;

#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod tray;
#[cfg(windows)]
mod gui;
#[cfg(windows)]
mod privacy;
#[cfg(windows)]
mod service;
#[cfg(windows)]
mod annotate;
#[cfg(windows)]
mod update;
#[cfg(windows)]
mod speaker;
#[cfg(windows)]
mod vdd;


trait Stream: Read + Write {}
impl<T: Read + Write> Stream for T {}

/// Gives the already-read request head back to the WebSocket handshake.
struct Replay {
    head: std::io::Cursor<Vec<u8>>,
    inner: Box<dyn Stream>,
}
impl Read for Replay {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self.head.read(b)? {
            0 => self.inner.read(b),
            n => Ok(n),
        }
    }
}
impl Write for Replay {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.inner.write(b)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

struct Host {
    gate: Mutex<Gate>,
    view_only: bool,
    locked: AtomicBool,
    generation: AtomicU64,
    data: PathBuf,
    share: PathBuf,
    chat: Mutex<(u64, String)>,
    viewers: AtomicUsize,
    options: Vec<String>,
    tailnet: Option<std::net::IpAddr>,
}

impl Host {
    fn has(&self, flag: &str) -> bool {
        self.options.iter().any(|a| a == flag)
    }
    fn log(&self, event: &str) {
        println!("*** {event} ***");
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let file = std::fs::File::options().create(true).append(true).open(self.data.join("log.txt"));
        if let Err(e) = file.and_then(|mut f| writeln!(f, "{time} {event}")) {
            eprintln!("log: {e}");
        }
    }
}

fn doctor(addr: &str) {
    let show = |name: &str, result: Result<(), String>| match result {
        Ok(()) => println!("OK    {name}"),
        Err(e) => println!("FAIL  {name}: {e}"),
    };
    let capture = Monitor::all().and_then(|m| m.first().map(|m| m.capture_image()).transpose());
    show("screen capture", match capture {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err("no monitor found".into()),
        Err(e) => Err(format!("{e} (check screen recording permission)")),
    });
    show("mouse and keyboard", Enigo::new(&Settings::default()).map(drop).map_err(|e| e.to_string()));
    #[cfg(windows)]
    show("hardware H.264", tervia_connect::h264::Encoder::new(1280, 720, 8_000_000, 1)
        .and_then(|mut e| {
            let frame = tervia_connect::to_nv12(&vec![0; 1280 * 720 * 4], 1280 * 4, 1280, 720);
            for _ in 0..30 {
                if !e.encode(&frame)?.0.is_empty() {
                    return Ok(());
                }
            }
            Err(windows::core::Error::from(windows::Win32::Media::MediaFoundation::MF_E_UNEXPECTED))
        })
        .map_err(|e| format!("{e} (JPEG will be used)")));
    show("clipboard", arboard::Clipboard::new().map(drop).map_err(|e| e.to_string()));
    show(addr, TcpListener::bind(addr).map(drop).map_err(|e| format!("{e} (port busy or wrong IP)")));
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).map_err(|e| e.to_string())?;
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[allow(deprecated)]
fn tls_config(data: &Path, host: &str) -> Result<Arc<rustls::ServerConfig>, Box<dyn std::error::Error>> {
    let (cert_path, key_path) = (data.join(format!("{host}.cert")), data.join(format!("{host}.key")));
    if !cert_path.exists() || !key_path.exists() {
        let made = rcgen::generate_simple_self_signed(vec![host.to_string(), "localhost".into()])?;
        std::fs::write(&cert_path, made.cert.der())?;
        std::fs::write(&key_path, made.key_pair.serialize_der())?;
        #[cfg(unix)]
        std::fs::set_permissions(&key_path, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
    }
    let cert = std::fs::read(cert_path)?;
    println!("Certificate SHA-256: {}", hex(&Sha256::digest(&cert)));
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![cert.into()], PrivateKeyDer::Pkcs8(std::fs::read(key_path)?.into()))?;
    Ok(Arc::new(config))
}

// A double click opens the app without a terminal window; commands attach to one below.
fn main() {
    #[cfg(windows)]
    if std::env::args().len() > 1 {
        use windows::Win32::System::Console::{AllocConsole, AttachConsole, ATTACH_PARENT_PROCESS};
        unsafe {
            if AttachConsole(ATTACH_PARENT_PROCESS).is_err() {
                let _ = AllocConsole();
            }
        }
    }
    std::panic::set_hook(Box::new(|info| show_error(&info.to_string())));
    if let Err(e) = start() {
        show_error(&e.to_string());
        std::process::exit(1);
    }
}

/// Never fail silently: without a terminal the person needs to see the reason.
fn show_error(text: &str) {
    eprintln!("error: {text}");
    #[cfg(windows)]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let text = windows::core::HSTRING::from(text);
        MessageBoxW(None, &text, windows::core::w!("Tervia Connect"), MB_OK | MB_ICONERROR);
    }
}

/// Settings changed in the app window.
#[cfg_attr(not(any(windows, target_os = "linux")), allow(dead_code))]
fn apply_setting(message: &str) -> Res {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).ok_or("no home folder")?;
    let data = PathBuf::from(home).join(".tervia");
    match message.split_once(' ').unwrap_or((message, "")) {
        ("flags", list) => {
            const OFFERED: [&str; 7] = ["--ask", "--view-only", "--paired-only", "--no-files", "--no-clipboard", "--no-power", "--allow-terminal"];
            let old = std::fs::read_to_string(data.join("options")).unwrap_or_default();
            let kept = old.lines().filter(|l| !OFFERED.contains(l));
            let new: Vec<&str> = kept.chain(list.split(' ').filter(|f| OFFERED.contains(f))).collect();
            std::fs::write(data.join("options"), new.join("\n"))?;
        }
        ("password", password) if password.chars().count() >= 8 => {
            let salt = hex(&random::<16>()?);
            std::fs::write(data.join("password"), format!("{salt} {}", password_hash(&salt, password)))?;
        }
        ("auto", value) => autostart(value == "on")?,
        _ => {}
    }
    Ok(())
}

fn start() -> Res {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg_attr(not(any(windows, target_os = "linux")), allow(unused_variables))]
    let windowed = args.is_empty();
    let settings = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|h| PathBuf::from(h).join(".tervia"));
    if let Some(dir) = settings.as_ref() {
        if args.first().is_some_and(|a| a == "--save-options") {
            std::fs::create_dir_all(dir)?;
            std::fs::write(dir.join("options"), args[1..].join("\n"))?;
            println!("Saved. These options now apply at every start.");
            return Ok(());
        }
        if let Ok(saved) = std::fs::read_to_string(dir.join("options")) {
            args.extend(saved.lines().filter(|l| l.starts_with("--")).map(String::from));
        }
    }
    if args.iter().any(|a| a == "--install-admin-task") {
        if !cfg!(windows) {
            return Err("this is for Windows".into());
        }
        let exe = format!("\"{}\"", std::env::current_exe()?.display());
        let ok = Command::new("schtasks").args(["/create", "/tn", "Tervia Connect", "/tr", &exe, "/sc", "onlogon", "/rl", "highest", "/f"]).status()?.success();
        return if ok { Ok(()) } else { Err("run this from an administrator prompt".into()) };
    }
    #[cfg(windows)]
    {
        let has = |flag: &str| args.iter().any(|a| a == flag);
        if has("--service") {
            return service::dispatch();
        }
        if has("--uninstall-service") {
            return service::uninstall();
        }
        if has("--install-service") {
            return service::install(settings.as_deref().ok_or("no home folder")?);
        }
    }
    if let Some(on) = args.iter().find_map(|a| match a.as_str() { "--autostart" => Some(true), "--no-autostart" => Some(false), _ => None }) {
        return autostart(on);
    }
    let view_only = args.iter().any(|a| a == "--view-only");
    let addr = args.iter().find(|a| !a.starts_with("--")).map_or("127.0.0.1:7443", |a| a.as_str());
    if args.iter().any(|a| a == "--install-virtual-display") {
        #[cfg(windows)]
        return vdd::install().map_err(|e| format!("{e} (run as administrator)").into());
        #[cfg(not(windows))]
        return Err("the virtual display is only available on Windows".into());
    }
    // A build made with TERVIA_CLOUD uses it when no address or mode is given.
    let cloud = args.iter().find_map(|a| a.strip_prefix("--cloud=")).or_else(|| option_env!("TERVIA_CLOUD").filter(|u| !u.is_empty() && args.iter().all(|a| a.starts_with("--") && a != "--https" && a != "--tailscale" && !a.starts_with("--relay="))));
    let tailnet = if args.iter().any(|a| a == "--tailscale") { Some(tailscale_ip()?) } else { None };
    if tailnet.is_some() && !addr.starts_with("127.0.0.1:") {
        return Err("--tailscale listens on 127.0.0.1 only".into());
    }
    let host_name = addr.rsplit_once(':').map_or(addr, |p| p.0).trim_matches(['[', ']']);
    if args.iter().any(|a| a == "--doctor") {
        doctor(addr);
        return Ok(());
    }
    let relay = args.iter().find_map(|a| a.strip_prefix("--relay=")).map(String::from);
    if let Some(mac) = args.iter().find_map(|a| a.strip_prefix("--wake=")) {
        let packet = magic_packet(mac).ok_or("use --wake=AA:BB:CC:DD:EE:FF")?;
        let socket = std::net::UdpSocket::bind("0.0.0.0:0")?;
        socket.set_broadcast(true)?;
        socket.send_to(&packet, "255.255.255.255:9")?;
        println!("Wake-on-LAN packet sent to {mac}");
        return Ok(());
    }
    if args.iter().any(|a| a == "--update") {
        #[cfg(windows)]
        return update::run();
        #[cfg(not(windows))]
        return Err("--update is for Windows installs".into());
    }
    let https = relay.is_some() || args.iter().any(|a| a == "--https") || !(host_name.starts_with("127.") || host_name == "localhost");

    let home = PathBuf::from(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).ok_or("no home folder")?);
    let (data, share) = (home.join(".tervia"), home.join("Downloads").join("TerviaShare"));
    #[cfg(windows)]
    let (data, share) = if args.iter().any(|a| a == "--service-host") {
        let dir = service::data_dir()?;
        let share = dir.join("share");
        (dir, share)
    } else {
        (data, share)
    };
    std::fs::create_dir_all(&data)?;
    std::fs::create_dir_all(&share)?;
    let password_file = data.join("password");
    if args.iter().any(|a| a == "--set-password") {
        println!("New unattended password (8 or more characters, empty to remove). It is visible as you type:");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        let password = line.trim();
        if password.is_empty() {
            let _ = std::fs::remove_file(&password_file);
            println!("Password removed.");
        } else if password.chars().count() < 8 {
            return Err("the password needs 8 or more characters".into());
        } else {
            let salt = hex(&random::<16>()?);
            std::fs::write(&password_file, format!("{salt} {}", password_hash(&salt, password)))?;
            println!("Password saved. Restart Tervia Connect to use it.");
        }
        return Ok(());
    }
    let viewer_file = data.join("viewpassword");
    if args.iter().any(|a| a == "--set-view-password") {
        println!("Password for view-only guests (8 or more characters):");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        if line.trim().chars().count() < 8 {
            return Err("the password needs 8 or more characters".into());
        }
        let salt = hex(&random::<16>()?);
        std::fs::write(&viewer_file, format!("{salt} {}", password_hash(&salt, line.trim())))?;
        return Ok(());
    }
    let operator_file = data.join("operatorpassword");
    if args.iter().any(|a| a == "--set-operator-password") {
        println!("Password for operators (control, but no files, power or terminal; 8 or more characters):");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        if line.trim().chars().count() < 8 {
            return Err("the password needs 8 or more characters".into());
        }
        let salt = hex(&random::<16>()?);
        std::fs::write(&operator_file, format!("{salt} {}", password_hash(&salt, line.trim())))?;
        return Ok(());
    }
    let second_file = data.join("totp");
    if args.iter().any(|a| a == "--setup-2fa") {
        let secret = random::<20>()?;
        std::fs::write(&second_file, hex(&secret))?;
        println!("Add this key to an authenticator app: {}\nThen sign in with: password, a space, the 6 digit code.", base32(&secret));
        return Ok(());
    }
    if args.iter().any(|a| a == "--remove-2fa") {
        std::fs::remove_file(&second_file)?;
        return Ok(());
    }
    let tls = if https { Some(tls_config(&data, &host_name.replace(':', "-"))?) } else { None };

    let code = format!("{:08}", u32::from_le_bytes(random()?) % 100_000_000);
    println!("Developed by: Aethryon Labs\nDeveloper: Md. Shakil Hossain");
    println!("Tervia Connect: {}://{addr}\nOne-time code: {code}", if https { "https" } else { "http" });
    println!("Type then Enter: k = disconnect all and lock, u = unlock, r = forget paired devices, say <text> = chat");

    #[cfg(any(windows, target_os = "linux"))]
    let code_shown = code.clone();
    // A damaged key file must not silently turn two-factor off.
    let second = match std::fs::read_to_string(&second_file) {
        Ok(text) => Some(
            (0..40).step_by(2).map(|i| text.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok())).collect::<Option<Vec<u8>>>().ok_or("the 2FA key file is damaged")?,
        ),
        Err(_) => None,
    };
    let code_json = code.clone();
    let host = Arc::new(Host { gate: Mutex::new(Gate::new(code, std::fs::read_to_string(&password_file).ok().and_then(|s| s.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string()))))), view_only, locked: false.into(), generation: 0.into(), data, share, chat: Mutex::default(), viewers: 0.into(), options: args.clone(), tailnet });
    if tailnet.is_some() {
        serve_on_tailnet(addr)?;
    }
    host.gate.lock().map_err(|_| "lock")?.second = second;
    host.gate.lock().map_err(|_| "lock")?.viewer = std::fs::read_to_string(&viewer_file).ok().and_then(|s| s.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())));
    host.gate.lock().map_err(|_| "lock")?.operator = std::fs::read_to_string(&operator_file).ok().and_then(|s| s.split_once(' ').map(|(a, b)| (a.to_string(), b.to_string())));
    if let Some(port) = args.iter().find_map(|a| a.strip_prefix("--api=")) {
        api::start(port.parse()?, host.clone())?;
    }
    let console = host.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            match line.trim() {
                "u" => console.locked.store(false, SeqCst),
                c @ ("k" | "r") => {
                    if c == "k" {
                        console.locked.store(true, SeqCst);
                    } else if let Err(e) = std::fs::remove_file(console.data.join("devices")) {
                        eprintln!("devices: {e}");
                    }
                    console.generation.fetch_add(1, SeqCst);
                }
                text => {
                    if let (Some(text), Ok(mut chat)) = (text.strip_prefix("say "), console.chat.lock()) {
                        *chat = (chat.0 + 1, text.to_string());
                    }
                }
            }
        }
    });
    #[cfg(windows)]
    {
        let (count, lock) = (host.clone(), host.clone());
        std::thread::spawn(move || {
            let set_locked = move |locked: bool| {
                lock.locked.store(locked, SeqCst);
                if locked {
                    lock.generation.fetch_add(1, SeqCst);
                }
            };
            match tray::run(move || count.viewers.load(SeqCst), set_locked) {
                Ok(()) => std::process::exit(0),
                Err(e) => eprintln!("tray: {e}"),
            }
        });
    }
    if let Some(cloud) = cloud {
        let key_file = host.data.join("cloud-key");
        let key = match std::fs::read_to_string(&key_file) {
            Ok(k) => k,
            Err(_) => {
                let k = hex(&random::<32>()?);
                std::fs::write(&key_file, &k)?;
                k
            }
        };
        let id = &hex(&Sha256::digest(key.as_bytes()))[..32];
        let base = cloud.trim_end_matches('/');
        if host.has("--json") {
            println!("{}", serde_json::json!({ "link": format!("{base}/#{id}"), "code": code_json }));
        }
        println!("Scan with your phone, or open: {base}/#{id}");
        if let Ok(qr) = qrcode::QrCode::new(format!("{base}/#{id}")) {
            println!("{}", qr.render::<qrcode::render::unicode::Dense1x2>().build());
        }
        let url = format!("{}/ws/host/{id}?key={key}", base.replacen("http", "ws", 1));
        #[cfg(any(windows, target_os = "linux"))]
        if windowed {
            open_window(format!("{base}/#{id}"), code_shown.clone(), host.options.join(" "));
        }
        loop {
            if let Err(e) = cloud_session(&url, &host) {
                eprintln!("cloud: {e}");
                std::thread::sleep(Duration::from_secs(3));
            }
        }
    }
    if let Some(relay) = relay {
        let key = std::env::var("TERVIA_RELAY_KEY").map_err(|_| "set TERVIA_RELAY_KEY")?;
        println!("Waiting for viewers through the relay {relay}");
        let workers: Vec<_> = (0..8)
            .map(|_| {
                let (host, tls, relay, key) = (host.clone(), tls.clone(), relay.clone(), key.clone());
                std::thread::spawn(move || loop {
                    let run = || -> Res {
                        let mut tcp = TcpStream::connect(&relay)?;
                        writeln!(tcp, "{key}")?;
                        // Wait here, without a time limit, until the relay forwards a viewer.
                        if tcp.peek(&mut [0])? == 0 {
                            return Err("relay closed the connection".into());
                        }
                        serve(tcp, tls.clone(), &host)
                    };
                    if let Err(e) = run() {
                        eprintln!("relay: {e}");
                        std::thread::sleep(Duration::from_secs(3));
                    }
                })
            })
            .collect();
        for w in workers {
            let _ = w.join();
        }
        return Ok(());
    }
    let listener = TcpListener::bind(addr)?;
    #[cfg(any(windows, target_os = "linux"))]
    if windowed {
        open_window(format!("http://{addr}"), code_shown.clone(), host.options.join(" "));
    }
    for stream in listener.incoming().flatten() {
        let (host, tls) = (host.clone(), tls.clone());
        std::thread::spawn(move || {
            if let Err(e) = serve(stream, tls, &host) {
                eprintln!("connection closed: {e}");
            }
        });
    }
    Ok(())
}

/// This machine's Tailscale address, taken from the Tailscale command line tool.
fn tailscale_ip() -> Result<std::net::IpAddr, Box<dyn std::error::Error>> {
    let out = Command::new("tailscale").args(["ip", "-4"]).output().map_err(|e| format!("Tailscale is not installed: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().parse().map_err(|_| "Tailscale is not connected")?)
}

/// Publishes the local port inside the tailnet with a trusted HTTPS certificate.
fn serve_on_tailnet(addr: &str) -> Res {
    let port = addr.rsplit_once(':').map_or("7443", |p| p.1);
    let ok = Command::new("tailscale").args(["serve", "--bg", &format!("--https={port}"), &format!("http://{addr}")]).status()?.success();
    if !ok {
        return Err("tailscale serve failed".into());
    }
    Command::new("tailscale").args(["serve", "status"]).status()?;
    Ok(())
}

/// Waits in this machine's cloud room and serves one viewer at a time.
fn cloud_session(url: &str, host: &Arc<Host>) -> Res {
    let (mut ws, _) = tungstenite::connect(url)?;
    let timeout = Some(Duration::from_secs(30));
    match ws.get_ref() {
        MaybeTlsStream::Plain(s) => s.set_read_timeout(timeout)?,
        MaybeTlsStream::Rustls(s) => s.sock.set_read_timeout(timeout)?,
        _ => return Err("unsupported connection type".into()),
    }
    let first = loop {
        match ws.read() {
            Ok(Message::Text(text)) => break text,
            Ok(Message::Close(_)) => return Ok(()),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                ws.send(Message::Ping(Vec::new()))?;
            }
            Err(e) => return Err(e.into()),
        }
    };
    // The LAN address lets WebRTC connect directly when both devices share a network.
    let probe = std::net::UdpSocket::bind("0.0.0.0:0")?;
    let local = probe.connect("1.1.1.1:80").and_then(|()| probe.local_addr()).map_or([127, 0, 0, 1].into(), |a| a.ip());
    admit(&mut ws, &first, host, local, "cloud viewer")
}

trait Transport {
    fn read(&mut self) -> Result<Message, Box<dyn std::error::Error>>;
    fn send(&mut self, message: Message) -> Res;
}
impl<S: Read + Write> Transport for WebSocket<S> {
    fn read(&mut self) -> Result<Message, Box<dyn std::error::Error>> {
        Ok(WebSocket::read(self)?)
    }
    fn send(&mut self, message: Message) -> Res {
        Ok(WebSocket::send(self, message)?)
    }
}
struct Direct(rtc::Link, Receiver<Message>);
impl Transport for Direct {
    fn read(&mut self) -> Result<Message, Box<dyn std::error::Error>> {
        Ok(self.1.recv_timeout(Duration::from_secs(30))?)
    }
    fn send(&mut self, message: Message) -> Res {
        if self.0.data(message) { Ok(()) } else { Err("direct connection closed".into()) }
    }
}

fn watched(transport: &mut dyn Transport, host: &Host, link: Option<rtc::Link>, role: u8, peer: &str) -> Res {
    if host.has("--ask") && !approve(peer) {
        host.log(&format!("DECLINED {peer}"));
        return transport.send(Message::Text("denied".into()));
    }
    host.log(&format!("CONNECTED {peer}"));
    host.viewers.fetch_add(1, SeqCst);
    let result = session(transport, host, link, role);
    host.viewers.fetch_sub(1, SeqCst);
    host.log(&format!("DISCONNECTED {peer}"));
    result
}

/// Started by double click: show the app window instead of the console.
#[cfg(any(windows, target_os = "linux"))]
fn open_window(link: String, code: String, flags: String) {
    // Without a display there is no window to open.
    if cfg!(target_os = "linux") && std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return;
    }
    std::thread::spawn(move || {
        if let Err(e) = gui::run(&link, &code, &flags) {
            show_error(&format!("The app window could not open: {e}\nInstall the Microsoft Edge WebView2 Runtime and try again."));
            std::process::exit(1);
        }
    });
}

fn power(action: Power) -> std::io::Result<()> {
    let (program, args): (&str, &[&str]) = match (action, cfg!(windows)) {
        (Power::Lock, true) => ("rundll32", &["user32.dll,LockWorkStation"]),
        (Power::Sleep, true) => ("rundll32", &["powrprof.dll,SetSuspendState", "0,1,0"]),
        (Power::Restart, true) => ("shutdown", &["/r", "/t", "5"]),
        (Power::Shutdown, true) => ("shutdown", &["/s", "/t", "5"]),
        (Power::Lock, false) => ("loginctl", &["lock-session"]),
        (Power::Sleep, false) => ("systemctl", &["suspend"]),
        (Power::Restart, false) => ("systemctl", &["reboot"]),
        (Power::Shutdown, false) => ("systemctl", &["poweroff"]),
    };
    Command::new(program).args(args).spawn().map(drop)
}

/// Asks the person at this computer. Without a way to ask, the answer is no.
#[cfg(windows)]
fn approve(peer: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SYSTEMMODAL, MB_YESNO};
    let text = windows::core::HSTRING::from(format!("Allow this viewer to connect?\n\n{peer}"));
    let style = MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_SYSTEMMODAL;
    unsafe { MessageBoxW(None, &text, windows::core::w!("Tervia Connect"), style) == IDYES }
}
#[cfg(not(windows))]
fn approve(_peer: &str) -> bool {
    eprintln!("--ask needs Windows; the viewer was declined");
    false
}

fn autostart(on: bool) -> Res {
    if !cfg!(windows) {
        return Err("auto start is only set up on Windows".into());
    }
    let key = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    let exe = format!("\"{}\"", std::env::current_exe()?.display());
    let mut command = Command::new("reg");
    if on {
        command.args(["add", key, "/v", "TerviaConnect", "/d", &exe, "/f"]);
    } else {
        command.args(["delete", key, "/v", "TerviaConnect", "/f"]);
    }
    if command.status()?.success() { Ok(()) } else { Err("could not change auto start".into()) }
}

fn serve(tcp: TcpStream, tls: Option<Arc<rustls::ServerConfig>>, host: &Arc<Host>) -> Res {
    tcp.set_read_timeout(Some(Duration::from_secs(30)))?;
    let peer = tcp.peer_addr()?;
    let local = tcp.local_addr()?.ip();
    let mut s: Box<dyn Stream> = match tls {
        Some(c) => Box::new(rustls::StreamOwned::new(rustls::ServerConnection::new(c)?, tcp)),
        None => Box::new(tcp),
    };
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = s.read(&mut chunk)?;
        if n == 0 || head.len() > 8192 {
            return Ok(());
        }
        head.extend_from_slice(&chunk[..n]);
    }
    let req = String::from_utf8_lossy(&head).into_owned();
    if !req.to_ascii_lowercase().contains("upgrade: websocket") {
        let page = include_str!("viewer.html")
            .replace("{{VERSION}}", env!("CARGO_PKG_VERSION"))
            .replace("{{REPO}}", option_env!("GITHUB_REPOSITORY").unwrap_or("YOUR_GITHUB_USERNAME/tervia-connect"));
        let (kind, body): (&str, &[u8]) = match req.split(' ').nth(1) {
            Some("/logo.png") => ("image/png", include_bytes!("logo.png")),
            Some("/links.js") => ("text/javascript", include_bytes!("links.js")),
            Some("/manifest.json") => ("application/manifest+json", include_bytes!("manifest.json")),
            _ => ("text/html; charset=utf-8", page.as_bytes()),
        };
        write!(s, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())?;
        s.write_all(body)?;
        s.flush()?;
        return Ok(());
    }
    let mut ws = tungstenite::accept(Replay { head: std::io::Cursor::new(head), inner: s }).map_err(|e| e.to_string())?;
    let first = ws.read()?;
    admit(&mut ws, first.to_text()?, host, local, &peer.to_string())
}

/// Checks the code or device token, then runs the session.
fn admit<S: Read + Write>(ws: &mut WebSocket<S>, first: &str, host: &Arc<Host>, local: std::net::IpAddr, peer: &str) -> Res {
    let allowed = !host.locked.load(SeqCst)
        && match first.strip_prefix("t ") {
            Some(token) => {
                let known = std::fs::read_to_string(host.data.join("devices")).unwrap_or_default();
                let hash = hex(&Sha256::digest(token.as_bytes()));
                known.lines().any(|l| l == hash)
            }
            // --paired-only refuses codes and passwords from new devices.
            None => !host.has("--paired-only") && host.gate.lock().map_err(|_| "lock")?.check(first),
        };
    if !allowed {
        host.log(&format!("REJECTED {peer}"));
        ws.send(Message::Text("denied".into()))?;
        return Ok(());
    }
    let role = if first.starts_with("t ") { 0 } else { host.gate.lock().map_err(|_| "lock")?.role };
    // The browser offers a direct connection first. The session then leaves this socket.
    let mut link = None;
    let offer = ws.read()?;
    if let Some(sdp) = offer.to_text()?.strip_prefix("o ") {
        let tailnet = host.tailnet.filter(|_| local.is_loopback()).unwrap_or(local);
        match rtc::start(sdp, tailnet) {
            Ok((answer, new, messages, open)) => {
                ws.send(Message::Text(format!("a {answer}")))?;
                if open.recv_timeout(Duration::from_secs(12)).is_ok() {
                    let (host, peer) = (host.clone(), format!("{peer} (direct)"));
                    std::thread::spawn(move || {
                        let mut direct = Direct(new.clone(), messages);
                        if let Err(e) = watched(&mut direct, &host, Some(new), role, &peer) {
                            eprintln!("connection closed: {e}");
                        }
                    });
                    // Wait for the browser to close its signalling socket.
                    while ws.read().is_ok() {}
                    return Ok(());
                }
                link = Some(new);
            }
            Err(e) => host.log(&format!("WEBRTC failed: {e}")),
        }
    }
    watched(ws, host, link, role, peer)
}

#[cfg_attr(not(windows), allow(unused_variables, unused_assignments))]
fn session(ws: &mut dyn Transport, host: &Host, link: Option<rtc::Link>, role: u8) -> Res {
    let view_only = host.view_only || role == 1;
    let generation = host.generation.load(SeqCst);
    let mut seen = host.chat.lock().map_err(|_| "lock")?.0;
    let mut monitors = Monitor::all()?;
    if monitors.is_empty() {
        return Err("no monitor".into());
    }
    let mut screen = 0;
    ws.send(Message::Text(format!("M {}", monitors.len())))?;
    let mut input = Enigo::new(&Settings::default())?;
    let (mut quality, mut prev) = (70u8, Vec::new());
    let mut file: Option<std::fs::File> = None;
    let mut codec = 0u8;
    let mut fps = 60u64;
    #[cfg(windows)]
    let mut desktop = host.has("--service-host").then(service::Desktop::new);
    let mut limit = 0usize;
    #[cfg(windows)]
    let mut board: Option<std::sync::mpsc::Sender<annotate::Stroke>> = None;
    #[cfg(windows)]
    let mut _curtain: Option<privacy::Curtain> = None;
    #[cfg(windows)]
    let mut voice: Option<(u32, std::sync::mpsc::SyncSender<Vec<i16>>)> = None;
    let mut rtc_on = false;
    #[cfg(windows)]
    let mut sound: Option<audio::Capture> = None;
    let mut encoder: Option<(u16, u16, u8, u8, Encoder)> = None;
    loop {
        let m = ws.read()?;
        if generation != host.generation.load(SeqCst) {
            return Ok(());
        }
        let chat = host.chat.lock().map_err(|_| "lock")?.clone();
        if chat.0 != seen {
            seen = chat.0;
            ws.send(Message::Text(format!("C {}", chat.1)))?;
        }
        if let Message::Binary(chunk) = &m {
            if let Some(f) = file.as_mut().filter(|_| !view_only) {
                f.write_all(chunk)?;
            }
            continue;
        }
        if m.is_close() {
            return Ok(());
        }
        let Some(msg) = m.to_text().ok().and_then(parse) else { continue };
        #[cfg(windows)]
        if let Some(d) = desktop.as_mut() {
            d.follow();
        }
        if let Msg::Screen(i) = msg {
            if i < monitors.len() {
                screen = i;
                prev.clear();
            }
            continue;
        }
        let monitor = &mut monitors[screen];
        match msg {
            Msg::Screen(_) => {}
            Msg::Audio(on) => {
                #[cfg(windows)]
                {
                    sound = match on.then(audio::start) {
                        Some(Ok(capture)) => Some(capture),
                        Some(Err(e)) => {
                            ws.send(Message::Text(format!("x Sound unavailable: {e}")))?;
                            None
                        }
                        None => None,
                    };
                }
                #[cfg(not(windows))]
                if on {
                    ws.send(Message::Text("x Sound needs a Windows host".into()))?;
                }
            }
            // Offers are handled before the session starts.
            Msg::Offer(_) => {}
            Msg::Rtc(on) => {
                rtc_on = on && link.is_some();
                prev.clear();
                encoder = None;
            }
            Msg::H264 => codec = 1,
            Msg::Hevc => codec = 2 * u8::from(cfg!(windows)),
            Msg::Av1 => codec = 3 * u8::from(cfg!(windows)),
            Msg::Fps(n) => fps = n.into(),
            Msg::Chat(text) => host.log(&format!("CHAT {text}")),
            Msg::Pair if view_only || role != 0 => {}
            Msg::Power(_) | Msg::Run(_) | Msg::Processes | Msg::Kill(_) | Msg::FileStart(_) | Msg::Download(_) | Msg::List | Msg::Browse(_) | Msg::MakeDir(_) | Msg::Delete(_) | Msg::Rename(..) | Msg::Print(_) | Msg::Wake(_) | Msg::Block(_) | Msg::Black(_) if role == 2 => {
                ws.send(Message::Text("x Your role does not allow this".into()))?;
            }
            Msg::Height(h) => {
                limit = h.into();
                prev.clear();
            }
            Msg::Pair => {
                let token = hex(&random::<16>()?);
                let mut list = std::fs::File::options().create(true).append(true).open(host.data.join("devices"))?;
                writeln!(list, "{}", hex(&Sha256::digest(token.as_bytes())))?;
                ws.send(Message::Text(format!("p {token}")))?;
            }
            Msg::Quality(q) => {
                quality = q;
                prev.clear();
            }
            Msg::Feedback(category, contact, message) => {
                let sent = ureq::post("https://aus-update-server.anfat-ahmed.workers.dev/v1/feedback")
                    .timeout(Duration::from_secs(10))
                    .send_json(ureq::json!({
                        "source": "com.aethryonlabs.terviaconnect", "message": message, "category": category,
                        "contact": contact, "appVersion": env!("CARGO_PKG_VERSION"),
                        "platform": std::env::consts::OS, "website": ""
                    }));
                let status = match sent {
                    Ok(r) => r.status(),
                    Err(ureq::Error::Status(code, _)) => code,
                    Err(_) => 0,
                };
                ws.send(Message::Text(format!("b {status}")))?;
            }
            Msg::Next => {
                std::thread::sleep(Duration::from_millis(1000 / fps));
                #[cfg(windows)]
                if let Some(a) = &sound {
                    let pcm = std::mem::take(&mut *a.samples.lock().map_err(|_| "lock")?);
                    if !pcm.is_empty() {
                        let mut out: Vec<u8> = [a.rate, a.channels, u16::MAX - 1, 0].iter().flat_map(|n| n.to_be_bytes()).collect();
                        out.extend(pcm.iter().flat_map(|s| s.to_le_bytes()));
                        ws.send(Message::Binary(out))?;
                    }
                }
                let img = monitor.capture_image()?;
                let (sw, sh) = (img.width() as usize, img.height() as usize);
                let raw = img.into_raw();
                let (raw, sw, sh) = match shrink(&raw, sw, sh, limit) {
                    Some(small) => small,
                    None => (raw, sw, sh),
                };
                let (w, h) = (u16::try_from(sw)?, u16::try_from(sh)?);
                let (full_w, full_h) = (w, h);
                let stride = full_w as usize * 4;
                let Some((x, y, w, h)) = dirty_rect(&prev, &raw, full_w.into(), full_h.into()) else {
                    ws.send(Message::Text("=".into()))?;
                    continue;
                };
                #[cfg(windows)]
                if link.as_ref().is_some_and(|l| l.keyframe.swap(false, SeqCst)) {
                    encoder = None;
                    prev.clear();
                }
                if codec > 0 || rtc_on {
                    let used = if rtc_on { 1 } else { codec };
                    let (ew, eh) = (full_w & !1, full_h & !1);
                    let bitrate = match quality { 0..=50 => 3_000_000, 51..=80 => 8_000_000, _ => 16_000_000 };
                    let encoded = (|| {
                        if !matches!(&encoder, Some((a, b, q, c, _)) if (*a, *b, *q, *c) == (ew, eh, quality, used)) {
                            encoder = Some((ew, eh, quality, used, Encoder::new(ew.into(), eh.into(), bitrate, used)?));
                        }
                        let nv12 = tervia_connect::to_nv12(&raw, stride, ew.into(), eh.into());
                        encoder.as_mut().map(|e| e.4.encode(&nv12)).transpose()
                    })();
                    match encoded {
                        Ok(Some((data, key))) if !data.is_empty() => {
                            if let Some(l) = link.as_ref().filter(|_| rtc_on) {
                                l.send(data);
                                ws.send(Message::Text("=".into()))?;
                                prev = raw;
                                continue;
                            }
                            let mut out: Vec<u8> = [ew, eh, u16::MAX, u16::from(key) | (u16::from(used) << 1)].iter().flat_map(|n| n.to_be_bytes()).collect();
                            out.extend(data);
                            ws.send(Message::Binary(out))?;
                            prev = raw;
                            continue;
                        }
                        // Held by the encoder: ask again without marking the frame as sent.
                        Ok(_) => {
                            ws.send(Message::Text("=".into()))?;
                            continue;
                        }
                        Err(e) => {
                            host.log(&format!("H264 unavailable, using JPEG: {e}"));
                            codec = u8::from(codec > 1);
                            rtc_on = false;
                            prev.clear();
                            ws.send(Message::Text("=".into()))?;
                            continue;
                        }
                    }
                }
                let mut part = Vec::with_capacity(w * h * 4);
                for row in raw.chunks_exact(stride).skip(y).take(h) {
                    part.extend_from_slice(&row[x * 4..(x + w) * 4]);
                }
                // Header: full width, full height, left, top. Then the JPEG of the changed area.
                let mut jpg: Vec<u8> = [full_w, full_h, x as u16, y as u16].iter().flat_map(|n| n.to_be_bytes()).collect();
                jpeg_encoder::Encoder::new(&mut jpg, quality).encode(&part, w as u16, h as u16, jpeg_encoder::ColorType::Rgba)?;
                ws.send(Message::Binary(jpg))?;
                prev = raw;
            }
            Msg::SystemInfo => ws.send(Message::Text(tools::handle(Msg::SystemInfo, host)))?,
            _ if view_only => {}
            Msg::SetClip(_) | Msg::GetClip if host.has("--no-clipboard") => ws.send(Message::Text("x Clipboard is turned off".into()))?,
            Msg::Power(_) if host.has("--no-power") => ws.send(Message::Text("x Power actions are turned off".into()))?,
            Msg::FileStart(_) | Msg::Download(_) | Msg::List | Msg::Browse(_) if host.has("--no-files") => ws.send(Message::Text("x File access is turned off".into()))?,
            m @ (Msg::MakeDir(_) | Msg::Delete(_) | Msg::Rename(..) | Msg::Run(_) | Msg::Processes | Msg::Kill(_)) => ws.send(Message::Text(tools::handle(m, host)))?,
            Msg::Black(on) => {
                #[cfg(windows)]
                {
                    _curtain = match on.then(privacy::show) {
                        Some(Ok(c)) => Some(c),
                        Some(Err(e)) => {
                            ws.send(Message::Text(format!("x Black screen failed: {e}")))?;
                            None
                        }
                        None => None,
                    };
                }
                #[cfg(not(windows))]
                if on {
                    ws.send(Message::Text("x Black screen needs a Windows host".into()))?;
                }
            }
            Msg::Draw(x, y, joined) => {
                #[cfg(windows)]
                {
                    let px = monitor.x()? + (x * monitor.width()?.saturating_sub(1) as f32) as i32;
                    let py = monitor.y()? + (y * monitor.height()?.saturating_sub(1) as f32) as i32;
                    let _ = board.get_or_insert_with(annotate::start).send(Some((px, py, joined)));
                }
                #[cfg(not(windows))]
                let _ = (x, y, joined);
            }
            Msg::ClearDrawing => {
                #[cfg(windows)]
                {
                    board = None;
                }
            }
            Msg::Print(_) if host.has("--no-files") => ws.send(Message::Text("x File access is turned off".into()))?,
            Msg::Print(name) => {
                let path = host.share.join(name);
                let mut command = if cfg!(windows) {
                    let mut c = Command::new("powershell");
                    c.args(["-NoProfile", "-Command", "Start-Process -FilePath $env:TERVIA_PRINT -Verb Print"]).env("TERVIA_PRINT", &path);
                    c
                } else {
                    let mut c = Command::new("lp");
                    c.arg(&path);
                    c
                };
                let text = if path.is_file() && command.spawn().is_ok() { "x Sent to the printer" } else { "x Could not print that file" };
                ws.send(Message::Text(text.into()))?;
            }
            Msg::Wake(mac) => {
                let sent = magic_packet(&mac).and_then(|p| {
                    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
                    socket.set_broadcast(true).ok()?;
                    socket.send_to(&p, "255.255.255.255:9").ok()
                });
                let text = if sent.is_some() { "x Wake packet sent" } else { "x Wake packet failed" };
                ws.send(Message::Text(text.into()))?;
            }
            Msg::Voice(rate, data) => {
                #[cfg(windows)]
                {
                    use base64::Engine;
                    if voice.as_ref().map(|v| v.0) != Some(rate) {
                        voice = Some((rate, speaker::start(rate)));
                    }
                    if let (Some((_, tx)), Ok(bytes)) = (&voice, base64::engine::general_purpose::STANDARD.decode(data)) {
                        let _ = tx.try_send(bytes.chunks(2).filter(|b| b.len() == 2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect());
                    }
                }
                #[cfg(not(windows))]
                let _ = (rate, data);
            }
            Msg::Block(on) => {
                #[cfg(windows)]
                if unsafe { windows::Win32::UI::Input::KeyboardAndMouse::BlockInput(on) }.is_err() {
                    ws.send(Message::Text("x Blocking local input needs the host run as administrator".into()))?;
                }
                #[cfg(not(windows))]
                if on {
                    ws.send(Message::Text("x Blocking local input needs a Windows host".into()))?;
                }
            }
            m @ (Msg::List | Msg::Browse(_)) => {
                let dir = match m {
                    Msg::Browse(d) => format!("{d}/"),
                    _ => String::new(),
                };
                let names: Vec<String> = std::fs::read_dir(host.share.join(&dir))
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter_map(|e| {
                        let kind = e.file_type().ok()?;
                        let name = e.file_name().into_string().ok()?;
                        if kind.is_dir() { Some(format!("{name}/")) } else { kind.is_file().then_some(name) }
                    })
                    .collect();
                ws.send(Message::Text(format!("L {dir}\n{}", names.join("\n"))))?;
            }
            Msg::Download(name) => {
                let path = host.share.join(&name);
                match std::fs::symlink_metadata(&path) {
                    Ok(m) if m.is_file() && m.len() <= 100_000_000 => {
                        let bytes = std::fs::read(path)?;
                        ws.send(Message::Text(format!("F {name}")))?;
                        ws.send(Message::Binary(bytes))?;
                        host.log(&format!("DOWNLOAD {name}"));
                    }
                    _ => ws.send(Message::Text("x File missing or over 100 MB".into()))?,
                }
            }
            Msg::Power(action) => {
                host.log(&format!("POWER {action:?}"));
                if let Err(e) = power(action) {
                    ws.send(Message::Text(format!("x Power action failed: {e}")))?;
                }
            }
            Msg::FileStart(name) => {
                let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).ok_or("no home folder")?;
                let path = std::path::Path::new(&home).join("Downloads").join(name);
                match std::fs::File::options().write(true).create_new(true).open(&path) {
                    Ok(f) => {
                        host.log("UPLOAD started");
                        file = Some(f);
                    }
                    Err(e) => ws.send(Message::Text(format!("x File not saved: {e}")))?,
                }
            }
            Msg::FileEnd => {
                if file.take().is_some() {
                    ws.send(Message::Text("x File saved in Downloads".into()))?;
                }
            }
            Msg::SetClip(text) => {
                if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(text)) {
                    eprintln!("clipboard: {e}");
                }
            }
            Msg::GetClip => match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                Ok(text) => ws.send(Message::Text(format!("c {text}")))?,
                Err(e) => eprintln!("clipboard: {e}"),
            },
            Msg::Move(x, y) => {
                let px = monitor.x()? + (x * monitor.width()?.saturating_sub(1) as f32) as i32;
                let py = monitor.y()? + (y * monitor.height()?.saturating_sub(1) as f32) as i32;
                input.move_mouse(px, py, Coordinate::Abs)?;
            }
            Msg::Button(b, down) => {
                let button = [Button::Left, Button::Middle, Button::Right][b as usize];
                input.button(button, dir(down))?;
            }
            Msg::Wheel(d) => input.scroll(d, Axis::Vertical)?,
            Msg::Key(k, down) => {
                if let Some(key) = key(&k) {
                    input.key(key, dir(down))?;
                }
            }
        }
    }
}

fn dir(down: bool) -> Direction {
    if down { Direction::Press } else { Direction::Release }
}

fn key(k: &str) -> Option<Key> {
    Some(match k {
        "Enter" => Key::Return,
        "Backspace" => Key::Backspace,
        "Tab" => Key::Tab,
        "Escape" => Key::Escape,
        "Space" => Key::Space,
        "Shift" => Key::Shift,
        "Control" => Key::Control,
        "Alt" => Key::Alt,
        "Meta" => Key::Meta,
        "Delete" => Key::Delete,
        "ArrowUp" => Key::UpArrow,
        "ArrowDown" => Key::DownArrow,
        "ArrowLeft" => Key::LeftArrow,
        "ArrowRight" => Key::RightArrow,
        _ => {
            let mut c = k.chars();
            let first = c.next()?;
            if c.next().is_some() {
                return None;
            }
            Key::Unicode(first)
        }
    })
}
