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

/// `x.round() as i32` for every x, without the library call that baseline x86-64 makes for
/// `round` (it has no rounding instruction).
#[inline]
pub fn round_i32(x: f32) -> i32 {
    // from 2^23 on every f32 is a whole number; NaN gives 0 like the cast
    if !(x.abs() < 8_388_608.0) {
        return x as i32;
    }
    let t = x as i32;
    // exact: x and t are within one of each other
    let f = x - t as f32;
    if f >= 0.5 {
        t + 1
    } else if f <= -0.5 {
        t - 1
    } else {
        t
    }
}

/// `x.fract()` bit for bit, with compares instead of a library call for x in (0, 2).
#[inline]
pub fn fract_f32(x: f32) -> f32 {
    if x > 0.0 && x < 1.0 {
        x
    } else if (1.0..2.0).contains(&x) {
        x - 1.0
    } else {
        x.fract()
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

    /// `round_i32` and `fract_f32` against the library functions: the special values, and the
    /// f32 bit patterns with |x| <= 2^24 in steps of `stride` (both signs).
    fn round_and_fract_check(stride: usize) {
        let check = |x: f32| {
            assert_eq!(round_i32(x), x.round() as i32, "round {x:e}");
            assert_eq!(fract_f32(x).to_bits(), x.fract().to_bits(), "fract {x:e}");
        };
        for x in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -0.0, f32::MAX, f32::MIN, 3e9, -3e9, 0.499_999_97, -0.499_999_97, 8_388_607.5, -8_388_607.5] {
            check(x);
            check(-x);
        }
        for h in 0..64 {
            let x = h as f32 * 0.5;
            for y in [x, f32::from_bits(x.to_bits() + 1), f32::from_bits(x.to_bits().saturating_sub(1))] {
                check(y);
                check(-y);
            }
        }
        for bits in (0..=0x4b80_0000u32).step_by(stride) {
            check(f32::from_bits(bits));
            check(f32::from_bits(bits | 0x8000_0000));
        }
    }

    #[test]
    fn round_and_fract_match_the_library() {
        round_and_fract_check(997);
    }

    /// Every bit pattern (about 2.5 billion checks): cargo test -p music-instruments --release
    /// --lib round_and_fract_every_value -- --ignored
    #[test]
    #[ignore]
    fn round_and_fract_every_value() {
        round_and_fract_check(1);
    }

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
