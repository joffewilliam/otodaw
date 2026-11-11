//! Half-band filters for running a stretch of the signal path at 2, 4 or 8 times the sample
//! rate: the stages that bend the signal (filter drive, the ladder's loop, the shaper, phase
//! modulation between oscillators) make harmonics above Nyquist, and at the base rate those fold
//! back as aliasing. At a higher rate they have room, and the way back down removes them.
//!
//! Each stage is a polyphase pair of all-pass chains (elliptic, after Valenzuela and
//! Constantinides, "Digital signal processing schemes for efficient interpolation and
//! decimation", 1983; the coefficients are worked out with the usual closed-form design). A stage
//! costs one multiply per coefficient per output sample of the lower rate. The phase is not
//! linear: the delay is a few frames at low frequencies and rises toward the band edge.
//!
//! Three sets of coefficients: `STEEP` for the stage next to a 44.1 or 48 kHz base rate (pass to
//! 0.227 of the doubled rate, which is 20 kHz at 44.1 kHz; 104 dB down from 0.273), `MID` for a
//! stage whose lower rate is 88.2 kHz or more (95 dB down from 0.385) and `WIDE` for the stage
//! above that (96 dB down from 0.44).

use crate::util::flush;

pub const STEEP: [f32; 8] = [0.037_358_376, 0.139_338_7, 0.281_305_37, 0.436_209_95, 0.584_407_55, 0.717_019_1, 0.834_550_1, 0.944_292_1];
pub const MID: [f32; 3] = [0.066_870_3, 0.275_620_28, 0.676_359_77];
pub const WIDE: [f32; 2] = [0.111_918_165, 0.539_763_8];

/// One stereo half-band stage with N coefficients (used for one direction).
#[derive(Clone, Copy, Debug)]
pub struct Half<const N: usize> {
    x1: [[f32; 2]; N],
    y1: [[f32; 2]; N],
}

impl<const N: usize> Default for Half<N> {
    fn default() -> Self {
        Half { x1: [[0.0; 2]; N], y1: [[0.0; 2]; N] }
    }
}

impl<const N: usize> Half<N> {
    /// All-pass section i: y = a (x - y1) + x1.
    #[inline(always)]
    fn ap(&mut self, i: usize, a: f32, x: [f32; 2]) -> [f32; 2] {
        let y = [a * (x[0] - self.y1[i][0]) + self.x1[i][0], a * (x[1] - self.y1[i][1]) + self.x1[i][1]];
        self.x1[i] = x;
        self.y1[i] = y;
        y
    }

    /// One frame in, two frames out (the earlier one first).
    #[inline(always)]
    pub fn up(&mut self, c: &[f32; N], x: [f32; 2]) -> [[f32; 2]; 2] {
        let (mut even, mut odd) = (x, x);
        let mut i = 0;
        while i < N {
            even = self.ap(i, c[i], even);
            if i + 1 < N {
                odd = self.ap(i + 1, c[i + 1], odd);
            }
            i += 2;
        }
        [even, odd]
    }

    /// Two frames in (`a` the earlier one), one frame out.
    #[inline(always)]
    pub fn down(&mut self, c: &[f32; N], a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
        let (mut even, mut odd) = (b, a);
        let mut i = 0;
        while i < N {
            even = self.ap(i, c[i], even);
            if i + 1 < N {
                odd = self.ap(i + 1, c[i + 1], odd);
            }
            i += 2;
        }
        [0.5 * (even[0] + odd[0]), 0.5 * (even[1] + odd[1])]
    }

    pub fn flush(&mut self) {
        for i in 0..N {
            for c in 0..2 {
                self.x1[i][c] = flush(self.x1[i][c]);
                self.y1[i][c] = flush(self.y1[i][c]);
            }
        }
    }
}

/// The most frames one base frame becomes.
pub const MAX_FACTOR: usize = 8;

/// Which stages a rate change runs: from the base rate up, `STEEP` (when `steep`), `MID`, `WIDE`,
/// as many as the factor needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Plan {
    /// the base rate is under 60 kHz, so the first stage must be the steep one
    pub steep: bool,
    /// 1 (nothing to do), 2, 4 or 8 (8 only when `steep`)
    pub factor: usize,
}

impl Plan {
    pub const OFF: Plan = Plan { steep: false, factor: 1 };

    /// The plan for a base sample rate: `big` for stages that need the most room (factor 8 at
    /// 44.1 and 48 kHz, 4 above), otherwise factor 4 at 44.1 and 48 kHz and 2 above.
    pub fn for_rate(sr: f64, big: bool) -> Plan {
        if sr < 60000.0 {
            Plan { steep: true, factor: if big { 8 } else { 4 } }
        } else {
            Plan { steep: false, factor: if big { 4 } else { 2 } }
        }
    }

    /// Delay at low frequencies of going up and back down, in base frames (measured; the test
    /// `up_then_down_is_the_signal_delayed` holds it).
    pub fn delay_both(self) -> f64 {
        match (self.steep, self.factor) {
            (_, 1) => 0.0,
            (true, 2) => 3.18,
            (true, 4) => 4.00,
            (true, _) => 4.28,
            (false, 2) => 1.64,
            (false, _) => 2.18,
        }
    }

    /// Delay at low frequencies of going down only, in base frames, for input whose frame j of
    /// a group is `j / factor` base frames after the group's first.
    pub fn delay_down(self) -> f64 {
        match (self.steep, self.factor) {
            (_, 1) => 0.0,
            (true, 2) => 1.34,
            (true, 4) => 1.63,
            (true, _) => 1.70,
            (false, 2) => 0.57,
            (false, _) => 0.72,
        }
    }
}

/// Stereo up or down sampling by a `Plan` (one instance per direction).
#[derive(Clone, Copy, Debug, Default)]
pub struct Resampler {
    steep: Half<8>,
    mid: Half<3>,
    wide: Half<2>,
}

impl Resampler {
    /// One base frame to `plan.factor` frames (the first `plan.factor` entries of the result).
    #[inline(always)]
    pub fn up(&mut self, plan: Plan, x: [f32; 2]) -> [[f32; 2]; MAX_FACTOR] {
        let mut out = [[0f32; 2]; MAX_FACTOR];
        out[0] = x;
        let mut n = 1;
        if plan.steep && n < plan.factor {
            let y = self.steep.up(&STEEP, out[0]);
            out[0] = y[0];
            out[1] = y[1];
            n = 2;
        }
        // the frames go through each stage in time order
        if n < plan.factor {
            let src = out;
            for i in 0..n {
                let y = self.mid.up(&MID, src[i]);
                out[2 * i] = y[0];
                out[2 * i + 1] = y[1];
            }
            n *= 2;
        }
        if n < plan.factor {
            let src = out;
            for i in 0..n {
                let y = self.wide.up(&WIDE, src[i]);
                out[2 * i] = y[0];
                out[2 * i + 1] = y[1];
            }
        }
        out
    }

    /// `plan.factor` frames (the first entries of `x`) to one base frame.
    #[inline(always)]
    pub fn down(&mut self, plan: Plan, x: &[[f32; 2]; MAX_FACTOR]) -> [f32; 2] {
        let mut buf = *x;
        let mut n = plan.factor;
        let lowest = if plan.steep { 2 } else { 1 };
        // the stage above `MID` is there when the factor is 4 times the rate `MID` brings down to
        if n > 2 * lowest {
            for i in 0..n / 2 {
                buf[i] = self.wide.down(&WIDE, buf[2 * i], buf[2 * i + 1]);
            }
            n /= 2;
        }
        if n > lowest {
            for i in 0..n / 2 {
                buf[i] = self.mid.down(&MID, buf[2 * i], buf[2 * i + 1]);
            }
            n /= 2;
        }
        if plan.steep && n > 1 {
            buf[0] = self.steep.down(&STEEP, buf[0], buf[1]);
        }
        buf[0]
    }

    pub fn flush(&mut self) {
        self.steep.flush();
        self.mid.flush();
        self.wide.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Level of a sine at `f` cycles per frame of the high rate after going down by `plan`.
    fn down_gain(plan: Plan, f: f64) -> f64 {
        let mut r = Resampler::default();
        let n = 4096;
        let (mut s, mut c) = (0f64, 0f64);
        for i in 0..n {
            let mut x = [[0f32; 2]; MAX_FACTOR];
            for (j, slot) in x.iter_mut().enumerate().take(plan.factor) {
                let t = (i * plan.factor + j) as f64;
                let v = (std::f64::consts::TAU * f * t).sin() as f32;
                *slot = [v, v];
            }
            let y = r.down(plan, &x)[0] as f64;
            if i >= n / 2 {
                // against the frequency it lands on at the base rate
                let ph = std::f64::consts::TAU * f * plan.factor as f64 * i as f64;
                s += y * ph.sin();
                c += y * ph.cos();
            }
        }
        2.0 * (s * s + c * c).sqrt() / (n / 2) as f64
    }

    #[test]
    fn going_down_keeps_the_pass_band_and_removes_what_would_fold() {
        for plan in [Plan { steep: true, factor: 4 }, Plan { steep: true, factor: 8 }, Plan { steep: true, factor: 2 }] {
            let m = plan.factor as f64;
            // 1 kHz and 20 kHz at 44.1 kHz pass
            for f in [1000.0 / 44100.0, 20000.0 / 44100.0] {
                let g = down_gain(plan, f / m);
                assert!((g - 1.0).abs() < 0.01, "{plan:?} pass {f}: {g}");
            }
            // everything that would land under 20 kHz at 44.1 kHz is at least 90 dB down
            let mut f = 24100.0 / 44100.0;
            while f < m / 2.0 {
                let fold = (f - f.round()).abs();
                if fold < 20000.0 / 44100.0 {
                    let g = down_gain(plan, f / m);
                    assert!(g < 3.2e-5, "{plan:?} stop {f}: {g}");
                }
                f += 0.0371;
            }
        }
        for plan in [Plan { steep: false, factor: 2 }, Plan { steep: false, factor: 4 }] {
            let m = plan.factor as f64;
            for f in [1000.0 / 88200.0, 20000.0 / 88200.0] {
                let g = down_gain(plan, f / m);
                assert!((g - 1.0).abs() < 0.01, "{plan:?} pass {f}: {g}");
            }
            let mut f = 0.5;
            while f < m / 2.0 {
                let fold = (f - f.round()).abs();
                if fold < 20000.0 / 88200.0 {
                    let g = down_gain(plan, f / m);
                    assert!(g < 3.2e-5, "{plan:?} stop {f}: {g}");
                }
                f += 0.0371;
            }
        }
    }

    #[test]
    fn up_then_down_is_the_signal_delayed() {
        for plan in [Plan { steep: true, factor: 4 }, Plan { steep: true, factor: 8 }, Plan { steep: false, factor: 2 }, Plan { steep: false, factor: 4 }] {
            let (mut u, mut d) = (Resampler::default(), Resampler::default());
            let f = 0.01;
            let delay = plan.delay_both();
            let mut worst = 0f64;
            for i in 0..2000 {
                let v = (std::f64::consts::TAU * f * i as f64).sin() as f32;
                let y = d.down(plan, &u.up(plan, [v, -v]));
                if i > 500 {
                    let want = (std::f64::consts::TAU * f * (i as f64 - delay)).sin();
                    worst = worst.max((y[0] as f64 - want).abs()).max((y[1] as f64 + want).abs());
                }
            }
            assert!(worst < 2e-3, "{plan:?}: {worst}");
            // down only, from a sine sampled at the high rate
            let mut d = Resampler::default();
            let delay = plan.delay_down();
            let mut worst = 0f64;
            for i in 0..2000 {
                let mut x = [[0f32; 2]; MAX_FACTOR];
                for (j, slot) in x.iter_mut().enumerate().take(plan.factor) {
                    let v = (std::f64::consts::TAU * f * (i as f64 + j as f64 / plan.factor as f64)).sin() as f32;
                    *slot = [v, v];
                }
                let y = d.down(plan, &x);
                if i > 500 {
                    let want = (std::f64::consts::TAU * f * (i as f64 - delay)).sin();
                    worst = worst.max((y[0] as f64 - want).abs());
                }
            }
            assert!(worst < 2e-3, "{plan:?} down: {worst}");
        }
    }
}
