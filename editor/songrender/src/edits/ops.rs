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
pub fn shift(x: &Smp, semis: f64, speed: f64) -> Result<Smp, String> {
    if semis.abs() < 1e-6 && (speed - 1.0).abs() < 1e-6 {
        return Ok(x.clone());
    }
    let src = AudioData::stereo(x.l.clone(), x.r.clone());
    let y = engine::stretch::stretch(&src, 1.0 / speed, semis, SR)?;
    let mut out = Smp::new(y.left().to_vec(), y.right().to_vec());
    let want = round_i(x.frames() as f64 / speed).max(0) as usize;
    out.l.resize(want, 0.0);
    out.r.resize(want, 0.0);
    Ok(out)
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
