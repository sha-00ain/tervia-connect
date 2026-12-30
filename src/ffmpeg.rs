//! H.264 for Linux and macOS through an ffmpeg that is already installed (optional).
//! Without ffmpeg or a usable GPU encoder the host keeps sending JPEG.
use std::io::{Error, ErrorKind, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

pub struct Encoder {
    child: Child,
    input: ChildStdin,
    output: Receiver<Vec<u8>>,
}

impl Drop for Encoder {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Arguments before and after the input for one encoder.
fn arguments(name: &str) -> (&'static [&'static str], Vec<&str>) {
    let mut after = vec!["-c:v", name, "-bf", "0"];
    let before: &[&str] = match name {
        "h264_vaapi" => {
            after.splice(0..0, ["-vf", "format=nv12,hwupload"]);
            &["-vaapi_device", "/dev/dri/renderD128"]
        }
        "h264_nvenc" => {
            after.extend(["-preset", "p1", "-tune", "ull", "-zerolatency", "1", "-profile:v", "baseline"]);
            &[]
        }
        "h264_videotoolbox" => {
            after.extend(["-realtime", "1", "-profile:v", "baseline"]);
            &[]
        }
        _ => {
            after.extend(["-preset", "ultrafast", "-tune", "zerolatency", "-profile:v", "baseline"]);
            &[]
        }
    };
    (before, after)
}

impl Encoder {
    pub fn new(width: u32, height: u32, bitrate: u32, codec: u8) -> std::io::Result<Self> {
        if codec != 1 {
            return Err(Error::new(ErrorKind::Unsupported, "only H.264 here"));
        }
        // TERVIA_ENCODER forces one, for example libx264 (software).
        let forced = std::env::var("TERVIA_ENCODER").ok();
        let names: Vec<&str> = match &forced {
            Some(name) => vec![name],
            None if cfg!(target_os = "macos") => vec!["h264_videotoolbox"],
            None => vec!["h264_vaapi", "h264_nvenc"],
        };
        let mut last = Error::new(ErrorKind::NotFound, "no usable encoder");
        for name in names {
            let test = Self::spawn(name, width, height, bitrate).and_then(|mut e| {
                e.encode(&vec![128; (width * height * 3 / 2) as usize]).and_then(|(data, _)| {
                    if data.is_empty() { Err(Error::other(format!("{name} gave no output"))) } else { Ok(()) }
                })
            });
            match test {
                // A fresh process, so the first real frame is a key frame.
                Ok(()) => return Self::spawn(name, width, height, bitrate),
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn spawn(name: &str, width: u32, height: u32, bitrate: u32) -> std::io::Result<Self> {
        let (before, after) = arguments(name);
        let mut child = Command::new("ffmpeg")
            .args(["-hide_banner", "-loglevel", "error", "-probesize", "32", "-analyzeduration", "0"])
            .args(before)
            .args(["-f", "rawvideo", "-pix_fmt", "nv12", "-video_size", &format!("{width}x{height}"), "-framerate", "60", "-i", "pipe:0"])
            .args(after)
            .args(["-g", "120", "-b:v", &bitrate.to_string(), "-bsf:v", "dump_extra", "-flush_packets", "1", "-f", "h264", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let input = child.stdin.take().ok_or_else(|| Error::other("no input pipe"))?;
        let mut out = child.stdout.take().ok_or_else(|| Error::other("no output pipe"))?;
        let (tx, output) = channel();
        std::thread::spawn(move || {
            let mut buf = vec![0; 65536];
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 || tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Ok(Encoder { child, input, output })
    }

    /// Encodes one NV12 frame. The frame ends when ffmpeg has been quiet for a moment.
    pub fn encode(&mut self, nv12: &[u8]) -> std::io::Result<(Vec<u8>, bool)> {
        self.input.write_all(nv12)?;
        self.input.flush()?;
        let mut data = self.output.recv_timeout(Duration::from_secs(2)).map_err(|e| Error::other(format!("encoder: {e}")))?;
        while let Ok(more) = self.output.recv_timeout(Duration::from_millis(5)) {
            data.extend(more);
        }
        let key = data.windows(4).any(|w| w[..3] == [0, 0, 1] && w[3] & 0x1f == 5);
        Ok((data, key))
    }
}
