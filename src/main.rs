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
use tervia_connect::{dirty_rect, parse, Gate, Msg};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};
use xcap::Monitor;

type Res = Result<(), Box<dyn std::error::Error>>;

#[cfg_attr(not(windows), allow(dead_code))]
mod rtc;

#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod tray;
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
    tailnet: Option<std::net::IpAddr>,
}

impl Host {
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
    show("hardware H.264", tervia_connect::h264::Encoder::new(1280, 720, 8_000_000)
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

fn main() -> Res {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let view_only = args.iter().any(|a| a == "--view-only");
    let addr = args.iter().find(|a| !a.starts_with("--")).map_or("127.0.0.1:7443", |a| a.as_str());
    if args.iter().any(|a| a == "--install-virtual-display") {
        #[cfg(windows)]
        return vdd::install().map_err(|e| format!("{e} (run as administrator)").into());
        #[cfg(not(windows))]
        return Err("the virtual display is only available on Windows".into());
    }
    // A build made with TERVIA_CLOUD uses it when no address or mode is given.
    let cloud = args.iter().find_map(|a| a.strip_prefix("--cloud=")).or_else(|| option_env!("TERVIA_CLOUD").filter(|u| !u.is_empty() && args.iter().all(|a| a == "--view-only")));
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
    let https = relay.is_some() || args.iter().any(|a| a == "--https") || !(host_name.starts_with("127.") || host_name == "localhost");

    let home = PathBuf::from(std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).ok_or("no home folder")?);
    let (data, share) = (home.join(".tervia"), home.join("Downloads").join("TerviaShare"));
    std::fs::create_dir_all(&data)?;
    std::fs::create_dir_all(&share)?;
    let tls = if https { Some(tls_config(&data, &host_name.replace(':', "-"))?) } else { None };

    let code = format!("{:08}", u32::from_le_bytes(random()?) % 100_000_000);
    println!("Developed by: Aethryon Labs\nDeveloper: Md. Shakil Hossain");
    println!("Tervia Connect: {}://{addr}\nOne-time code: {code}", if https { "https" } else { "http" });
    println!("Type then Enter: k = disconnect all and lock, u = unlock, r = forget paired devices, say <text> = chat");

    let host = Arc::new(Host { gate: Mutex::new(Gate::new(code)), view_only, locked: false.into(), generation: 0.into(), data, share, chat: Mutex::default(), viewers: 0.into(), tailnet });
    if tailnet.is_some() {
        serve_on_tailnet(addr)?;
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
        println!("Scan with your phone, or open: {base}/#{id}");
        if let Ok(qr) = qrcode::QrCode::new(format!("{base}/#{id}")) {
            println!("{}", qr.render::<qrcode::render::unicode::Dense1x2>().build());
        }
        let url = format!("{}/ws/host/{id}?key={key}", base.replacen("http", "ws", 1));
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
    for stream in TcpListener::bind(addr)?.incoming().flatten() {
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

fn watched(transport: &mut dyn Transport, host: &Host, link: Option<rtc::Link>, peer: &str) -> Res {
    host.log(&format!("CONNECTED {peer}"));
    host.viewers.fetch_add(1, SeqCst);
    let result = session(transport, host, link);
    host.viewers.fetch_sub(1, SeqCst);
    host.log(&format!("DISCONNECTED {peer}"));
    result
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
            None => host.gate.lock().map_err(|_| "lock")?.check(first),
        };
    if !allowed {
        host.log(&format!("REJECTED {peer}"));
        ws.send(Message::Text("denied".into()))?;
        return Ok(());
    }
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
                        if let Err(e) = watched(&mut direct, &host, Some(new), &peer) {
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
    watched(ws, host, link, peer)
}

#[cfg_attr(not(windows), allow(unused_variables, unused_assignments))]
fn session(ws: &mut dyn Transport, host: &Host, link: Option<rtc::Link>) -> Res {
    let view_only = host.view_only;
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
    let mut h264 = false;
    let mut rtc_on = false;
    #[cfg(windows)]
    let mut sound: Option<audio::Capture> = None;
    #[cfg(windows)]
    let mut encoder: Option<(u16, u16, u8, tervia_connect::h264::Encoder)> = None;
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
                rtc_on = on && cfg!(windows) && link.is_some();
                prev.clear();
                #[cfg(windows)]
                {
                    encoder = None;
                }
            }
            Msg::H264 => h264 = cfg!(windows),
            Msg::Chat(text) => host.log(&format!("CHAT {text}")),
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
                std::thread::sleep(Duration::from_millis(15));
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
                let (w, h) = (u16::try_from(img.width())?, u16::try_from(img.height())?);
                let (full_w, full_h) = (w, h);
                let stride = full_w as usize * 4;
                let Some((x, y, w, h)) = dirty_rect(&prev, img.as_raw(), full_w.into(), full_h.into()) else {
                    ws.send(Message::Text("=".into()))?;
                    continue;
                };
                #[cfg(windows)]
                if link.as_ref().is_some_and(|l| l.keyframe.swap(false, SeqCst)) {
                    encoder = None;
                    prev.clear();
                }
                #[cfg(windows)]
                if h264 || rtc_on {
                    let (ew, eh) = (full_w & !1, full_h & !1);
                    let bitrate = match quality { 0..=50 => 3_000_000, 51..=80 => 8_000_000, _ => 16_000_000 };
                    let encoded = (|| {
                        if !matches!(&encoder, Some((a, b, q, _)) if (*a, *b, *q) == (ew, eh, quality)) {
                            encoder = Some((ew, eh, quality, tervia_connect::h264::Encoder::new(ew.into(), eh.into(), bitrate)?));
                        }
                        let nv12 = tervia_connect::to_nv12(img.as_raw(), stride, ew.into(), eh.into());
                        encoder.as_mut().map(|e| e.3.encode(&nv12)).transpose()
                    })();
                    match encoded {
                        Ok(Some((data, key))) if !data.is_empty() => {
                            if let Some(l) = link.as_ref().filter(|_| rtc_on) {
                                l.send(data);
                                ws.send(Message::Text("=".into()))?;
                                prev = img.into_raw();
                                continue;
                            }
                            let mut out: Vec<u8> = [ew, eh, u16::MAX, u16::from(key)].iter().flat_map(|n| n.to_be_bytes()).collect();
                            out.extend(data);
                            ws.send(Message::Binary(out))?;
                            prev = img.into_raw();
                            continue;
                        }
                        // Held by the encoder: ask again without marking the frame as sent.
                        Ok(_) => {
                            ws.send(Message::Text("=".into()))?;
                            continue;
                        }
                        Err(e) => {
                            host.log(&format!("H264 unavailable, using JPEG: {e}"));
                            h264 = false;
                            rtc_on = false;
                            prev.clear();
                            ws.send(Message::Text("=".into()))?;
                            continue;
                        }
                    }
                }
                let mut part = Vec::with_capacity(w * h * 4);
                for row in img.as_raw().chunks_exact(stride).skip(y).take(h) {
                    part.extend_from_slice(&row[x * 4..(x + w) * 4]);
                }
                // Header: full width, full height, left, top. Then the JPEG of the changed area.
                let mut jpg: Vec<u8> = [full_w, full_h, x as u16, y as u16].iter().flat_map(|n| n.to_be_bytes()).collect();
                jpeg_encoder::Encoder::new(&mut jpg, quality).encode(&part, w as u16, h as u16, jpeg_encoder::ColorType::Rgba)?;
                ws.send(Message::Binary(jpg))?;
                prev = img.into_raw();
            }
            _ if view_only => {}
            Msg::List => {
                let names: Vec<String> = std::fs::read_dir(&host.share)?
                    .flatten()
                    .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
                    .filter_map(|e| e.file_name().into_string().ok())
                    .collect();
                ws.send(Message::Text(format!("L {}", names.join("\n"))))?;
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
