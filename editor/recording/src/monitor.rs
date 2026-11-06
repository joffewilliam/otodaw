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
    stats: Arc<MonitorStats>,
}

impl InputMonitor {
    /// `prime` frames of delay before reading; `window` frames of drift allowed above it.
    pub fn new(ring: FrameConsumer, prime: usize, window: usize) -> InputMonitor {
        InputMonitor { ring, prime, window, on: false, level_db: 0.0, gain: 0.0, ramp_step: 0.01, primed: false, scratch: Vec::new(), stats: Arc::new(MonitorStats::default()) }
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
        let mut avail = self.ring.available();
        if self.primed && avail > self.prime + self.window + n {
            let drop = avail - self.prime - n;
            self.skip(drop);
            self.stats.skipped.fetch_add(drop as u64, Ordering::Relaxed);
            avail = self.ring.available();
        }
        if !self.primed {
            if avail >= self.prime + n {
                // start with `prime` frames of delay
                let drop = avail - self.prime - n;
                self.skip(drop);
                self.primed = true;
            }
        }
        let mut got = 0;
        if self.primed {
            while got < n {
                match self.ring.read(&mut self.scratch[2 * got..2 * n]) {
                    Chunk::Frames(k) => got += k,
                    Chunk::Gap(_) => {}
                    Chunk::Empty => break,
                }
            }
            if got < n {
                self.primed = false;
                self.stats.underruns.fetch_add(1, Ordering::Relaxed);
            }
        }
        for i in 0..n {
            if self.gain < target {
                self.gain = (self.gain + self.ramp_step * target.max(0.05)).min(target);
            } else if self.gain > target {
                self.gain = (self.gain - self.ramp_step * self.gain.max(0.05)).max(target);
            }
            if i < got {
                ol[i] = self.scratch[2 * i] * self.gain;
                or[i] = self.scratch[2 * i + 1] * self.gain;
            } else {
                ol[i] = 0.0;
                or[i] = 0.0;
            }
        }
        self.stats.fill.store(self.ring.available() as u64, Ordering::Relaxed);
    }

    fn reset(&mut self) {
        self.primed = false;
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
