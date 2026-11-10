//! Microphone capture for speech to text (editor/core/src/dictation.rs): open an input, collect
//! what it hears as mono 16 kHz, and write it as a WAV for the speech model. This is not the take
//! recorder: no transport, no latency compensation, no monitoring, and nothing in the song.

use crate::input::ChannelMap;
use crate::latency::LatencyState;
use crate::ring::{Chunk, FrameConsumer};
use crate::stream::{InputOptions, InputStream};
use std::path::Path;

/// The rate the speech model reads.
pub const RATE: u32 = 16_000;
/// A clip is cut off here; the capture holds this much.
pub const MAX_SECONDS: usize = 120;

/// An open input collecting into a ring.
pub struct Capture {
    stream: InputStream,
    ring: FrameConsumer,
}

impl Capture {
    /// Open `device` (`None`: the default input) and start collecting its first channel.
    pub fn start(device: Option<String>) -> Result<Capture, String> {
        let mut o = InputOptions::new(RATE);
        o.device = device;
        o.channels = ChannelMap::Mono(0);
        o.ring_seconds = MAX_SECONDS as f64;
        let mut stream = InputStream::open(&o, LatencyState::new(RATE as f64))?;
        let ring = stream.capture.take().ok_or("The sound input gave no capture.")?;
        Ok(Capture { stream, ring })
    }

    /// Close the input and return everything it heard, mono at `RATE`.
    pub fn finish(self) -> Vec<f32> {
        let Capture { stream, mut ring } = self;
        drop(stream);
        drain(&mut ring)
    }
}

/// Every frame waiting in `ring` as mono (the ring holds the one channel on both sides). A stretch
/// the ring dropped is left out.
pub fn drain(ring: &mut FrameConsumer) -> Vec<f32> {
    let mut out = Vec::with_capacity(ring.available());
    let mut buf = vec![0.0f32; 8192];
    loop {
        match ring.read(&mut buf) {
            Chunk::Frames(n) => out.extend(buf[..n * 2].chunks_exact(2).map(|f| f[0])),
            Chunk::Gap(_) => {}
            Chunk::Empty => return out,
        }
    }
}

/// Seconds of audio in `samples`.
pub fn seconds(samples: &[f32]) -> f64 {
    samples.len() as f64 / RATE as f64
}

/// The loudest sample, 0 to 1 (and over, for a clipped one).
pub fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |m, s| m.max(s.abs()))
}

/// Write `samples` as a 16-bit mono WAV at `RATE`.
pub fn write_wav(path: &Path, samples: &[f32]) -> Result<(), String> {
    let spec = hound::WavSpec { channels: 1, sample_rate: RATE, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    for s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * 32767.0).round() as i16).map_err(|e| e.to_string())?;
    }
    w.finalize().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ring::frame_ring;

    #[test]
    fn drain_returns_the_one_channel_and_skips_a_dropped_stretch() {
        let (mut p, mut c, _) = frame_ring(4);
        // 4 frames fit; the next 2 are dropped; then the reader makes room and 2 more get in
        assert_eq!(p.push(&[0.1, 0.1, 0.2, 0.2, 0.3, 0.3, 0.4, 0.4]), 4);
        assert_eq!(p.push(&[0.5, 0.5, 0.6, 0.6]), 0);
        let mut first = [0.0f32; 4];
        assert_eq!(c.read(&mut first), Chunk::Frames(2));
        assert_eq!(p.push(&[0.7, 0.7, 0.8, 0.8]), 2);
        assert_eq!(drain(&mut c), vec![0.3, 0.4, 0.7, 0.8]);
        assert_eq!(drain(&mut c), Vec::<f32>::new());
    }

    #[test]
    fn a_wav_comes_back_as_it_was_written() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("clip.wav");
        let samples = [0.0f32, 0.5, -0.5, 1.0, -1.0, 2.0];
        write_wav(&f, &samples).unwrap();
        let mut r = hound::WavReader::open(&f).unwrap();
        assert_eq!((r.spec().channels, r.spec().sample_rate, r.spec().bits_per_sample), (1, RATE, 16));
        let back: Vec<i16> = r.samples::<i16>().map(|s| s.unwrap()).collect();
        assert_eq!(back, vec![0, 16384, -16384, 32767, -32767, 32767]);
    }

    #[test]
    fn length_and_peak() {
        let s = vec![0.0f32; RATE as usize / 2];
        assert_eq!(seconds(&s), 0.5);
        assert_eq!(peak(&[0.1, -0.7, 0.3]), 0.7);
        assert_eq!(peak(&[]), 0.0);
    }
}
