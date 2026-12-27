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
    Offer(String),
    Rtc(bool),
    Audio(bool),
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
    if let Some(name) = s.strip_prefix("r ") {
        let plain = !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':']);
        return plain.then(|| Msg::Download(name.into()));
    }
    if let Some(text) = s.strip_prefix("say ") {
        let text: String = text.chars().filter(|c| !c.is_control()).take(500).collect();
        return Some(Msg::Chat(text));
    }
    if let Some(sdp) = s.strip_prefix("o ") {
        return (sdp.len() <= 20_000).then(|| Msg::Offer(sdp.into()));
    }
    let mut p = s.split(' ');
    let msg = match p.next()? {
        "n" => Msg::Next,
        "g" => Msg::GetClip,
        "fe" => Msg::FileEnd,
        "p" => Msg::Pair,
        "h264" => Msg::H264,
        "au" => Msg::Audio(p.next()? == "on"),
        "rtc" => Msg::Rtc(p.next()? == "on"),
        "l" => Msg::List,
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

/// One-time code check that locks after five wrong attempts.
pub struct Gate {
    code: String,
    fails: u32,
}

impl Gate {
    pub fn new(code: String) -> Self {
        Gate { code, fails: 0 }
    }
    pub fn check(&mut self, attempt: &str) -> bool {
        if self.fails >= 5 {
            return false;
        }
        let ok = attempt == self.code;
        if !ok {
            self.fails += 1;
        }
        ok
    }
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
    fn gate_locks() {
        let mut g = Gate::new("123".into());
        assert!(g.check("123"));
        for _ in 0..5 {
            assert!(!g.check("0"));
        }
        assert!(!g.check("123"));
    }
}
