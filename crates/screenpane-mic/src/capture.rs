// SPDX-License-Identifier: AGPL-3.0-or-later
//! Where the microphone's sound comes from: PipeWire through `parec` (its PulseAudio side), 10 ms at a time.
//!
//! `parec` records the default source, so SteamOS's microphone processing (noise suppression, echo cancellation)
//! applies while it runs, and a headset chosen in the system settings is used (ADR 0010).

use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use crossbeam_channel::{Receiver, RecvTimeoutError, bounded};

use crate::proto::{FRAME_SAMPLES, SAMPLE_RATE};

/// A source of 10 ms frames of 48 kHz mono sound.
pub trait Source: Send {
    /// The next frame; None if none came within `timeout`. An error: the source is finished.
    fn frame(&mut self, timeout: Duration) -> Result<Option<[i16; FRAME_SAMPLES]>>;
}

/// The microphone. Recording stops when it is dropped.
pub struct Parec {
    child: Child,
    frames: Receiver<Result<[i16; FRAME_SAMPLES], String>>,
}

impl Parec {
    pub fn start() -> Result<Self> {
        let mut child = Command::new("parec")
            .args(["--raw", "--format=s16le", "--channels=1", "--latency-msec=10", "--process-time-msec=10",
                "--client-name=ScreenPane", "--stream-name=Microphone to the Mac"])
            .arg(format!("--rate={SAMPLE_RATE}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("starting parec (the microphone recorder)")?;
        let mut out = child.stdout.take().context("parec has no output")?;
        let mut errors = child.stderr.take().context("parec has no error output")?;
        // About half a second: if the sender stalls longer, old sound is dropped.
        let (tx, frames) = bounded(50);
        std::thread::Builder::new().name("mic-capture".into()).spawn(move || {
            let mut bytes = [0u8; FRAME_SAMPLES * 2];
            while out.read_exact(&mut bytes).is_ok() {
                let mut frame = [0i16; FRAME_SAMPLES];
                for (s, b) in frame.iter_mut().zip(bytes.as_chunks::<2>().0) {
                    *s = i16::from_le_bytes(*b);
                }
                if matches!(tx.try_send(Ok(frame)), Err(crossbeam_channel::TrySendError::Disconnected(_))) {
                    return;
                }
            }
            let mut why = String::new();
            let _ = errors.read_to_string(&mut why);
            let why = why.trim();
            let _ = tx.send(Err(if why.is_empty() { "the recorder ended".to_owned() } else { why.to_owned() }));
        })?;
        Ok(Self { child, frames })
    }
}

impl Source for Parec {
    fn frame(&mut self, timeout: Duration) -> Result<Option<[i16; FRAME_SAMPLES]>> {
        match self.frames.recv_timeout(timeout) {
            Ok(Ok(frame)) => Ok(Some(frame)),
            Ok(Err(why)) => Err(anyhow!("{why}")),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(anyhow!("the recorder ended")),
        }
    }
}

impl Drop for Parec {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A test tone instead of the microphone, at the speed of real time.
pub struct Tone {
    hz: f32,
    amplitude: f32,
    sample: u64,
    start: Instant,
}

impl Tone {
    pub fn new(hz: f32, amplitude: f32) -> Self {
        Self { hz, amplitude, sample: 0, start: Instant::now() }
    }
}

impl Source for Tone {
    fn frame(&mut self, timeout: Duration) -> Result<Option<[i16; FRAME_SAMPLES]>> {
        // The frame is ready when its last sample would have been recorded.
        let end = self.sample + FRAME_SAMPLES as u64;
        let due = self.start + Duration::from_micros(end * 1_000_000 / u64::from(SAMPLE_RATE));
        let wait = due.saturating_duration_since(Instant::now());
        if wait > timeout {
            std::thread::sleep(timeout);
            return Ok(None);
        }
        std::thread::sleep(wait);
        let mut frame = [0i16; FRAME_SAMPLES];
        for (i, s) in frame.iter_mut().enumerate() {
            let t = (self.sample + i as u64) as f64 / f64::from(SAMPLE_RATE);
            let v = (std::f64::consts::TAU * f64::from(self.hz) * t).sin() as f32;
            *s = (v * self.amplitude * f32::from(i16::MAX)) as i16;
        }
        self.sample = end;
        Ok(Some(frame))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone_comes_in_real_time() {
        let mut tone = Tone::new(1000.0, 0.5);
        let start = Instant::now();
        let mut loudest = 0;
        for _ in 0..10 {
            let f = tone.frame(Duration::from_millis(100)).unwrap().expect("a frame");
            loudest = loudest.max(f.iter().map(|s| s.unsigned_abs()).max().unwrap());
        }
        assert!(start.elapsed() >= Duration::from_millis(99), "{:?}", start.elapsed());
        assert!((16_000..=16_384).contains(&loudest), "{loudest}");
    }
}
