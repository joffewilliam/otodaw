//! Small shared helpers: level conversion, fast math, a seeded random source, the event walker.

use engine::Event;

#[inline]
pub fn db2a(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

#[inline]
pub fn a2db(a: f32) -> f32 {
    20.0 * a.max(1e-12).log10()
}

/// MIDI key (fractional) to Hz.
#[inline]
pub fn key_hz(key: f64) -> f64 {
    440.0 * ((key - 69.0) / 12.0).exp2()
}

/// tanh to about 1e-4, smooth and odd, exact limits ±1.
#[inline]
pub fn fast_tanh(x: f32) -> f32 {
    let x = x.clamp(-4.97, 4.97);
    let x2 = x * x;
    let p = x * (135135.0 + x2 * (17325.0 + x2 * (378.0 + x2)));
    let q = 135135.0 + x2 * (62370.0 + x2 * (3150.0 + x2 * 28.0));
    (p / q).clamp(-1.0, 1.0)
}

/// Values this small become zero, so filter and envelope states never turn denormal.
#[inline]
pub fn flush(x: f32) -> f32 {
    if x.abs() < 1e-20 {
        0.0
    } else {
        x
    }
}

/// xorshift32: fast, seeded, the same numbers on every run.
#[derive(Clone, Copy, Debug)]
pub struct Rng(u32);

impl Default for Rng {
    fn default() -> Self {
        Rng::new(1)
    }
}

impl Rng {
    pub fn new(seed: u32) -> Rng {
        // mix the seed so nearby seeds give unrelated streams
        let mut s = seed.wrapping_mul(0x9E37_79B9) ^ 0x85EB_CA6B;
        s ^= s >> 16;
        s = s.wrapping_mul(0x7FEB_352D);
        s ^= s >> 15;
        Rng(if s == 0 { 0x1234_5678 } else { s })
    }
    #[inline]
    pub fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }
    /// Uniform in [0, 1).
    #[inline]
    pub fn unit(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / 16_777_216.0)
    }
    /// Uniform in [-1, 1).
    #[inline]
    pub fn bipolar(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

/// Walks the events of a block in order: `due(events, i)` returns the next event at or before
/// frame i.
#[derive(Default)]
pub struct Cursor(usize);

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
    /// Offset of the next event not yet returned, or `end`.
    #[inline]
    pub fn next_offset(&self, events: &[Event], end: usize) -> usize {
        events.get(self.0).map(|e| (e.offset() as usize).min(end)).unwrap_or(end)
    }
}

/// Equal-power pan, -1 left .. 1 right.
#[inline]
pub fn pan_gains(pan: f32) -> (f32, f32) {
    let a = (pan.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    (a.cos() * std::f32::consts::SQRT_2, a.sin() * std::f32::consts::SQRT_2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_tanh_is_close() {
        let mut worst = 0f32;
        for i in -800..=800 {
            let x = i as f32 / 100.0;
            worst = worst.max((fast_tanh(x) - x.tanh()).abs());
        }
        assert!(worst < 2e-4, "worst {worst}");
    }

    #[test]
    fn rng_is_seeded_and_uniform() {
        let mut a = Rng::new(7);
        let mut b = Rng::new(7);
        let mut sum = 0.0;
        for _ in 0..10000 {
            let x = a.unit();
            assert_eq!(x, b.unit());
            assert!((0.0..1.0).contains(&x));
            sum += x as f64;
        }
        assert!((sum / 10000.0 - 0.5).abs() < 0.02);
    }
}
