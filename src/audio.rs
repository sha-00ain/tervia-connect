//! System sound through WASAPI loopback (an input stream opened on the output device).
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

pub struct Capture {
    pub samples: Arc<Mutex<Vec<i16>>>,
    pub rate: u16,
    pub channels: u16,
    stop: Arc<AtomicBool>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        self.stop.store(true, SeqCst);
    }
}

pub fn start() -> Result<Capture, String> {
    let (samples, stop) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
    let (ready, wait) = channel();
    let (sink, done) = (samples.clone(), stop.clone());
    // The stream lives on its own thread, so its COM apartment does not affect the encoder.
    std::thread::spawn(move || {
        let open = || -> Result<(cpal::Stream, u16, u16), String> {
            let device = cpal::default_host().default_output_device().ok_or("no output device")?;
            let config = device.default_output_config().map_err(|e| e.to_string())?;
            if config.sample_format() != cpal::SampleFormat::F32 {
                return Err("unsupported sample format".into());
            }
            let stream = device
                .build_input_stream(
                    &config.config(),
                    move |data: &[f32], _: &cpal::InputCallbackInfo| {
                        if let Ok(mut s) = sink.lock() {
                            if s.len() > 96_000 {
                                s.clear();
                            }
                            s.extend(data.iter().map(|x| (x.clamp(-1.0, 1.0) * 32767.0) as i16));
                        }
                    },
                    |e| eprintln!("audio: {e}"),
                    None,
                )
                .map_err(|e| e.to_string())?;
            stream.play().map_err(|e| e.to_string())?;
            Ok((stream, u16::try_from(config.sample_rate().0).map_err(|_| "sample rate too high")?, config.channels()))
        };
        match open() {
            Ok((_stream, rate, channels)) => {
                let _ = ready.send(Ok((rate, channels)));
                while !done.load(SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
            }
            Err(e) => {
                let _ = ready.send(Err(e));
            }
        }
    });
    let (rate, channels) = wait.recv().map_err(|e| e.to_string())??;
    Ok(Capture { samples, rate, channels, stop })
}
