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

// ------------------------------------------------------------------------------ matched designs

/// `|P(jx)|^2` of `p[0] s^2 + p[1] s + p[2]`.
#[inline]
fn pmag2(p: &[f64; 3], x: f64) -> f64 {
    let re = p[2] - p[0] * x * x;
    re * re + p[1] * p[1] * x * x
}

/// The roots of `p[0] s^2 + p[1] s + p[2]` (s in units of `w0` radians per sample) mapped to the
/// z plane by `z = e^s`, as the pair `(a1, a2)` of `1 + a1 z^-1 + a2 z^-2`. A pair above the
/// Nyquist frequency is placed at it.
fn map_roots(p: &[f64; 3], w0: f64) -> (f64, f64) {
    let disc = p[1] * p[1] - 4.0 * p[0] * p[2];
    if disc >= 0.0 {
        let r = disc.sqrt();
        let p1 = (-p[1] + r) / (2.0 * p[0]) * w0;
        let p2 = (-p[1] - r) / (2.0 * p[0]) * w0;
        (-(p1.exp() + p2.exp()), (p1 + p2).exp())
    } else {
        let re = -p[1] / (2.0 * p[0]) * w0;
        let im = ((-disc).sqrt() / (2.0 * p[0]) * w0).min(PI);
        (-2.0 * re.exp() * im.cos(), (2.0 * re).exp())
    }
}

/// `|1 + a1 z^-1 + a2 z^-2|^2 = A0 (1 - p) + A1 p + 4 A2 p (1 - p)`, `p = sin^2(w / 2)`.
#[inline]
fn quad_form(a1: f64, a2: f64) -> [f64; 3] {
    [(1.0 + a1 + a2) * (1.0 + a1 + a2), (1.0 - a1 + a2) * (1.0 - a1 + a2), -4.0 * a2]
}

/// How far the zeros of the numerator with this squared magnitude are from the unit circle:
/// `(b0 - b2)^2`. Negative: no real numerator has this magnitude.
#[inline]
fn quad_room(b: &[f64; 3]) -> f64 {
    if b[0] < 0.0 || b[1] < 0.0 {
        return -1.0;
    }
    let w = 0.5 * (b[0].sqrt() + b[1].sqrt());
    w * w + b[2]
}

/// The minimum-phase numerator with the squared magnitude `b`.
#[inline]
fn quad_num(b: &[f64; 3]) -> [f64; 3] {
    let (s0, s1) = (b[0].max(0.0).sqrt(), b[1].max(0.0).sqrt());
    let w = 0.5 * (s0 + s1);
    let b0 = 0.5 * (w + (w * w + b[2]).max(0.0).sqrt());
    [b0, 0.5 * (s0 - s1), if b0 > 0.0 { -b[2] / (4.0 * b0) } else { 0.0 }]
}

/// Poles from the analog ones (`z = e^s`), numerator with the analog magnitude at 0 Hz, at `fm`
/// and at the Nyquist frequency. Where no numerator has those three (sharp zeros), it is moved
/// towards the one whose zeros are mapped like the poles, as little as it takes.
fn match3(n: &[f64; 3], d: &[f64; 3], f0: f64, fm: f64, sr: f64) -> Option<Coef> {
    let w0 = 2.0 * PI * f0 / sr;
    let (a1, a2) = map_roots(d, w0);
    let a = quad_form(a1, a2);
    let h2 = |f: f64| pmag2(n, f / f0) / pmag2(d, f / f0);
    let q1 = (PI * fm / sr).sin().powi(2);
    let q0 = 1.0 - q1;
    let q2 = 4.0 * q0 * q1;
    let b0 = h2(0.0) * a[0];
    let b1 = h2(sr * 0.5) * a[1];
    let b2 = (h2(fm) * (a[0] * q0 + a[1] * q1 + a[2] * q2) - b0 * q0 - b1 * q1) / q2;
    let mut b = [b0, b1, b2];
    if n[0] != 0.0 {
        let (z1, z2) = map_roots(n, w0);
        let mut z = quad_form(z1, z2);
        let s = b0 / z[0];
        z = [b0, z[1] * s, z[2] * s];
        let need = 0.25 * quad_room(&z);
        if !(quad_room(&b) >= need) {
            let at = |t: f64| [b[0] + (z[0] - b[0]) * t, b[1] + (z[1] - b[1]) * t, b[2] + (z[2] - b[2]) * t];
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..12 {
                let t = 0.5 * (lo + hi);
                if quad_room(&at(t)) >= need {
                    hi = t;
                } else {
                    lo = t;
                }
            }
            b = at(hi);
        }
    }
    if !(quad_room(&b) >= 0.0) {
        return None;
    }
    let nb = quad_num(&b);
    Some(Coef { b0: nb[0], b1: nb[1], b2: nb[2], a1, a2 })
}

/// A bell (boost, `ab >= 1`): poles from the analog ones, numerator with gain 1 at 0 Hz and the
/// peak, with its height, at `f0` (Vicanek, "Matched Second Order Digital Filters", 2016).
fn match_bell(ab: f64, q: f64, f0: f64, sr: f64) -> Option<Coef> {
    let w0 = 2.0 * PI * f0 / sr;
    let (a1, a2) = map_roots(&[1.0, 1.0 / (ab * q), 1.0], w0);
    let a = quad_form(a1, a2);
    let p1 = (0.5 * w0).sin().powi(2);
    let p0 = 1.0 - p1;
    let g2 = ab * ab * ab * ab;
    let r1 = (a[0] * p0 + a[1] * p1 + a[2] * 4.0 * p0 * p1) * g2;
    let r2 = (-a[0] + a[1] + 4.0 * (p0 - p1) * a[2]) * g2;
    let b0 = a[0];
    let b2 = (r1 - r2 * p1 - b0) / (4.0 * p1 * p1);
    let b1 = r2 + b0 + 4.0 * (p1 - p0) * b2;
    let b = [b0, b1, b2];
    if !(quad_room(&b) >= 0.0) {
        return None;
    }
    let nb = quad_num(&b);
    Some(Coef { b0: nb[0], b1: nb[1], b2: nb[2], a1, a2 })
}

/// The inverse filter (numerator and denominator swapped).
fn invert(c: Coef) -> Coef {
    Coef { b0: 1.0 / c.b0, b1: c.a1 / c.b0, b2: c.a2 / c.b0, a1: c.b1 / c.b0, a2: c.b2 / c.b0 }
}

/// A biquad with the shape of the analog filter up to the Nyquist frequency: the same parameters
/// and analog prototypes as `rbj`, but the response does not squash towards the top of the band
/// (an RBJ bell at 16 kHz, 48 kHz rate, is 5 dB short at 19 kHz; this one is within 0.1 dB).
///
/// - The poles are the analog poles mapped by `z = e^(s / sr)`.
/// - Bell: the numerator is fitted to gain 1 at 0 Hz and the peak at `f` (Vicanek 2016).
/// - Low-pass and shelves: the numerator is fitted to the analog magnitude at 0 Hz, one frequency
///   between and the Nyquist frequency.
/// - High-pass: a double zero at 0 Hz, and the analog gain at `f`.
/// - A cut is the exact inverse of the boost with the same settings.
/// - Notch, and any setting with no such fit: `rbj`.
///
/// Always stable and minimum phase. At 48 kHz it is within about 1 dB of the analog shape up to
/// 20 kHz for Q up to 2; the exceptions are at the corners of the range (see `tests/eq.rs`).
pub fn matched(kind: Kind, f: f64, gain_db: f64, q: f64, sr: f64) -> Coef {
    let f = f.clamp(5.0, sr * 0.49);
    let q = q.max(0.05);
    let nyq = sr * 0.5;
    let a = 10f64.powf(gain_db / 40.0);
    let ab = a.max(1.0 / a);
    let out = match kind {
        Kind::Notch => None,
        Kind::Bell => match_bell(ab, q, f, sr).map(|c| if a >= 1.0 { c } else { invert(c) }),
        Kind::LowShelf | Kind::HighShelf => {
            // designed with the poles at f / sqrt(ab), the lower corner: a low shelf as a boost, a
            // high shelf as a cut; the other sign is the inverse
            let r = ab.sqrt() / q;
            let low = kind == Kind::LowShelf;
            let (n, d) = if low {
                ([ab, ab * r, ab * ab], [ab, r, 1.0])
            } else {
                // the high shelf prototype at gain 1 / ab, scaled by ab^2
                ([1.0, r, ab], [ab * ab, ab * r, ab])
            };
            let fm = (f * ab.sqrt()).min(0.8 * nyq);
            match3(&n, &d, f, fm, sr).map(|c| if (a >= 1.0) == low { c } else { invert(c) })
        }
        Kind::LowPass => match3(&[0.0, 0.0, 1.0], &[1.0, 1.0 / q, 1.0], f, f.clamp(0.5 * nyq, 0.8 * nyq), sr),
        Kind::HighPass => {
            let w0 = 2.0 * PI * f / sr;
            let (a1, a2) = map_roots(&[1.0, 1.0 / q, 1.0], w0);
            let af = quad_form(a1, a2);
            let p1 = (0.5 * w0).sin().powi(2);
            let p0 = 1.0 - p1;
            let r = (af[0] * p0 + af[1] * p1 + af[2] * 4.0 * p0 * p1).sqrt() * q / (4.0 * p1);
            Some(Coef { b0: r, b1: -2.0 * r, b2: r, a1, a2 })
        }
    };
    match out {
        Some(c) if c.b0.is_finite() && c.b1.is_finite() && c.b2.is_finite() && c.a1.is_finite() && c.a2.is_finite() => c,
        _ => rbj(kind, f, gain_db, q, sr),
    }
}

// ---------------------------------------------------------------------- state-variable form

/// A biquad in the state-variable form (trapezoidal integrators, Simper 2013): the same transfer
/// function as its `Coef`, but the state is the two integrator values, so the coefficients can
/// change every frame, by any amount, and the output stays bounded. The direct form (`State`)
/// does not have that property: its state is a mix of old inputs and outputs scaled by the old
/// coefficients, and a jump in them can add energy without limit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Svf {
    a1: f64,
    a2: f64,
    a3: f64,
    m0: f64,
    m1: f64,
    m2: f64,
}

impl Svf {
    pub const THRU: Svf = Svf { a1: 0.25, a2: 0.25, a3: 0.25, m0: 1.0, m1: 0.0, m2: 0.0 };

    /// The state-variable form of a stable biquad.
    pub fn from_coef(c: &Coef) -> Svf {
        let d0 = 1.0 - c.a1 + c.a2;
        let s0 = 1.0 + c.a1 + c.a2;
        if !(d0 > 0.0 && s0 > 0.0) {
            return Svf::THRU;
        }
        let g = (s0 / d0).sqrt();
        let k = 2.0 * (1.0 - c.a2) / (d0 * g);
        let hp = (c.b0 - c.b1 + c.b2) / d0;
        let lp = (c.b0 + c.b1 + c.b2) / s0;
        let bp = 2.0 * (c.b0 - c.b2) / (d0 * g);
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        Svf { a1, a2, a3: g * a2, m0: hp, m1: bp - hp * k, m2: lp - hp }
    }
}

/// One state-variable biquad's state for one channel.
#[derive(Clone, Copy, Default)]
pub struct SvfState {
    ic1: f64,
    ic2: f64,
}

impl SvfState {
    #[inline(always)]
    pub fn run(&mut self, c: &Svf, x: f64) -> f64 {
        let v3 = x - self.ic2;
        let v1 = c.a1 * self.ic1 + c.a2 * v3;
        let v2 = self.ic2 + c.a2 * self.ic1 + c.a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        if self.ic1.abs() < 1e-200 {
            self.ic1 = 0.0;
        }
        if self.ic2.abs() < 1e-200 {
            self.ic2 = 0.0;
        }
        c.m0 * x + c.m1 * v1 + c.m2 * v2
    }
    pub fn clear(&mut self) {
        *self = SvfState::default();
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
