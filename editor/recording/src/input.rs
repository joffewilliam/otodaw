//! The audio input callback, without the sound device.
//!
//! `InputProcessor::process` is what runs in the device's input callback: it picks the channels
//! to record, converts the device's rate to the engine's when they differ, and pushes the
//! stereo frames into two rings, one for the take writer and one for input monitoring. It
//! counts the frames it produces (`received`), which `clock` uses to tie the input to the
//! timeline. It never allocates, locks or does I/O.
//!
//! Rate conversion uses the player's resampler (`editor/core/src/resample.rs`, included by
//! path as the engine does with the limiter). That resampler pulls its input in blocks of 256
//! frames, so when the rates differ the processor holds back up to `resampler_latency()` device
//! frames; the monitor path hears them as extra delay. Recorded takes are indexed by frame, so
//! they are not shifted.

use crate::resample::Resampler;
use crate::ring::FrameProducer;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;

/// Device frames handled per step.
const CHUNK: usize = 1024;
/// The resampler's input block (private in the resampler; `resample.rs` says 256).
const PULL: usize = 256;

/// Which device channels become the recorded signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelMap {
    /// A mono source: its channel goes to both sides.
    Mono(usize),
    Stereo { left: usize, right: usize },
}

impl ChannelMap {
    /// The device needs at least this many channels.
    pub fn min_channels(&self) -> usize {
        match *self {
            ChannelMap::Mono(c) => c + 1,
            ChannelMap::Stereo { left, right } => left.max(right) + 1,
        }
    }
    pub fn is_mono(&self) -> bool {
        matches!(self, ChannelMap::Mono(_))
    }
}

/// Counters the callback publishes.
#[derive(Default, Debug)]
pub struct InputStats {
    /// Largest absolute sample since the last `take_peak` (an `f32`'s bits).
    peak_bits: AtomicU32,
    /// Callbacks run.
    pub callbacks: AtomicU64,
}

impl InputStats {
    /// The peak since the last call, and reset it (for a level meter).
    pub fn take_peak(&self) -> f32 {
        f32::from_bits(self.peak_bits.swap(0, Ordering::Relaxed))
    }
}

pub struct InputProcessor {
    map: ChannelMap,
    device_channels: usize,
    resampler: Option<Resampler>,
    /// Frames the resampler needs waiting before it may run (so it never starves).
    need: usize,
    /// Device-rate stereo frames waiting for the resampler, from `stage_pos`.
    stage: Vec<f32>,
    stage_pos: usize,
    st: Vec<f32>,
    out: Vec<f32>,
    capture: FrameProducer,
    monitor: FrameProducer,
    received: Arc<AtomicU64>,
    stats: Arc<InputStats>,
    lookahead: usize,
}

impl InputProcessor {
    /// `device_rate` is the rate the callback delivers; `engine_rate` the rate of the rings.
    pub fn new(device_rate: u32, engine_rate: u32, device_channels: usize, map: ChannelMap, capture: FrameProducer, monitor: FrameProducer) -> Result<InputProcessor, String> {
        if map.min_channels() > device_channels {
            return Err(format!("the channel choice needs {} input channels; the device has {device_channels}", map.min_channels()));
        }
        let resampler = (device_rate != engine_rate).then(|| Resampler::new(device_rate, engine_rate));
        let lookahead = resampler.as_ref().map(|r| r.lookahead()).unwrap_or(0);
        let need = PULL * (2 + lookahead / PULL);
        let stage_frames = CHUNK + need + PULL;
        let out_frames = (stage_frames as f64 * engine_rate as f64 / device_rate as f64).ceil() as usize + 8;
        Ok(InputProcessor {
            map,
            device_channels,
            resampler,
            need,
            stage: Vec::with_capacity(2 * stage_frames),
            stage_pos: 0,
            st: vec![0.0; 2 * CHUNK],
            out: Vec::with_capacity(2 * out_frames),
            capture,
            monitor,
            received: Arc::new(AtomicU64::new(0)),
            stats: Arc::new(InputStats::default()),
            lookahead,
        })
    }

    /// Frames produced so far, at the engine's rate. Shared with `clock`.
    pub fn received(&self) -> Arc<AtomicU64> {
        self.received.clone()
    }
    pub fn stats(&self) -> Arc<InputStats> {
        self.stats.clone()
    }
    /// Device frames the resampler holds back while it converts (0 when the rates match). The
    /// monitor hears this as extra delay.
    pub fn resampler_latency(&self) -> usize {
        if self.resampler.is_some() {
            self.need + self.lookahead
        } else {
            0
        }
    }

    /// One callback's worth of interleaved device samples. Audio thread safe.
    pub fn process(&mut self, data: &[f32]) {
        engine::rt::enter();
        self.stats.callbacks.fetch_add(1, Ordering::Relaxed);
        let ch = self.device_channels;
        let frames = data.len() / ch;
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(CHUNK);
            let src = &data[done * ch..(done + n) * ch];
            match self.map {
                ChannelMap::Mono(c) => {
                    for (i, f) in src.chunks_exact(ch).enumerate() {
                        self.st[2 * i] = f[c];
                        self.st[2 * i + 1] = f[c];
                    }
                }
                ChannelMap::Stereo { left, right } => {
                    for (i, f) in src.chunks_exact(ch).enumerate() {
                        self.st[2 * i] = f[left];
                        self.st[2 * i + 1] = f[right];
                    }
                }
            }
            self.out.clear();
            if self.resampler.is_none() {
                self.out.extend_from_slice(&self.st[..2 * n]);
            } else {
                self.stage.extend_from_slice(&self.st[..2 * n]);
                self.convert();
            }
            self.deliver();
            done += n;
        }
        engine::rt::leave();
    }

    /// Run the resampler on what is staged, as long as it can't starve.
    fn convert(&mut self) {
        let Some(rs) = self.resampler.as_mut() else { return };
        let stage = &self.stage;
        let pos = &mut self.stage_pos;
        let out = &mut self.out;
        while (stage.len() / 2 - *pos) >= self.need {
            let mut f = [0f32; 2];
            rs.process(&mut f, 2, |buf: &mut [f32]| {
                buf.copy_from_slice(&stage[2 * *pos..2 * *pos + buf.len()]);
                *pos += buf.len() / 2;
            });
            out.extend_from_slice(&f);
        }
        // drop what was used
        if self.stage_pos > 0 {
            let used = 2 * self.stage_pos;
            self.stage.copy_within(used.., 0);
            let keep = self.stage.len() - used;
            self.stage.truncate(keep);
            self.stage_pos = 0;
        }
    }

    fn deliver(&mut self) {
        if self.out.is_empty() {
            return;
        }
        let mut peak = 0f32;
        for v in &self.out {
            peak = peak.max(v.abs());
        }
        self.stats.peak_bits.fetch_max(peak.to_bits(), Ordering::Relaxed);
        self.capture.push(&self.out);
        self.monitor.push(&self.out);
        self.received.fetch_add((self.out.len() / 2) as u64, Ordering::Release);
    }
}
