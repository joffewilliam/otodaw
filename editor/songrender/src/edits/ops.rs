//! The audio side of each edit, as `edit.Editor._build` runs it. Float32 arithmetic follows NumPy's
//! (a float32 array times a Python float stays float32), so the plain edits give Python's samples
//! bit for bit.

use crate::resample::resample_poly;
use engine::clip::AudioData;
use music_model::edit::Time;

pub const SR: f64 = 48000.0;

/// A sample being built: planar stereo and its slices.
#[derive(Clone, Debug, Default)]
pub struct Smp {
    pub l: Vec<f32>,
    pub r: Vec<f32>,
    pub slices: Vec<(usize, usize)>,
}

impl Smp {
    pub fn new(l: Vec<f32>, r: Vec<f32>) -> Smp {
        Smp { l, r, slices: vec![] }
    }
    pub fn frames(&self) -> usize {
        self.l.len()
    }
    pub fn ch(&self) -> [&[f32]; 2] {
        [&self.l, &self.r]
    }
    fn map(&mut self, f: impl Fn(f32) -> f32) {
        for v in self.l.iter_mut().chain(self.r.iter_mut()) {
            *v = f(*v);
        }
    }
}

/// Python's int(round(v)) (half to even).
pub fn round_i(v: f64) -> i64 {
    crate::analysis::key::py_round(v) as i64
}

/// `fx.db2a`.
pub fn db2a(d: f64) -> f64 {
    10f64.powf(d / 20.0)
}

/// Seconds of an edit time at the song tempo.
pub fn seconds(t: &Time, bpm: f64) -> f64 {
    match t {
        Time::S(s) => *s,
        Time::B(b) => b * 60.0 / bpm,
        Time::End => 0.0,
    }
}

/// Time stretch and pitch shift (Python: Rubber Band through Pedalboard, high quality; here
/// Signalsmith Stretch through the engine). `speed` is Rubber Band's stretch factor (input length
/// over output length); the output is round(n / speed) frames, as Rubber Band's.
///
/// A pitch shift is not Signalsmith's own transposition: that lands up to 0.2 semitones off on
/// plain sines (38 Hz +0.15 gives +0.125, 55 Hz +1 gives +1.196), too far for `tune`. Its time
/// stretch keeps the pitch within 0.001 semitones, so the shift is a stretch by the pitch ratio
/// with no transposition, then a resample back to length (`varispeed`), which moves every
/// frequency by exactly that ratio.
pub fn shift(x: &Smp, semis: f64, speed: f64) -> Result<Smp, String> {
    if semis.abs() < 1e-6 && (speed - 1.0).abs() < 1e-6 {
        return Ok(x.clone());
    }
    let want = round_i(x.frames() as f64 / speed).max(0) as usize;
    let src = AudioData::stereo(x.l.clone(), x.r.clone());
    let mut out = if semis.abs() < 1e-6 {
        let y = engine::stretch::stretch(&src, 1.0 / speed, 0.0, SR)?;
        Smp::new(y.left().to_vec(), y.right().to_vec())
    } else {
        let p = 2f64.powf(semis / 12.0);
        let y = engine::stretch::stretch(&src, p / speed, 0.0, SR)?;
        Smp::new(varispeed(y.left(), p, want), varispeed(y.right(), p, want))
    };
    out.l.resize(want, 0.0);
    out.r.resize(want, 0.0);
    Ok(out)
}

/// `n` frames of a clip's sample read along a warp map (`at`: output frame -> source frame), and
/// `semis` semitones up, by the same route as `shift`: a stretch, then a resample back to length.
pub fn warp(x: &AudioData, n: usize, looped: Option<(usize, usize)>, at: &dyn Fn(f64) -> f64, semis: f64) -> Result<Smp, String> {
    if semis.abs() < 1e-6 {
        let y = engine::stretch::warp(x, n, looped, at, SR)?;
        return Ok(Smp::new(y.left().to_vec(), y.right().to_vec()));
    }
    let p = 2f64.powf(semis / 12.0);
    let long = round_i(n as f64 * p).max(1) as usize;
    let y = engine::stretch::warp(x, long, looped, &|j| at(j / p), SR)?;
    let mut out = Smp::new(varispeed(y.left(), p, n), varispeed(y.right(), p, n));
    out.l.resize(n, 0.0);
    out.r.resize(n, 0.0);
    Ok(out)
}

/// Zero crossings of the varispeed kernel on each side, at the lower of the two rates.
const VS_HALF: usize = 32;
/// Table points per zero crossing (linear between them).
const VS_RES: usize = 512;
/// Kaiser beta of the kernel window (stop band about -100 dB).
const VS_BETA: f64 = 10.0;

/// The windowed sinc kernel at u zero crossings, u in 0..=VS_HALF, tabled.
fn vs_table() -> &'static [f64] {
    static T: std::sync::OnceLock<Vec<f64>> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        use crate::resample::{bessel_i0, sinc};
        let i0b = bessel_i0(VS_BETA);
        (0..=VS_HALF * VS_RES + 1)
            .map(|i| {
                let u = i as f64 / VS_RES as f64;
                let r = (u / VS_HALF as f64).min(1.0);
                sinc(u) * bessel_i0(VS_BETA * (1.0 - r * r).max(0.0).sqrt()) / i0b
            })
            .collect()
    })
}

/// `x` read every `step` frames (step 2 = an octave up, half as long), `n` frames out: a band
/// limited resample by any ratio. Frame k is x at k * step; past the ends x is silent. Going up the
/// kernel's cut off follows the lower rate (0.95 of its Nyquist), so nothing folds back.
pub fn varispeed(x: &[f32], step: f64, n: usize) -> Vec<f32> {
    let t = vs_table();
    let fc = 0.95 * (1.0 / step).min(1.0);
    let reach = VS_HALF as f64 / fc;
    let len = x.len() as i64;
    let kern = |d: f64| -> f64 {
        let u = (d * fc).abs() * VS_RES as f64;
        let i = u as usize;
        if i >= VS_HALF * VS_RES {
            return 0.0;
        }
        let f = u - i as f64;
        t[i] + (t[i + 1] - t[i]) * f
    };
    crate::resample::par_map(n, |k| {
        let pos = k as f64 * step;
        let a = ((pos - reach).ceil() as i64).max(0);
        let b = ((pos + reach).floor() as i64).min(len - 1);
        let mut s = 0.0;
        for i in a..=b {
            s += x[i as usize] as f64 * kern(i as f64 - pos);
        }
        s * fc
    })
    .into_iter()
    .map(|v| v as f32)
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frequency from zero crossings in the middle half.
    fn freq(x: &[f32]) -> f64 {
        let (a, b) = (x.len() / 4, 3 * x.len() / 4);
        let (mut first, mut last, mut count) = (None::<f64>, 0f64, 0usize);
        for i in a + 1..b {
            if x[i - 1] <= 0.0 && x[i] > 0.0 {
                // the crossing between i-1 and i
                let t = (i - 1) as f64 + x[i - 1] as f64 / (x[i - 1] - x[i]) as f64;
                if first.is_none() {
                    first = Some(t);
                } else {
                    count += 1;
                }
                last = t;
            }
        }
        count as f64 * SR / (last - first.unwrap())
    }

    fn sine(hz: f64, n: usize) -> Vec<f32> {
        (0..n).map(|i| ((2.0 * std::f64::consts::PI * hz * i as f64 / SR).sin() * 0.5) as f32).collect()
    }

    fn rms(x: &[f32]) -> f64 {
        let m = &x[x.len() / 4..3 * x.len() / 4];
        (m.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / m.len() as f64).sqrt()
    }

    #[test]
    fn varispeed_moves_pitch_exactly() {
        for (hz, step) in [(38.0, 1.0089), (440.0, 2.0), (1000.0, 0.7), (5000.0, 1.5)] {
            let x = sine(hz, 48000);
            let n = (x.len() as f64 / step) as usize;
            let y = varispeed(&x, step, n);
            assert_eq!(y.len(), n);
            let c = 1200.0 * (freq(&y) / (hz * step)).log2();
            assert!(c.abs() < 0.05, "{hz} Hz step {step}: {c} cents off");
            assert!((rms(&y) / rms(&x) - 1.0).abs() < 1e-3, "{hz} Hz step {step}: level {}", rms(&y) / rms(&x));
        }
        // above the new Nyquist: removed, not folded back
        let y = varispeed(&sine(20000.0, 48000), 2.0, 24000);
        assert!(rms(&y) < 1e-4, "20 kHz an octave up: rms {}", rms(&y));
    }

    #[test]
    fn shift_is_in_tune() {
        for (hz, semis) in [(38.0, 0.15), (55.0, 1.0), (110.0, -3.0), (440.0, 4.0)] {
            let x = sine(hz, 96000);
            let y = shift(&Smp::new(x.clone(), x), semis, 1.0).unwrap();
            assert_eq!(y.frames(), 96000);
            let got = 12.0 * (freq(&y.l) / hz).log2();
            assert!((got - semis).abs() < 0.01, "{hz} Hz {semis:+}: got {got:+.4}");
        }
        // with a stretch: the length is round(n / speed), the pitch as asked
        let x = sine(220.0, 48000);
        let y = shift(&Smp::new(x.clone(), x), 2.0, 0.8).unwrap();
        assert_eq!(y.frames(), 60000);
        let got = 12.0 * (freq(&y.l) / 220.0).log2();
        assert!((got - 2.0).abs() < 0.01, "stretched: got {got:+.4}");
    }
}

/// `trim a b`: frames a..b, past the end padded with silence.
pub fn trim(x: &Smp, a: &Time, b: &Time, bpm: f64) -> Option<Smp> {
    let n = x.frames();
    let pos = |t: &Time| -> i64 {
        match t {
            Time::End => n as i64,
            _ => round_i(seconds(t, bpm) * SR),
        }
    };
    let (a, b) = (pos(a), pos(b));
    if b <= a || a >= n as i64 {
        return None;
    }
    // Python slices x[:, a:a + take] with a possibly negative: count from the end
    let len = (b - a) as usize;
    let take = (b.min(n as i64) - a).max(0) as usize;
    let a0 = if a < 0 { (a + n as i64).max(0) as usize } else { a as usize };
    let mut l = vec![0f32; len];
    let mut r = vec![0f32; len];
    let end = (a0 + take).min(n);
    let k = end.saturating_sub(a0).min(take);
    l[..k].copy_from_slice(&x.l[a0..a0 + k]);
    r[..k].copy_from_slice(&x.r[a0..a0 + k]);
    Some(Smp::new(l, r))
}

/// `fade in|out t`: a squared ramp over min(n, round(t * sr)) frames.
pub fn fade(x: &mut Smp, out: bool, t: &Time, bpm: f64) {
    let n = x.frames();
    let k = (round_i(seconds(t, bpm) * SR).max(0) as usize).min(n);
    if k == 0 {
        return;
    }
    // np.linspace(0, 1, k, endpoint=False, dtype=float32) ** 2: i * (1 / k) in f64, then f32
    let step = 1.0 / k as f64;
    let ramp: Vec<f32> = (0..k)
        .map(|i| {
            let v = (i as f64 * step) as f32;
            v * v
        })
        .collect();
    for c in [&mut x.l, &mut x.r] {
        if out {
            for i in 0..k {
                c[n - k + i] *= ramp[k - 1 - i];
            }
        } else {
            for i in 0..k {
                c[i] *= ramp[i];
            }
        }
    }
}

pub fn reverse(x: &mut Smp) {
    x.l.reverse();
    x.r.reverse();
    x.slices.clear();
}

/// Slice starts every `beats` beats: Python's range(0, n, int(round(beats * 60 / bpm * sr))).
/// (`instruments::slices::by_beats` steps by the exact fraction instead, so its points drift
/// from these by up to a frame per slice.)
pub fn beat_starts(n: usize, beats: f64, bpm: f64) -> Vec<usize> {
    let step = round_i(beats * 60.0 / bpm * SR).max(1) as usize;
    (0..n).step_by(step).collect()
}

/// `chop at`: 0 and the given times as frames, in order, each once, inside the sample.
pub fn starts_at(ts: &[Time], n: usize, bpm: f64) -> Vec<usize> {
    let mut v: Vec<usize> = vec![0];
    for t in ts {
        let f = round_i(seconds(t, bpm) * SR);
        if f > 0 && (f as usize) < n {
            v.push(f as usize);
        }
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// The slices cut to the sample's `n` frames, those still longer than 32 frames. A chop measures
/// its slices on the audio at its place, so an edit after it that shortens the audio (a `trim`, a
/// faster `stretch`) can leave slices that end, or start, past the new end.
pub fn slices_within(slices: &[(usize, usize)], n: usize) -> Vec<(usize, usize)> {
    slices.iter().map(|&(a, b)| (a.min(n), b.min(n))).filter(|&(a, b)| b > a && b - a > 32).collect()
}

/// Slices from their starts: [start, next start), longer than 32 frames.
pub fn slices_from(starts: &[usize], n: usize) -> Vec<(usize, usize)> {
    let mut out = vec![];
    for (i, &a) in starts.iter().enumerate() {
        let b = starts.get(i + 1).copied().unwrap_or(n);
        if b > a && b - a > 32 {
            out.push((a, b));
        }
    }
    out
}

/// `layer`: own * db2a(own_db) + other * db2a(gain_db), as long as the longer one.
pub fn layer(x: &Smp, other: &Smp, gain_db: f64, own_db: f64) -> Smp {
    let n = x.frames().max(other.frames());
    let (go, gt) = (db2a(own_db) as f32, db2a(gain_db) as f32);
    let mut l = vec![0f32; n];
    let mut r = vec![0f32; n];
    for i in 0..x.frames() {
        l[i] += x.l[i] * go;
        r[i] += x.r[i] * go;
    }
    for i in 0..other.frames() {
        l[i] += other.l[i] * gt;
        r[i] += other.r[i] * gt;
    }
    Smp::new(l, r)
}

/// `fx.oversampled(fn, x, os)`: upsample with resample_poly, shape, downsample, first n frames.
fn oversampled(x: &[f32], os: usize, f: impl Fn(f64) -> f64) -> Vec<f32> {
    let xd: Vec<f64> = x.iter().map(|v| *v as f64).collect();
    let up: Vec<f64> = resample_poly(&xd, os, 1).into_iter().map(f).collect();
    let mut dn = resample_poly(&up, 1, os);
    dn.truncate(x.len());
    dn.into_iter().map(|v| v as f32).collect()
}

/// `drive d`: tanh(x * g) / g at 2x, output RMS matched to the input.
pub fn drive(x: &Smp, d: f64) -> Smp {
    let g = db2a(d);
    let shape = |u: f64| (u * g).tanh() / g;
    let (yl, yr) = std::thread::scope(|s| {
        let a = s.spawn(|| oversampled(&x.l, 2, shape));
        let b = oversampled(&x.r, 2, shape);
        (a.join().unwrap(), b)
    });
    let rx = crate::analysis::rms(x.ch());
    let ry = crate::analysis::rms([&yl, &yr]);
    let k = if ry > 0.0 { rx / ry } else { 1.0 } as f32;
    Smp::new(yl.into_iter().map(|v| v * k).collect(), yr.into_iter().map(|v| v * k).collect())
}

/// `normalize p`: peak to p dB.
pub fn normalize(x: &mut Smp, p: f64) {
    let pk = crate::analysis::peak(x.ch()) as f64;
    if pk > 0.0 {
        let k = (db2a(p) / pk) as f32;
        x.map(|v| v * k);
    }
}

/// The frames `from..to` of a sample of `n` frames, as `trim` counts them (a time is rounded to a
/// frame), cut to the sample. None when nothing is left.
pub fn span(n: usize, from: &Time, to: &Time, bpm: f64) -> Option<(usize, usize)> {
    let pos = |t: &Time| -> i64 {
        match t {
            Time::End => n as i64,
            _ => round_i(seconds(t, bpm) * SR),
        }
    };
    let (a, b) = (pos(from).clamp(0, n as i64), pos(to).clamp(0, n as i64));
    (b > a).then_some((a as usize, b as usize))
}

/// `silence a b`: the frames a..b set to zero.
pub fn silence(x: &mut Smp, a: usize, b: usize) {
    for c in [&mut x.l, &mut x.r] {
        c[a..b].fill(0.0);
    }
}

/// `gain d`, or `part a b gain d`: frames a..b louder or quieter by d dB.
pub fn gain(x: &mut Smp, a: usize, b: usize, d: f64) {
    let k = db2a(d) as f32;
    for c in [&mut x.l, &mut x.r] {
        for v in &mut c[a..b] {
            *v *= k;
        }
    }
}

/// `part a b fade in|out`: the squared ramp of `fade`, over frames a..b.
pub fn fade_part(x: &mut Smp, a: usize, b: usize, out: bool) {
    let k = b - a;
    let step = 1.0 / k as f64;
    for c in [&mut x.l, &mut x.r] {
        for i in 0..k {
            let u = if out { k - 1 - i } else { i };
            let v = (u as f64 * step) as f32;
            c[a + i] *= v * v;
        }
    }
}

/// `part a b reverse`: frames a..b played backwards.
pub fn reverse_part(x: &mut Smp, a: usize, b: usize) {
    x.l[a..b].reverse();
    x.r[a..b].reverse();
    x.slices.clear();
}

/// `part a b normalize p`: the peak of frames a..b to p dB.
pub fn normalize_part(x: &mut Smp, a: usize, b: usize, p: f64) {
    let pk = x.l[a..b].iter().chain(&x.r[a..b]).fold(0f32, |m, v| m.max(v.abs())) as f64;
    if pk > 0.0 {
        gain(x, a, b, p - 20.0 * pk.log10());
    }
}

#[cfg(test)]
mod part_tests {
    use super::*;

    fn ramp(n: usize) -> Smp {
        let l: Vec<f32> = (0..n).map(|i| (i + 1) as f32 / n as f32).collect();
        Smp::new(l.clone(), l.iter().map(|v| -v).collect())
    }

    #[test]
    fn a_span_is_counted_in_frames_and_cut_to_the_sample() {
        let n = 48000;
        assert_eq!(span(n, &Time::S(0.25), &Time::S(0.5), 120.0), Some((12000, 24000)));
        assert_eq!(span(n, &Time::S(0.5), &Time::End, 120.0), Some((24000, 48000)));
        assert_eq!(span(n, &Time::B(1.0), &Time::B(2.0), 120.0), Some((24000, 48000)));
        // past the end is cut; nothing left, or backwards, is None
        assert_eq!(span(n, &Time::S(0.5), &Time::S(9.0), 120.0), Some((24000, 48000)));
        assert_eq!(span(n, &Time::S(2.0), &Time::S(3.0), 120.0), None);
        assert_eq!(span(n, &Time::S(0.5), &Time::S(0.5), 120.0), None);
        assert_eq!(span(n, &Time::S(0.5), &Time::S(0.25), 120.0), None);
    }

    #[test]
    fn silence_gain_reverse_and_fades_touch_only_their_frames() {
        let x = ramp(100);
        let mut y = ramp(100);
        silence(&mut y, 20, 40);
        assert!(y.l[..20] == x.l[..20] && y.l[40..] == x.l[40..] && y.l[20..40].iter().all(|v| *v == 0.0) && y.r[20..40].iter().all(|v| *v == 0.0));
        let mut y = ramp(100);
        gain(&mut y, 50, 100, -6.0);
        let k = db2a(-6.0) as f32;
        assert!(y.l[..50] == x.l[..50] && (50..100).all(|i| y.l[i] == x.l[i] * k && y.r[i] == x.r[i] * k));
        let mut y = ramp(100);
        reverse_part(&mut y, 10, 30);
        assert!(y.l[..10] == x.l[..10] && y.l[30..] == x.l[30..]);
        assert!((0..20).all(|i| y.l[10 + i] == x.l[29 - i]));
        // a fade is the same squared ramp as `fade`: whole-range fade out equals fade out over the whole sample
        let mut a = ramp(100);
        fade_part(&mut a, 0, 100, true);
        let mut b = ramp(100);
        fade(&mut b, true, &Time::S(100.0 / SR), 120.0);
        assert!(a.l == b.l && a.r == b.r);
        let mut c = ramp(100);
        fade_part(&mut c, 40, 60, false);
        assert!(c.l[..40] == x.l[..40] && c.l[60..] == x.l[60..] && c.l[40] == 0.0 && c.l[59] < x.l[59]);
    }

    #[test]
    fn a_part_is_normalised_to_its_own_peak() {
        let mut y = ramp(100);
        // frames 0..50 peak at 0.5; bring them to -6 dB (0.501)
        normalize_part(&mut y, 0, 50, -6.0);
        let pk = y.l[..50].iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!((pk as f64 - db2a(-6.0)).abs() < 1e-6, "{pk}");
        assert!(y.l[50..] == ramp(100).l[50..]);
    }
}
