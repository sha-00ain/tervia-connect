//! Byte relay for hosts behind NAT. TLS stays end to end: the relay cannot read the session.
use std::io::{ErrorKind, Read};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let key = std::env::var("TERVIA_RELAY_KEY").unwrap_or_default();
    if args.len() != 2 || key.len() < 16 {
        eprintln!("usage: TERVIA_RELAY_KEY=<16+ chars> tervia-relay <viewer ip:port> <host ip:port>");
        std::process::exit(2);
    }
    let viewers = TcpListener::bind(&args[0])?;
    let hosts = TcpListener::bind(&args[1])?;
    let (tx, rx) = channel();
    let expected = format!("{key}\n").into_bytes();
    std::thread::spawn(move || {
        for mut s in hosts.incoming().flatten() {
            let (tx, expected) = (tx.clone(), expected.clone());
            std::thread::spawn(move || {
                let mut got = vec![0; expected.len()];
                let ok = s.set_read_timeout(Some(Duration::from_secs(5))).is_ok() && s.read_exact(&mut got).is_ok();
                if ok && got == expected && s.set_read_timeout(None).is_ok() {
                    let _ = tx.send(s);
                }
            });
        }
    });
    let rx = Arc::new(Mutex::new(rx));
    for viewer in viewers.incoming().flatten() {
        let rx = rx.clone();
        std::thread::spawn(move || {
            if let Some(host) = idle_host(&rx) {
                pipe(viewer, host);
            }
        });
    }
    Ok(())
}

fn idle_host(rx: &Mutex<Receiver<TcpStream>>) -> Option<TcpStream> {
    let rx = rx.lock().ok()?;
    loop {
        let s = rx.recv_timeout(Duration::from_secs(10)).ok()?;
        s.set_nonblocking(true).ok()?;
        let alive = matches!(s.peek(&mut [0]), Err(e) if e.kind() == ErrorKind::WouldBlock);
        if alive && s.set_nonblocking(false).is_ok() {
            return Some(s);
        }
    }
}

fn pipe(a: TcpStream, b: TcpStream) {
    let (Ok(mut a2), Ok(mut b2)) = (a.try_clone(), b.try_clone()) else { return };
    let (mut a, mut b) = (a, b);
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut a2, &mut b2);
        let _ = b2.shutdown(Shutdown::Both);
    });
    let _ = std::io::copy(&mut b, &mut a);
    let _ = a.shutdown(Shutdown::Both);
}
