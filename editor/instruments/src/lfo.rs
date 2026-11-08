//! Low-frequency oscillator shapes and tempo-synced rates.

use crate::util::Rng;

pub const SHAPES: &str = "sine, triangle, saw up, saw down, square, sample and hold, smooth random";

/// Tempo-synced rates: name and beats (quarter notes) per cycle. Index 0 is "off" (Hz).
pub const SYNC: [(&str, f64); 16] = [
    ("off", 0.0),
    ("8 bars", 32.0),
    ("4 bars", 16.0),
    ("2 bars", 8.0),
    ("1 bar", 4.0),
    ("1/2", 2.0),
    ("1/4", 1.0),
    ("1/8", 0.5),
    ("1/16", 0.25),
    ("1/32", 0.125),
    ("1/2T", 4.0 / 3.0),
    ("1/4T", 2.0 / 3.0),
    ("1/8T", 1.0 / 3.0),
    ("1/16T", 1.0 / 6.0),
    ("1/4D", 1.5),
    ("1/8D", 0.75),
];

pub fn sync_names() -> String {
    SYNC.iter().map(|s| s.0).collect::<Vec<_>>().join(", ")
}

/// Index of a sync name such as "1/8T".
pub fn sync_index(name: &str) -> Option<usize> {
    SYNC.iter().position(|s| s.0 == name)
}

/// One LFO's moving state: the phase and the random values for the random shapes.
#[derive(Clone, Copy, Debug)]
pub struct LfoState {
    pub phase: f64,
    prev: f32,
    next: f32,
    rng: Rng,
}

impl Default for LfoState {
    fn default() -> Self {
        LfoState::new(1, 0.0)
    }
}

impl LfoState {
    pub fn new(seed: u32, phase: f64) -> LfoState {
        let mut rng = Rng::new(seed);
        let prev = rng.bipolar();
        let next = rng.bipolar();
        LfoState { phase: phase.rem_euclid(1.0), prev, next, rng }
    }

    /// Move the phase by `dp` cycles (a new random value at each wrap).
    #[inline]
    pub fn advance(&mut self, dp: f64) {
        self.phase += dp;
        if self.phase >= 1.0 {
            self.phase -= self.phase.floor();
            self.prev = self.next;
            self.next = self.rng.bipolar();
        }
    }

    /// Jump to an absolute phase (tempo-locked LFOs); a wrap draws a new random value.
    #[inline]
    pub fn set_phase(&mut self, p: f64) {
        let p = p.rem_euclid(1.0);
        if p < self.phase - 0.5 {
            self.prev = self.next;
            self.next = self.rng.bipolar();
        }
        self.phase = p;
    }

    /// Value -1..1 for a shape index.
    #[inline]
    pub fn value(&self, shape: i32) -> f32 {
        let p = self.phase as f32;
        match shape {
            0 => (p * std::f32::consts::TAU).sin(),
            1 => {
                // starts at 0 going up, like the sine
                let q = crate::util::fract_f32(p + 0.25);
                if q < 0.5 {
                    4.0 * q - 1.0
                } else {
                    3.0 - 4.0 * q
                }
            }
            2 => 2.0 * p - 1.0,
            3 => 1.0 - 2.0 * p,
            4 => {
                if p < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            5 => self.prev,
            _ => {
                let t = 0.5 - 0.5 * (p * std::f32::consts::PI).cos();
                self.prev + (self.next - self.prev) * t
            }
        }
    }
}
