//! A simulated sound device, for tests and for developing without hardware.
//!
//! `SimDevice` runs the engine's output callback and the input callback on one simulated
//! clock, with a loopback cable between them. It models the parts that matter for recording:
//!
//! - The output callback runs every `out_block` frames and produces the frames that reach the
//!   output `out_latency` frames after the callback.
//! - A cable carries the output back to the input (turn it off for a silent input). A
//!   `performer` signal can be added to the input.
//! - The input callback runs every `in_block` frames. It delivers the frames captured up to
//!   `in_latency` frames earlier, so a sound reaches the callback between `in_latency` and
//!   `in_latency + in_block` frames after it reached the input.
//!
//! The two callbacks are not in step unless the sizes are equal, which is the case the
//! recorder's pairing has to handle. `OutputSync::tick` runs after each output callback, as the
//! app would call it.

use crate::clock::OutputSync;
use crate::input::InputProcessor;
use engine::{AudioSide, Shared};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

pub struct SimConfig {
    pub out_block: usize,
    pub in_block: usize,
    /// Frames from the output callback to the sound reaching the output.
    pub out_latency: usize,
    /// Frames from a sound reaching the input to the earliest callback that has it.
    pub in_latency: usize,
    /// The cable from the output to the input.
    pub loopback: bool,
    /// Run the input callback before the output callback when both are due.
    pub input_first: bool,
}

impl Default for SimConfig {
    fn default() -> SimConfig {
        SimConfig { out_block: 512, in_block: 512, out_latency: 512, in_latency: 0, loopback: true, input_first: false }
    }
}

/// What the performer plays into the input at simulated frame `t` (left, right).
pub type Performer = Box<dyn FnMut(u64) -> [f32; 2] + Send>;

pub struct SimDevice {
    cfg: SimConfig,
    audio: AudioSide,
    shared: Arc<Shared>,
    proc: InputProcessor,
    sync: OutputSync,
    performer: Option<Performer>,
    /// Frames of the clock run so far.
    pub t: u64,
    out_hist: Vec<[f32; 2]>,
    in_next: u64,
    buf: Vec<f32>,
    /// Everything the output produced, in order (the engine's audio as the device plays it).
    pub keep_output: bool,
    pub output: Vec<[f32; 2]>,
    /// The time stamps of the ticks: simulated frame `t` is `t * 1e9 / rate` ns.
    clock: Arc<AtomicU64>,
    rate: f64,
}

impl SimDevice {
    /// The device stamps its ticks with simulated time; stamp MIDI events with `ns_at` and they
    /// line up with the ticks.
    pub fn new(cfg: SimConfig, audio: AudioSide, proc: InputProcessor, mut sync: OutputSync, sample_rate: u32) -> SimDevice {
        let shared = audio.shared();
        let clock = Arc::new(AtomicU64::new(0));
        sync.use_clock(clock.clone());
        SimDevice { cfg, audio, shared, proc, sync, performer: None, t: 0, out_hist: vec![], in_next: 0, buf: vec![], keep_output: false, output: vec![], clock, rate: sample_rate as f64 }
    }

    /// The time stamp (ns) of simulated frame `t`.
    pub fn ns_at(&self, t: u64) -> u64 {
        (t as f64 * 1e9 / self.rate).round() as u64
    }

    pub fn performer(mut self, p: Performer) -> SimDevice {
        self.performer = Some(p);
        self
    }

    fn output_callback(&mut self) {
        let n = self.cfg.out_block;
        self.buf.clear();
        self.buf.resize(2 * n, 0.0);
        self.audio.process_interleaved(&mut self.buf, 2);
        for f in self.buf.chunks_exact(2) {
            self.out_hist.push([f[0], f[1]]);
            if self.keep_output {
                self.output.push([f[0], f[1]]);
            }
        }
        self.clock.store(self.ns_at(self.t), Ordering::Release);
        self.sync.tick(&self.shared, n);
    }

    fn adc(&mut self, tau: u64) -> [f32; 2] {
        let mut v = [0f32; 2];
        if self.cfg.loopback && tau >= self.cfg.out_latency as u64 {
            if let Some(f) = self.out_hist.get((tau - self.cfg.out_latency as u64) as usize) {
                v = *f;
            }
        }
        if let Some(p) = self.performer.as_mut() {
            let q = p(tau);
            v[0] += q[0];
            v[1] += q[1];
        }
        v
    }

    fn input_callback(&mut self) {
        let n = self.cfg.in_block as u64;
        let mut data = Vec::with_capacity(2 * n as usize);
        for tau in self.in_next..self.in_next + n {
            let f = self.adc(tau);
            data.push(f[0]);
            data.push(f[1]);
        }
        self.in_next += n;
        self.proc.process(&data);
    }

    /// Advance the clock by `frames` (rounded up to whole callbacks).
    pub fn run(&mut self, frames: u64) {
        let end = self.t + frames;
        while self.t < end {
            let out_due = self.t % self.cfg.out_block as u64 == 0;
            // the input block that ends now was captured; it arrives in_latency later
            let in_due = self.t >= (self.cfg.in_block + self.cfg.in_latency) as u64 && (self.t - self.cfg.in_latency as u64) % self.cfg.in_block as u64 == 0;
            if self.cfg.input_first {
                if in_due {
                    self.input_callback();
                }
                if out_due {
                    self.output_callback();
                }
            } else {
                if out_due {
                    self.output_callback();
                }
                if in_due {
                    self.input_callback();
                }
            }
            self.t += 1;
        }
    }

    /// The engine's audio for timeline frames, as played (needs `keep_output`).
    pub fn played(&self) -> &[[f32; 2]] {
        &self.output
    }
}
