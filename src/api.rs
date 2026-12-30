//! Local automation API on 127.0.0.1, protected by a token: status, lock, unlock, disconnect.
use super::{Host, SeqCst};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::Duration;

pub fn start(port: u16, host: Arc<Host>) -> Result<(), Box<dyn std::error::Error>> {
    let token = super::hex(&super::random::<16>()?);
    std::fs::write(host.data.join("api-token"), &token)?;
    let listener = TcpListener::bind(("127.0.0.1", port))?;
    println!("API on http://127.0.0.1:{port} (token in the api-token file)");
    std::thread::spawn(move || {
        for mut s in listener.incoming().flatten() {
            let mut buf = [0u8; 2048];
            let n = s.set_read_timeout(Some(Duration::from_secs(2))).and_then(|()| s.read(&mut buf)).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]);
            let authorised = request.lines().any(|l| l.strip_prefix("Authorization: Bearer ") == Some(token.as_str()));
            let mut words = request.split_whitespace();
            let (status, body) = match (authorised, words.next(), words.next()) {
                (false, ..) => ("401 Unauthorized", String::new()),
                (_, Some("GET"), Some("/status")) => ("200 OK", serde_json::json!({
                    "version": env!("CARGO_PKG_VERSION"), "viewers": host.viewers.load(SeqCst), "locked": host.locked.load(SeqCst)
                }).to_string()),
                (_, Some("POST"), Some(action @ ("/lock" | "/unlock" | "/disconnect"))) => {
                    if action != "/disconnect" {
                        host.locked.store(action == "/lock", SeqCst);
                    }
                    if action != "/unlock" {
                        host.generation.fetch_add(1, SeqCst);
                    }
                    ("200 OK", "{}".into())
                }
                _ => ("404 Not Found", String::new()),
            };
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    Ok(())
}
