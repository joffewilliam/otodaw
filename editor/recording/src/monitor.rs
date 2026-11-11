//! Input monitoring: an instrument for the engine graph that outputs the live input.
//!
//! The input callback (`input`) fills a ring with the input at the engine's rate; this device
//! reads it in the engine's callback. The two callbacks run on their own clocks, so the ring's
//! fill moves:
//!
//! - The device waits until `prime` frames are in the ring before it starts reading, and starts
//!   again after an underrun. This is the monitoring latency on top of the device's own: a
//!   small `prime` is quicker and more likely to under-run.
//! - When the ring holds more than `prime` + `window` frames (the clocks drift apart, or
//!   monitoring was off), the device skips the oldest frames down to `prime`.
//!
//! Neither makes a click: a start fades in over 1 ms; a skip crossfades the frames the old place
//! would have played into the new place over 1 ms; and the device stops 1 ms before the ring runs
//! dry, fading out over the last frames it has.
//!
//! With the monitor off it still empties the ring and outputs silence, so the ring doesn't go
//! stale. Gain changes ramp over 5 ms. The device is an instrument, so it adds the live signal
//! to the node it sits on; the node's fader, effects and sends apply to the live signal like
//! any track's.
//!
//! The engine delays every path to match the slowest one (plugin delay compensation). The
//! monitor track is delayed with the rest, so a graph with a high-latency plugin on another
//! track monitors late. Keep latency-free devices in graphs that monitor, or bypass the slow
//! plugins while recording.

use crate::ring::{Chunk, FrameConsumer};
use engine::device::{load_params, save_params, DeviceInfo, DeviceKind, ParamInfo, ProcessCtx, Tail};
use engine::{Device, Event};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub const PARAM_MONITOR: u32 = 0;
pub const PARAM_LEVEL: u32 = 1;

/// Counters the monitor publishes.
#[derive(Default, Debug)]
pub struct MonitorStats {
    /// Times the ring ran dry while monitoring.
    pub underruns: AtomicU64,
    /// Frames skipped to keep the delay down.
    pub skipped: AtomicU64,
    /// Frames in the ring after the last block.
    pub fill: AtomicU64,
}

pub struct InputMonitor {
    ring: FrameConsumer,
    prime: usize,
    window: usize,
    on: bool,
    level_db: f64,
    gain: f32,
    ramp_step: f32,
    primed: bool,
    scratch: Vec<f32>,
    /// Length of the fades and of the skip crossfade, in frames.
    fade: usize,
    /// The frames the old place would have played after a skip, fading out under the new.
    xf: Vec<f32>,
    xf_len: usize,
    xf_left: usize,
    /// Frames of fade-in left after a start.
    fade_in_left: usize,
    stats: Arc<MonitorStats>,
}

impl InputMonitor {
    /// `prime` frames of delay before reading; `window` frames of drift allowed above it.
    pub fn new(ring: FrameConsumer, prime: usize, window: usize) -> InputMonitor {
        InputMonitor { ring, prime, window, on: false, level_db: 0.0, gain: 0.0, ramp_step: 0.01, primed: false, scratch: Vec::new(), fade: 48, xf: Vec::new(), xf_len: 0, xf_left: 0, fade_in_left: 0, stats: Arc::new(MonitorStats::default()) }
    }

    pub fn stats(&self) -> Arc<MonitorStats> {
        self.stats.clone()
    }

    fn target(&self) -> f32 {
        if self.on {
            10f32.powf(self.level_db as f32 / 20.0)
        } else {
            0.0
        }
    }

    /// Discard `n` frames from the ring.
    fn skip(&mut self, mut n: usize) {
        while n > 0 {
            let take = n.min(self.scratch.len() / 2);
            match self.ring.read(&mut self.scratch[..2 * take]) {
                Chunk::Frames(k) => n -= k,
                Chunk::Gap(_) => {}
                Chunk::Empty => break,
            }
        }
    }
}

impl Device for InputMonitor {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Input monitor".into(), kind: DeviceKind::Instrument, sidechain: false }
    }

    fn params(&self) -> Vec<ParamInfo> {
        vec![ParamInfo::new(PARAM_MONITOR, "Monitor", "", 0.0, 1.0, 0.0).stepped(2), ParamInfo::new(PARAM_LEVEL, "Level", "dB", -60.0, 12.0, 0.0)]
    }

    fn prepare(&mut self, sample_rate: f64, max_block: usize) {
        self.scratch = vec![0.0; 2 * max_block.max(256)];
        self.ramp_step = (1.0 / (0.005 * sample_rate)) as f32;
        self.fade = ((0.001 * sample_rate).round() as usize).max(1);
        self.xf = vec![0.0; 2 * self.fade];
    }

    fn tail(&self) -> Tail {
        Tail::None
    }

    fn process(&mut self, ctx: ProcessCtx<'_>) {
        for e in ctx.events {
            if let Event::Param { id, value, .. } = *e {
                self.set_param(id, value);
            }
        }
        let n = ctx.frames;
        let [ol, or] = ctx.output;
        let target = self.target();
        if !self.on && self.gain == 0.0 {
            // off: keep the ring empty, output silence
            let avail = self.ring.available();
            self.skip(avail);
            self.primed = false;
            ol[..n].fill(0.0);
            or[..n].fill(0.0);
            self.stats.fill.store(0, Ordering::Relaxed);
            return;
        }
        let f = self.fade;
        let mut avail = self.ring.available();
        if self.primed && self.xf_left == 0 && avail > self.prime + self.window + n {
            // keep what the old place plays next, to fade it out under the new place
            let mut k = 0;
            while k < f {
                match self.ring.read(&mut self.xf[2 * k..2 * f]) {
                    Chunk::Frames(m) => k += m,
                    Chunk::Gap(_) => {}
                    Chunk::Empty => break,
                }
            }
            self.xf_len = k;
            self.xf_left = k;
            let drop = self.ring.available().saturating_sub(self.prime + n);
            self.skip(drop);
            self.stats.skipped.fetch_add((drop + k) as u64, Ordering::Relaxed);
            avail = self.ring.available();
        }
        if !self.primed {
            if avail >= self.prime + n {
                // start with `prime` frames of delay
                let drop = avail - self.prime - n;
                self.skip(drop);
                self.primed = true;
                self.fade_in_left = f;
            }
        }
        let mut got = 0;
        let mut end = false;
        if self.primed {
            while got < n {
                match self.ring.read(&mut self.scratch[2 * got..2 * n]) {
                    Chunk::Frames(k) => got += k,
                    Chunk::Gap(_) => {}
                    Chunk::Empty => break,
                }
            }
            // the ring is running dry: stop now, with a fade over the frames there are
            if got < n || self.ring.available() < f {
                end = true;
                self.primed = false;
                self.stats.underruns.fetch_add(1, Ordering::Relaxed);
            }
        }
        let fade_out = if end { got.min(f) } else { 0 };
        for i in 0..n {
            if self.gain < target {
                self.gain = (self.gain + self.ramp_step * target.max(0.05)).min(target);
            } else if self.gain > target {
                self.gain = (self.gain - self.ramp_step * self.gain.max(0.05)).max(target);
            }
            if i < got {
                let (mut l, mut r) = (self.scratch[2 * i], self.scratch[2 * i + 1]);
                if self.xf_left > 0 {
                    let j = self.xf_len - self.xf_left;
                    let w = (j + 1) as f32 / (self.xf_len + 1) as f32;
                    l = l * w + self.xf[2 * j] * (1.0 - w);
                    r = r * w + self.xf[2 * j + 1] * (1.0 - w);
                    self.xf_left -= 1;
                }
                if self.fade_in_left > 0 {
                    let w = (f + 1 - self.fade_in_left) as f32 / (f + 1) as f32;
                    l *= w;
                    r *= w;
                    self.fade_in_left -= 1;
                }
                if i + fade_out >= got {
                    let w = (got - i) as f32 / (fade_out + 1) as f32;
                    l *= w;
                    r *= w;
                }
                ol[i] = l * self.gain;
                or[i] = r * self.gain;
            } else {
                ol[i] = 0.0;
                or[i] = 0.0;
            }
        }
        if end {
            self.xf_left = 0;
            self.fade_in_left = 0;
        }
        self.stats.fill.store(self.ring.available() as u64, Ordering::Relaxed);
    }

    fn reset(&mut self) {
        self.primed = false;
        self.xf_left = 0;
        self.fade_in_left = 0;
    }

    fn param(&self, id: u32) -> f64 {
        match id {
            PARAM_MONITOR => self.on as u8 as f64,
            PARAM_LEVEL => self.level_db,
            _ => 0.0,
        }
    }

    fn set_param(&mut self, id: u32, value: f64) {
        match id {
            PARAM_MONITOR => self.on = value >= 0.5,
            PARAM_LEVEL => self.level_db = value.clamp(-60.0, 12.0),
            _ => {}
        }
    }

    fn save_state(&self) -> Vec<u8> {
        save_params(b"MONI", self)
    }

    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        load_params(b"MONI", self, data)
    }
}
