//! WebRTC video sender: ICE, DTLS and SRTP through str0m over one UDP socket.
use std::io::ErrorKind;
use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::Message;
use str0m::change::SdpOffer;
use str0m::channel::ChannelId;
use str0m::format::Codec;
use str0m::media::{MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc};

const CHUNK: usize = 16_000;

enum Out {
    Video(Vec<u8>),
    Data(Message),
}

#[derive(Clone)]
pub struct Link {
    out: SyncSender<Out>,
    pub keyframe: Arc<AtomicBool>,
}

impl Link {
    /// Queues an Annex B frame. A full queue drops it and asks for a new key frame.
    pub fn send(&self, frame: Vec<u8>) {
        if self.out.try_send(Out::Video(frame)).is_err() {
            self.keyframe.store(true, SeqCst);
        }
    }
    /// Sends a protocol message over the data channel, waiting if it is busy.
    pub fn data(&self, message: Message) -> bool {
        self.out.send(Out::Data(message)).is_ok()
    }
}

/// Asks a public STUN server which address this socket has on the internet.
fn public_address(socket: &UdpSocket) -> Option<SocketAddr> {
    let server = "stun.cloudflare.com:3478".to_socket_addrs().ok()?.find(SocketAddr::is_ipv4)?;
    let mut request = [0u8; 20];
    request[1] = 1; // binding request
    request[4..8].copy_from_slice(&[0x21, 0x12, 0xa4, 0x42]);
    getrandom::getrandom(&mut request[8..]).ok()?;
    socket.set_read_timeout(Some(Duration::from_millis(700))).ok()?;
    socket.send_to(&request, server).ok()?;
    let mut reply = [0u8; 512];
    let (n, _) = socket.recv_from(&mut reply).ok()?;
    let mut at = 20;
    while at + 12 <= n && reply[8..20] == request[8..] {
        let (kind, len) = (u16::from_be_bytes([reply[at], reply[at + 1]]), usize::from(u16::from_be_bytes([reply[at + 2], reply[at + 3]])));
        if kind == 0x20 && reply[at + 5] == 1 {
            let port = u16::from_be_bytes([reply[at + 6] ^ 0x21, reply[at + 7] ^ 0x12]);
            let ip: [u8; 4] = std::array::from_fn(|i| reply[at + 8 + i] ^ request[4 + i]);
            return Some(SocketAddr::from((ip, port)));
        }
        at += 4 + len.div_ceil(4) * 4;
    }
    None
}

/// Answers the browser's offer. The receiver yields data channel messages, and `open`
/// fires once the channel is ready. Dropping every Link stops the media thread.
#[allow(clippy::type_complexity)]
pub fn start(offer: &str, ip: IpAddr) -> Result<(String, Link, Receiver<Message>, Receiver<()>), Box<dyn std::error::Error>> {
    let socket = UdpSocket::bind((ip, 0))?;
    let local = socket.local_addr()?;
    let mut rtc = Rtc::new(Instant::now());
    rtc.add_local_candidate(Candidate::host(local, "udp")?);
    if !ip.is_loopback() {
        if let Some(public) = public_address(&socket).filter(|p| *p != local) {
            rtc.add_local_candidate(Candidate::server_reflexive(public, local, "udp")?);
        }
    }
    let answer = rtc.sdp_api().accept_offer(SdpOffer::from_sdp_string(offer)?)?.to_sdp_string();
    let (out, queue) = sync_channel(4);
    let (incoming, messages) = channel();
    let (opened, open) = channel();
    let keyframe = Arc::new(AtomicBool::new(false));
    let flag = keyframe.clone();
    std::thread::spawn(move || {
        if let Err(e) = drive(rtc, &socket, &queue, &flag, &incoming, &opened) {
            eprintln!("webrtc: {e}");
        }
    });
    Ok((answer, Link { out, keyframe }, messages, open))
}

fn drive(mut rtc: Rtc, socket: &UdpSocket, queue: &Receiver<Out>, keyframe: &AtomicBool, incoming: &Sender<Message>, opened: &Sender<()>) -> Result<(), Box<dyn std::error::Error>> {
    let started = Instant::now();
    let local = socket.local_addr()?;
    let mut video: Option<Mid> = None;
    let mut data: Option<ChannelId> = None;
    // Chunks to send and the message being received. First byte: 1 = last chunk, 2 = text.
    let mut pending: VecDeque<Vec<u8>> = VecDeque::new();
    let mut partial = Vec::new();
    let mut buf = [0u8; 2000];
    while rtc.is_alive() {
        if let Some(mut channel) = data.and_then(|id| rtc.channel(id)) {
            while let Some(chunk) = pending.front() {
                if !channel.write(true, chunk)? {
                    break;
                }
                pending.pop_front();
            }
        }
        let deadline = loop {
            match rtc.poll_output()? {
                Output::Timeout(t) => break t,
                Output::Transmit(t) => {
                    // A send can fail for one unreachable candidate pair. ICE handles that.
                    let _ = socket.send_to(&t.contents, t.destination);
                }
                Output::Event(Event::MediaAdded(m)) => video = Some(m.mid),
                Output::Event(Event::KeyframeRequest(_)) => keyframe.store(true, SeqCst),
                Output::Event(Event::ChannelOpen(id, _)) => {
                    data = Some(id);
                    let _ = opened.send(());
                }
                Output::Event(Event::ChannelData(d)) => {
                    if let Some((&flags, rest)) = d.data.split_first() {
                        partial.extend_from_slice(rest);
                        if partial.len() > 2_000_000 {
                            return Err("message too large".into());
                        }
                        if flags & 1 != 0 {
                            let whole = std::mem::take(&mut partial);
                            let message = if flags & 2 != 0 { Message::Text(String::from_utf8(whole)?) } else { Message::Binary(whole) };
                            if incoming.send(message).is_err() {
                                return Ok(());
                            }
                        }
                    }
                }
                Output::Event(Event::ChannelClose(_) | Event::IceConnectionStateChange(IceConnectionState::Disconnected)) => return Ok(()),
                Output::Event(_) => {}
            }
        };
        // Take the next item only when the previous message has been handed over.
        if pending.is_empty() {
            match queue.try_recv() {
                Ok(Out::Video(frame)) => {
                    if let Some(writer) = video.and_then(|mid| rtc.writer(mid)) {
                        let pt = writer.payload_params().find(|p| p.spec().codec == Codec::H264).map(|p| p.pt());
                        if let Some(pt) = pt {
                            let now = Instant::now();
                            let time = MediaTime::from_90khz((now.duration_since(started).as_micros() * 9 / 100) as u64);
                            writer.write(pt, now, time, frame)?;
                            continue;
                        }
                    }
                }
                Ok(Out::Data(message)) => {
                    let (kind, bytes) = match &message {
                        Message::Text(t) => (2, t.as_bytes()),
                        Message::Binary(b) => (0, b.as_slice()),
                        _ => continue,
                    };
                    let mut chunks = bytes.chunks(CHUNK).peekable();
                    while let Some(part) = chunks.next() {
                        let mut chunk = vec![kind | u8::from(chunks.peek().is_none())];
                        chunk.extend_from_slice(part);
                        pending.push_back(chunk);
                    }
                    continue;
                }
                Err(TryRecvError::Disconnected) => return Ok(()),
                Err(TryRecvError::Empty) => {}
            }
        }
        let wait = deadline.saturating_duration_since(Instant::now()).clamp(Duration::from_millis(1), Duration::from_millis(5));
        socket.set_read_timeout(Some(wait))?;
        match socket.recv_from(&mut buf) {
            Ok((n, source)) => {
                if let Ok(contents) = buf[..n].try_into() {
                    let receive = Receive { proto: Protocol::Udp, source, destination: local, contents };
                    // Late STUN replies are not part of the session.
                    let input = Input::Receive(Instant::now(), receive);
                    if rtc.accepts(&input) {
                        rtc.handle_input(input)?;
                    }
                }
            }
            // Windows reports an ICMP "port unreachable" as ConnectionReset.
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::ConnectionReset) => {}
            Err(e) => return Err(e.into()),
        }
        rtc.handle_input(Input::Timeout(Instant::now()))?;
    }
    Ok(())
}
