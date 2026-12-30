//! Plays the viewer's microphone (16-bit mono PCM) on this computer.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};

/// Starts a player for audio at `rate`. It stops when the sender is dropped.
pub fn start(rate: u32) -> SyncSender<Vec<i16>> {
    let (tx, rx) = sync_channel::<Vec<i16>>(32);
    std::thread::spawn(move || {
        let queue = Arc::new(Mutex::new(VecDeque::<i16>::new()));
        let source = queue.clone();
        let open = || -> Option<cpal::Stream> {
            let device = cpal::default_host().default_output_device()?;
            let config = device.default_output_config().ok()?.config();
            let (channels, step) = (usize::from(config.channels), f64::from(rate) / f64::from(config.sample_rate.0));
            let mut at = 0.0f64;
            let stream = device
                .build_output_stream(
                    &config,
                    move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                        let Ok(mut q) = source.lock() else { return };
                        for frame in out.chunks_mut(channels) {
                            frame.fill(q.front().map_or(0.0, |s| f32::from(*s) / 32768.0));
                            at += step;
                            while at >= 1.0 {
                                q.pop_front();
                                at -= 1.0;
                            }
                        }
                    },
                    |e| eprintln!("speaker: {e}"),
                    None,
                )
                .ok()?;
            stream.play().ok()?;
            Some(stream)
        };
        let Some(_stream) = open() else { return };
        for chunk in rx {
            if let Ok(mut q) = queue.lock() {
                if q.len() > 48_000 {
                    q.clear();
                }
                q.extend(chunk);
            }
        }
    });
    tx
}
