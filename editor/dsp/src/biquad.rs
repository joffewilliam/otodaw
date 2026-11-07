//! Biquad sections (RBJ cookbook shapes, Butterworth cascades) in f64, transposed direct form II.
//! f64 keeps low-frequency filters clean (a 20 Hz high-pass at 96 kHz in f32 is noisy).

use std::f64::consts::PI;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Coef {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

impl Coef {
    pub const THRU: Coef = Coef { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0 };

    fn norm(b: [f64; 3], a: [f64; 3]) -> Coef {
        Coef { b0: b[0] / a[0], b1: b[1] / a[0], b2: b[2] / a[0], a1: a[1] / a[0], a2: a[2] / a[0] }
    }

    /// Magnitude of the response at `f` Hz.
    pub fn mag(&self, f: f64, sr: f64) -> f64 {
        let w = 2.0 * PI * f / sr;
        let (c1, s1) = (w.cos(), w.sin());
        let (c2, s2) = ((2.0 * w).cos(), (2.0 * w).sin());
        let nr = self.b0 + self.b1 * c1 + self.b2 * c2;
        let ni = -(self.b1 * s1 + self.b2 * s2);
        let dr = 1.0 + self.a1 * c1 + self.a2 * c2;
        let di = -(self.a1 * s1 + self.a2 * s2);
        ((nr * nr + ni * ni) / (dr * dr + di * di)).sqrt()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    LowPass,
    HighPass,
    Bell,
    LowShelf,
    HighShelf,
    Notch,
}

/// RBJ biquad. `gain_db` matters for bell and shelves; `q` is the pole Q (shelves: the same
/// definition as the Python `biquad()`, `alpha = sin(w) / (2 q)`).
pub fn rbj(kind: Kind, f: f64, gain_db: f64, q: f64, sr: f64) -> Coef {
    let f = f.clamp(5.0, sr * 0.49);
    let q = q.max(0.05);
    let a = 10f64.powf(gain_db / 40.0);
    let w = 2.0 * PI * f / sr;
    let (cw, sw) = (w.cos(), w.sin());
    let al = sw / (2.0 * q);
    match kind {
        Kind::LowPass => Coef::norm([(1.0 - cw) / 2.0, 1.0 - cw, (1.0 - cw) / 2.0], [1.0 + al, -2.0 * cw, 1.0 - al]),
        Kind::HighPass => Coef::norm([(1.0 + cw) / 2.0, -(1.0 + cw), (1.0 + cw) / 2.0], [1.0 + al, -2.0 * cw, 1.0 - al]),
        Kind::Bell => Coef::norm([1.0 + al * a, -2.0 * cw, 1.0 - al * a], [1.0 + al / a, -2.0 * cw, 1.0 - al / a]),
        Kind::Notch => Coef::norm([1.0, -2.0 * cw, 1.0], [1.0 + al, -2.0 * cw, 1.0 - al]),
        Kind::LowShelf => {
            let sq = 2.0 * a.sqrt() * al;
            Coef::norm(
                [a * ((a + 1.0) - (a - 1.0) * cw + sq), 2.0 * a * ((a - 1.0) - (a + 1.0) * cw), a * ((a + 1.0) - (a - 1.0) * cw - sq)],
                [(a + 1.0) + (a - 1.0) * cw + sq, -2.0 * ((a - 1.0) + (a + 1.0) * cw), (a + 1.0) + (a - 1.0) * cw - sq],
            )
        }
        Kind::HighShelf => {
            let sq = 2.0 * a.sqrt() * al;
            Coef::norm(
                [a * ((a + 1.0) + (a - 1.0) * cw + sq), -2.0 * a * ((a - 1.0) + (a + 1.0) * cw), a * ((a + 1.0) + (a - 1.0) * cw - sq)],
                [(a + 1.0) - (a - 1.0) * cw + sq, 2.0 * ((a - 1.0) - (a + 1.0) * cw), (a + 1.0) - (a - 1.0) * cw - sq],
            )
        }
    }
}

/// The Q of section `k` (0-based) of an even-order Butterworth filter with `sections` sections
/// (order 2 * sections).
pub fn butter_q(sections: usize, k: usize) -> f64 {
    let n = 2 * sections;
    1.0 / (2.0 * ((2 * k + 1) as f64 * PI / (2 * n) as f64).sin())
}

/// One biquad's state for one channel.
#[derive(Clone, Copy, Default)]
pub struct State {
    z1: f64,
    z2: f64,
}

impl State {
    #[inline(always)]
    pub fn run(&mut self, c: &Coef, x: f64) -> f64 {
        let y = c.b0 * x + self.z1;
        self.z1 = c.b1 * x - c.a1 * y + self.z2;
        self.z2 = c.b2 * x - c.a2 * y;
        // flush denormals in the recursion
        if self.z1.abs() < 1e-200 {
            self.z1 = 0.0;
        }
        if self.z2.abs() < 1e-200 {
            self.z2 = 0.0;
        }
        y
    }
    pub fn clear(&mut self) {
        *self = State::default();
    }
}

/// First-order filter by the bilinear transform with frequency pre-warping, 6 dB per octave
/// (what Pedalboard's `HighpassFilter` and `LowpassFilter` are). Used by the reverb input and the
/// delay wet filters.
#[derive(Clone, Copy, Default)]
pub struct OnePole {
    b0: f64,
    b1: f64,
    a1: f64,
    z: f64,
}

impl OnePole {
    pub fn design(&mut self, high_pass: bool, fc: f64, sr: f64) {
        let k = (PI * fc.min(sr * 0.49) / sr).tan();
        let n = 1.0 / (1.0 + k);
        self.a1 = (k - 1.0) * n;
        if high_pass {
            self.b0 = n;
            self.b1 = -n;
        } else {
            self.b0 = k * n;
            self.b1 = k * n;
        }
    }
    #[inline(always)]
    pub fn run(&mut self, x: f64) -> f64 {
        // transposed direct form II
        let y = self.b0 * x + self.z;
        self.z = self.b1 * x - self.a1 * y;
        if self.z.abs() < 1e-200 {
            self.z = 0.0;
        }
        y
    }
    pub fn clear(&mut self) {
        self.z = 0.0;
    }
}

/// A one-pole high-pass for DC blocking and side-chain filters: y = x - lowpass(x).
#[derive(Clone, Copy, Default)]
pub struct OnePoleHp {
    lp: f32,
    pub a: f32,
}

impl OnePoleHp {
    pub fn set(&mut self, fc: f32, sr: f64) {
        self.a = 1.0 - (-2.0 * std::f64::consts::PI * fc as f64 / sr).exp() as f32;
    }
    #[inline(always)]
    pub fn run(&mut self, x: f32) -> f32 {
        self.lp += (x - self.lp) * self.a;
        if self.lp.abs() < 1e-20 {
            self.lp = 0.0;
        }
        x - self.lp
    }
    pub fn clear(&mut self) {
        self.lp = 0.0;
    }
}
