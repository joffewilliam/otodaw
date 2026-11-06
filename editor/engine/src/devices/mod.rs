//! A few simple built-in devices to run and test the graph: gain, filter, delay, a sidechain
//! ducker, a fixed-latency delay (for delay compensation), a sine/saw test instrument and a
//! sampler. The full device library is wave 3 (`editor/dsp`).
//!
//! All of them give the same output whatever the block sizes (state is per frame, automation and
//! smoothing are per frame), which the offline-equals-playback test relies on.

mod delay;
mod dynamics;
mod filter;
mod gain;
mod sampler;
mod synth;

pub use delay::{Delay, LatencyDelay};
pub use dynamics::Ducker;
pub use filter::{Filter, FilterMode};
pub use gain::Gain;
pub use sampler::Sampler;
pub use synth::{TestSynth, Wave};

use crate::device::Event;

pub(crate) fn db2a(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// A value that moves linearly to a new target over a fixed number of frames.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Smoothed {
    pub cur: f32,
    target: f32,
    step: f32,
    left: u32,
    len: u32,
}

impl Smoothed {
    pub fn new(v: f32) -> Smoothed {
        Smoothed { cur: v, target: v, step: 0.0, left: 0, len: 1 }
    }
    pub fn set_len(&mut self, frames: u32) {
        self.len = frames.max(1);
    }
    pub fn set(&mut self, v: f32) {
        self.target = v;
        self.left = self.len;
        self.step = (v - self.cur) / self.len as f32;
    }
    pub fn jump(&mut self, v: f32) {
        self.cur = v;
        self.target = v;
        self.left = 0;
    }
    pub fn target(&self) -> f32 {
        self.target
    }
    #[inline]
    pub fn next(&mut self) -> f32 {
        if self.left > 0 {
            self.left -= 1;
            self.cur = if self.left == 0 { self.target } else { self.cur + self.step };
        }
        self.cur
    }
}

/// Walks the events of a block in order: `due(events, i)` returns the next event at or before
/// frame i, so a device applies each at its offset inside its frame loop.
#[derive(Default)]
pub(crate) struct Cursor(usize);

impl Cursor {
    #[inline]
    pub fn due<'a>(&mut self, events: &'a [Event], i: usize) -> Option<&'a Event> {
        let e = events.get(self.0)?;
        if e.offset() as usize <= i {
            self.0 += 1;
            Some(e)
        } else {
            None
        }
    }
}
