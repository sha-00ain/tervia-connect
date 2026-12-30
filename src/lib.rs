use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
pub mod h264;

/// BT.709 limited-range NV12 from RGBA. Width and height must be even.
pub fn to_nv12(rgba: &[u8], stride: usize, width: usize, height: usize) -> Vec<u8> {
    let mut out = vec![0; width * height * 3 / 2];
    let (luma, chroma) = out.split_at_mut(width * height);
    for y in 0..height {
        for x in 0..width {
            let p = &rgba[y * stride + x * 4..];
            let (r, g, b) = (i32::from(p[0]), i32::from(p[1]), i32::from(p[2]));
            luma[y * width + x] = (((47 * r + 157 * g + 16 * b + 128) >> 8) + 16) as u8;
            if y % 2 == 0 && x % 2 == 0 {
                let i = y / 2 * width + x;
                chroma[i] = (((-26 * r - 86 * g + 112 * b + 128) >> 8) + 128) as u8;
                chroma[i + 1] = (((112 * r - 102 * g - 10 * b + 128) >> 8) + 128) as u8;
            }
        }
    }
    out
}

#[derive(Debug, PartialEq)]
pub enum Msg {
    Next,
    Move(f32, f32),
    Button(u8, bool),
    Wheel(i32),
    Key(String, bool),
    Screen(usize),
    SetClip(String),
    GetClip,
    Quality(u8),
    FileStart(String),
    FileEnd,
    Feedback(String, String, String),
    Pair,
    List,
    Download(String),
    Chat(String),
    H264,
    Hevc,
    Av1,
    Fps(u8),
    Height(u16),
    Draw(f32, f32, bool),
    ClearDrawing,
    Print(String),
    Offer(String),
    Rtc(bool),
    Audio(bool),
    Power(Power),
    Browse(String),
    MakeDir(String),
    Delete(String),
    Rename(String, String),
    Run(String),
    Processes,
    Kill(u32),
    SystemInfo,
    Block(bool),
    Black(bool),
    Wake(String),
    Voice(u32, String),
}

/// A path that stays inside the shared folder.
pub fn inside(path: &str) -> bool {
    !path.contains(['\\', ':']) && path.split('/').all(|p| !p.is_empty() && !p.starts_with('.') && !p.ends_with([' ', '.']))
}

/// The six digit time-based code of RFC 6238.
pub fn totp(secret: &[u8], unix_seconds: u64) -> Option<String> {
    use hmac::{Hmac, Mac};
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(secret).ok()?;
    mac.update(&(unix_seconds / 30).to_be_bytes());
    let h = mac.finalize().into_bytes();
    let at = usize::from(h[19] & 15);
    let n = u32::from_be_bytes([h[at] & 127, h[at + 1], h[at + 2], h[at + 3]]);
    Some(format!("{:06}", n % 1_000_000))
}

/// Base32 text that authenticator apps accept as a secret.
pub fn base32(data: &[u8]) -> String {
    let bits: Vec<u8> = data.iter().flat_map(|b| (0..8).rev().map(move |i| (b >> i) & 1)).collect();
    bits.chunks(5).map(|c| b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567"[usize::from(c.iter().fold(0, |v, b| v * 2 + b) << (5 - c.len()))] as char).collect()
}

#[derive(Debug, PartialEq)]
pub enum Power {
    Lock,
    Sleep,
    Restart,
    Shutdown,
}

/// Smallest rectangle (x, y, width, height) holding every changed RGBA pixel.
pub fn dirty_rect(old: &[u8], new: &[u8], width: usize, height: usize) -> Option<(usize, usize, usize, usize)> {
    if old.len() != new.len() {
        return Some((0, 0, width, height));
    }
    let (mut x0, mut y0, mut x1, mut y1) = (width, height, 0, 0);
    for (y, (a, b)) in old.chunks_exact(width * 4).zip(new.chunks_exact(width * 4)).enumerate() {
        if a == b {
            continue;
        }
        let differs = |x: &usize| a[x * 4..x * 4 + 4] != b[x * 4..x * 4 + 4];
        x0 = x0.min((0..width).find(differs).unwrap_or(0));
        x1 = x1.max((0..width).rev().find(differs).map_or(width, |x| x + 1));
        y0 = y0.min(y);
        y1 = y + 1;
    }
    (y1 > 0).then(|| (x0, y0, x1 - x0, y1 - y0))
}

/// Keep only a plain file name, so an upload cannot leave the Downloads folder.
pub fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = base.chars().filter(|c| !c.is_control() && !"<>:\"|?*".contains(*c)).take(120).collect();
    let clean = clean.trim_matches(['.', ' ']);
    if clean.is_empty() { "file".into() } else { format!("tervia-{clean}") }
}

pub fn parse(s: &str) -> Option<Msg> {
    if let Some(text) = s.strip_prefix("c ") {
        return (text.len() <= 1_000_000).then(|| Msg::SetClip(text.to_string()));
    }
    if let Some(name) = s.strip_prefix("f ") {
        return Some(Msg::FileStart(safe_name(name)));
    }
    if let Some(body) = s.strip_prefix("b ") {
        let mut l = body.splitn(3, '\n');
        let (cat, contact, text) = (l.next()?, l.next()?, l.next()?.trim());
        let valid = ["general", "bug", "idea", "praise", "other"].contains(&cat) && (3..=2000).contains(&text.chars().count());
        return valid.then(|| Msg::Feedback(cat.into(), contact.into(), text.into()));
    }
    if let Some((kind, rest)) = s.split_once(' ') {
        let path = |p: &str| inside(p).then(|| p.to_string());
        match kind {
            "r" => return path(rest).map(Msg::Download),
            "l" => return path(rest).map(Msg::Browse),
            "md" => return path(rest).map(Msg::MakeDir),
            "rm" => return path(rest).map(Msg::Delete),
            "mv" => return rest.split_once('\n').and_then(|(a, b)| Some(Msg::Rename(path(a)?, path(b)?))),
            "print" => return path(rest).map(Msg::Print),
            "wake" => return magic_packet(rest).map(|_| Msg::Wake(rest.into())),
            "vc" => return rest.split_once(' ').and_then(|(r, d)| Some(Msg::Voice(r.parse().ok().filter(|r| (8000..=96_000).contains(r))?, (d.len() <= 40_000).then(|| d.into())?))),
            "sh" => return (rest.len() <= 2000).then(|| Msg::Run(rest.into())),
            _ => {}
        }
    }
    let mut p = s.split(' ');
    let msg = match p.next()? {
        "n" => Msg::Next,
        "g" => Msg::GetClip,
        "fe" => Msg::FileEnd,
        "p" => Msg::Pair,
        "h264" => Msg::H264,
        "hevc" => Msg::Hevc,
        "av1" => Msg::Av1,
        "clear" => Msg::ClearDrawing,
        "res" => Msg::Height(p.next()?.parse().ok().filter(|h| [0, 720, 1080].contains(h))?),
        "fps" => Msg::Fps(p.next()?.parse::<u8>().ok()?.clamp(5, 60)),
        "draw" => {
            let unit = |v: Option<&str>| v?.parse::<f32>().ok().filter(|n| (0.0..=1.0).contains(n));
            Msg::Draw(unit(p.next())?, unit(p.next())?, p.next()? == "1")
        }
        "au" => Msg::Audio(p.next()? == "on"),
        "pw" => Msg::Power(match p.next()? {
            "lock" => Power::Lock,
            "sleep" => Power::Sleep,
            "restart" => Power::Restart,
            "shutdown" => Power::Shutdown,
            _ => return None,
        }),
        "rtc" => Msg::Rtc(p.next()? == "on"),
        "l" => Msg::List,
        "ps" => Msg::Processes,
        "sys" => Msg::SystemInfo,
        "kill" => Msg::Kill(p.next()?.parse().ok().filter(|p| *p > 4)?),
        "block" => Msg::Block(p.next()? == "on"),
        "black" => Msg::Black(p.next()? == "on"),
        "q" => Msg::Quality(p.next()?.parse::<u8>().ok()?.clamp(30, 90)),
        "s" => Msg::Screen(p.next()?.parse().ok()?),
        "m" => {
            let x: f32 = p.next()?.parse().ok()?;
            let y: f32 = p.next()?.parse().ok()?;
            if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
                return None;
            }
            Msg::Move(x, y)
        }
        c @ ("d" | "u") => Msg::Button(p.next()?.parse().ok().filter(|b| *b < 3)?, c == "d"),
        "w" => Msg::Wheel(p.next()?.parse::<i32>().ok()?.clamp(-10, 10)),
        c @ ("kd" | "ku") => Msg::Key(p.next()?.to_string(), c == "kd"),
        _ => return None,
    };
    Some(msg)
}

/// Salted hash stored for the unattended password.
pub fn password_hash(salt: &str, password: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(format!("{salt}:{password}")).iter().map(|x| format!("{x:02x}")).collect()
}

/// Accepts the one-time code or the unattended password. Five wrong attempts lock for 15 minutes.
pub struct Gate {
    code: String,
    password: Option<(String, String)>,
    pub second: Option<Vec<u8>>,
    pub viewer: Option<(String, String)>,
    pub operator: Option<(String, String)>,
    /// Role of the last accepted login: 0 full, 1 view only, 2 operator.
    pub role: u8,
    fails: u32,
    until: Option<Instant>,
}

impl Gate {
    pub fn new(code: String, password: Option<(String, String)>) -> Self {
        Gate { code, password, second: None, viewer: None, operator: None, role: 0, fails: 0, until: None }
    }
    pub fn check(&mut self, attempt: &str) -> bool {
        self.check_at(attempt, Instant::now())
    }
    fn check_at(&mut self, attempt: &str, now: Instant) -> bool {
        if self.until.is_some_and(|t| now < t) {
            return false;
        }
        let ok = attempt == self.code || {
            // With two-factor on, the password is followed by a space and the current code.
            let (secret_part, factor_ok) = match &self.second {
                None => (attempt, true),
                Some(key) => {
                    let (pass, given) = attempt.rsplit_once(' ').unwrap_or((attempt, ""));
                    let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
                    (pass, [time.saturating_sub(30), time, time + 30].iter().any(|t| totp(key, *t).as_deref() == Some(given)))
                }
            };
            factor_ok && self.password.as_ref().is_some_and(|(salt, hash)| password_hash(salt, secret_part) == *hash)
        };
        let matches = |p: &Option<(String, String)>| p.as_ref().is_some_and(|(salt, hash)| password_hash(salt, attempt) == *hash);
        self.role = if ok { 0 } else if matches(&self.viewer) { 1 } else if matches(&self.operator) { 2 } else { 0 };
        let ok = ok || self.role != 0;
        self.fails = if ok { 0 } else { self.fails + 1 };
        if self.fails >= 5 {
            self.fails = 0;
            self.until = Some(now + Duration::from_secs(900));
        }
        ok
    }
}

/// Wake-on-LAN packet for an address such as AA:BB:CC:DD:EE:FF.
pub fn magic_packet(mac: &str) -> Option<Vec<u8>> {
    let bytes: Vec<u8> = mac.split([':', '-']).map(|p| u8::from_str_radix(p, 16).ok().filter(|_| p.len() == 2)).collect::<Option<_>>()?;
    (bytes.len() == 6).then(|| [vec![0xff; 6], bytes.repeat(16)].concat())
}

/// Shrinks an RGBA picture to the given height, keeping even dimensions.
pub fn shrink(rgba: &[u8], width: usize, height: usize, target: usize) -> Option<(Vec<u8>, usize, usize)> {
    if target == 0 || height <= target {
        return None;
    }
    let (w, h) = ((width * target / height) & !1, target & !1);
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            let at = (y * height / h * width + x * width / w) * 4;
            out.extend_from_slice(&rgba[at..at + 4]);
        }
    }
    Some((out, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_and_rejects() {
        assert_eq!(parse("m 0.5 1"), Some(Msg::Move(0.5, 1.0)));
        assert_eq!(parse("kd Enter"), Some(Msg::Key("Enter".into(), true)));
        assert_eq!(parse("m 2 0"), None);
        assert_eq!(parse("d 9"), None);
    }
    #[test]
    fn clipboard_keeps_spaces_and_lines() {
        assert_eq!(parse("c a  b\nc"), Some(Msg::SetClip("a  b\nc".into())));
        assert_eq!(parse("s 1"), Some(Msg::Screen(1)));
        assert_eq!(parse("s -1"), None);
    }
    #[test]
    fn uploads_and_feedback_are_validated() {
        assert_eq!(safe_name("../../a.txt"), "tervia-a.txt");
        assert_eq!(safe_name("C:\\x\\.."), "file");
        assert!(parse("b bug\n\nit broke").is_some());
        assert_eq!(parse("b bug\n\nno"), None);
    }
    #[test]
    fn download_cannot_leave_share() {
        assert_eq!(parse("r a b.txt"), Some(Msg::Download("a b.txt".into())));
        assert_eq!(parse("r ../x"), None);
        assert_eq!(parse("r C:x"), None);
    }
    #[test]
    fn finds_only_changed_area() {
        let a = vec![0u8; 4 * 4 * 3];
        let mut b = a.clone();
        assert_eq!(dirty_rect(&a, &b, 4, 3), None);
        b[(4 + 2) * 4] = 1;
        b[(2 * 4 + 1) * 4] = 1;
        assert_eq!(dirty_rect(&a, &b, 4, 3), Some((1, 1, 2, 2)));
    }
    #[test]
    fn nv12_black_and_white() {
        assert_eq!(to_nv12(&[0; 16], 8, 2, 2), [16, 16, 16, 16, 128, 128]);
        assert_eq!(to_nv12(&[255; 16], 8, 2, 2), [235, 235, 235, 235, 128, 128]);
    }
    #[test]
    fn totp_matches_rfc_and_paths_stay_inside() {
        assert_eq!(totp(b"12345678901234567890", 59).as_deref(), Some("287082"));
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert!(inside("a/b c.txt"));
        assert!(!inside("../x") && !inside("a//b") && !inside("/etc") && !inside("C:x"));
    }
    #[test]
    fn gate_locks() {
        let mut g = Gate::new("123".into(), Some(("s".into(), password_hash("s", "long password"))));
        assert!(g.check("123"));
        for _ in 0..5 {
            assert!(!g.check("0"));
        }
        assert!(!g.check("123"));
        let later = Instant::now() + Duration::from_secs(901);
        assert!(g.check_at("long password", later));
    }
    #[test]
    fn wake_packet() {
        assert_eq!(magic_packet("aa:bb:cc:dd:ee:ff").map(|p| p.len()), Some(102));
        assert_eq!(magic_packet("aa:bb"), None);
    }
}

