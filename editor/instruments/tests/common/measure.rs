//! What a played note measures as: loudness, attack, how it holds or fades, brightness, how much
//! of it is noise, and its pitch. Used by `tests/synth_presets.rs`.
#![allow(dead_code)]

use engine::{Device, Event};
use instruments::util::key_hz;

pub const SR: f64 = 48000.0;
/// Frames before the note starts (controllers are sent at frame 0).
const LEAD_IN: usize = 2400;

/// One note of a device: held for `hold` seconds, then `tail` seconds more. The mod wheel is set
/// before the note. Returns the two channels from the note's start (latency taken off).
pub fn note(d: &mut dyn Device, key: u8, vel: f32, wheel: f32, hold: f64, tail: f64) -> [Vec<f32>; 2] {
    note_with(d, &[], key, vel, wheel, hold, tail)
}

/// `note` with these parameters (id, value) set first.
pub fn note_with(d: &mut dyn Device, params: &[(u32, f64)], key: u8, vel: f32, wheel: f32, hold: f64, tail: f64) -> [Vec<f32>; 2] {
    let lat = d.latency() as usize;
    let on = LEAD_IN;
    let off = on + (hold * SR) as usize;
    let frames = off + (tail * SR) as usize + lat;
    let mut script = super::Script::new().event(0, Event::Cc { offset: 0, channel: 0, cc: 1, value: wheel });
    for (id, v) in params {
        script = script.param(0, *id, *v);
    }
    let script = script.on(on, key, vel, 1).off(off, key, 1);
    let [l, r] = super::render(d, SR, 256, frames, &script);
    [l[on + lat..].to_vec(), r[on + lat..].to_vec()]
}

fn fft_f(re: &mut [f64], im: &mut [f64]) {
    super::fft(re, im)
}

/// RMS of both channels over windows of `win` frames, one value every `hop` frames.
pub fn envelope(x: &[Vec<f32>; 2], win: usize, hop: usize) -> Vec<f64> {
    let n = x[0].len();
    let mut out = vec![];
    let mut s = 0;
    while s + win <= n {
        let p: f64 = (s..s + win).map(|k| (x[0][k] as f64).powi(2) + (x[1][k] as f64).powi(2)).sum::<f64>() / (2 * win) as f64;
        out.push(p.sqrt());
        s += hop;
    }
    out
}

pub fn peak(x: &[Vec<f32>; 2]) -> f64 {
    x.iter().flatten().fold(0f64, |m, v| m.max(v.abs() as f64))
}

pub fn db(a: f64) -> f64 {
    20.0 * a.max(1e-12).log10()
}

/// Loudness as BS.1770 weights it (K weighting, both channels summed), the loudest 100 ms.
pub fn loudness(x: &[Vec<f32>; 2]) -> f64 {
    // the 48 kHz coefficients of the standard: a high shelf, then a high-pass
    const B1: [f64; 3] = [1.53512485958697, -2.69169618940638, 1.19839281085285];
    const A1: [f64; 2] = [-1.69065929318241, 0.73248077421585];
    const B2: [f64; 3] = [1.0, -2.0, 1.0];
    const A2: [f64; 2] = [-1.99004745483398, 0.99007225036621];
    let filt = |x: &[f32]| -> Vec<f64> {
        let (mut s1, mut s2) = ([0f64; 2], [0f64; 2]);
        x.iter()
            .map(|v| {
                let v = *v as f64;
                let y = B1[0] * v + s1[0];
                s1[0] = B1[1] * v - A1[0] * y + s1[1];
                s1[1] = B1[2] * v - A1[1] * y;
                let z = B2[0] * y + s2[0];
                s2[0] = B2[1] * y - A2[0] * z + s2[1];
                s2[1] = B2[2] * y - A2[1] * z;
                z * z
            })
            .collect()
    };
    let (pl, pr) = (filt(&x[0]), filt(&x[1]));
    let (win, hop) = (4800, 480);
    let mut best = 0f64;
    let mut s = 0;
    while s + win <= pl.len() {
        let m = (pl[s..s + win].iter().sum::<f64>() + pr[s..s + win].iter().sum::<f64>()) / win as f64;
        best = best.max(m);
        s += hop;
    }
    -0.691 + 10.0 * best.max(1e-12).log10()
}

/// The power spectrum of frames `from..to` of the two channels' mean, averaged over Hann windows
/// of `n` frames: bins 0..=n/2.
pub fn spectrum(x: &[Vec<f32>; 2], from: usize, to: usize, n: usize) -> Vec<f64> {
    let mono: Vec<f64> = (from..to.min(x[0].len())).map(|k| 0.5 * (x[0][k] as f64 + x[1][k] as f64)).collect();
    let win: Vec<f64> = (0..n).map(|k| 0.5 - 0.5 * (std::f64::consts::TAU * k as f64 / n as f64).cos()).collect();
    let mut acc = vec![0f64; n / 2 + 1];
    let mut s = 0;
    loop {
        let mut re: Vec<f64> = (0..n).map(|k| mono.get(s + k).copied().unwrap_or(0.0) * win[k]).collect();
        let mut im = vec![0f64; n];
        fft_f(&mut re, &mut im);
        for k in 0..=n / 2 {
            acc[k] += re[k] * re[k] + im[k] * im[k];
        }
        s += n / 4;
        if s + n > mono.len() {
            break;
        }
    }
    acc
}

/// The mean frequency of a power spectrum of `n` frames, weighted by magnitude, from 20 Hz up.
pub fn centroid(pw: &[f64], n: usize) -> f64 {
    let hz = SR / n as f64;
    let lo = (20.0 / hz).ceil() as usize;
    let (mut a, mut b) = (0f64, 0f64);
    for (k, p) in pw.iter().enumerate().skip(lo) {
        let m = p.sqrt();
        a += m * k as f64 * hz;
        b += m;
    }
    if b > 0.0 { a / b } else { 0.0 }
}

/// The share of a power spectrum's energy under `below` Hz.
pub fn share_below(pw: &[f64], n: usize, below: f64) -> f64 {
    let k = (below * n as f64 / SR) as usize;
    let all: f64 = pw.iter().sum();
    if all > 0.0 { pw[..k.min(pw.len())].iter().sum::<f64>() / all } else { 0.0 }
}

/// The energy of a power spectrum in bands a third of an octave wide from 25 Hz up, as shares.
pub fn bands(pw: &[f64], n: usize) -> Vec<f64> {
    let hz = SR / n as f64;
    let mut out = vec![0f64; 30];
    for (k, p) in pw.iter().enumerate().skip(1) {
        let f = k as f64 * hz;
        if f >= 25.0 {
            let b = ((f / 25.0).log2() * 3.0) as usize;
            if b < out.len() {
                out[b] += p;
            }
        }
    }
    let all: f64 = out.iter().sum();
    out.iter().map(|v| v / all.max(1e-30)).collect()
}

/// How different two sets of band shares are: 0 the same, 1 nothing in common.
pub fn band_change(a: &[f64], b: &[f64]) -> f64 {
    0.5 * a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f64>()
}

/// How much like noise frames `from..to` are: the share of the energy between 20 Hz and 12 kHz
/// that is not in clear peaks of the spectrum. 0 is a pure tone, 1 is noise. The lowest of three
/// window lengths. The app's sound test measures the same way with the first two and from 30 Hz;
/// the longest window and the lower start are here for bass notes with a part near 33 Hz.
pub fn noise(x: &[Vec<f32>; 2], from: usize, to: usize) -> f64 {
    let two = noise_at(x, from, to, 2048).min(noise_at(x, from, to, 8192));
    if to.saturating_sub(from) >= 2 * 16384 { two.min(noise_at(x, from, to, 16384)) } else { two }
}

fn noise_at(x: &[Vec<f32>; 2], from: usize, to: usize, n: usize) -> f64 {
    let mono: Vec<f64> = (from..to.min(x[0].len())).map(|k| 0.5 * (x[0][k] as f64 + x[1][k] as f64)).collect();
    let win: Vec<f64> = (0..n).map(|k| 0.5 - 0.5 * (std::f64::consts::TAU * k as f64 / n as f64).cos()).collect();
    let (lo, hi) = (((20.0 * n as f64 / SR).ceil() as usize).max(1), ((12000.0 * n as f64 / SR) as usize).min(n / 2 - 1));
    let (mut all, mut rest) = (0f64, 0f64);
    let mut s = 0;
    loop {
        let mut re: Vec<f64> = (0..n).map(|k| mono.get(s + k).copied().unwrap_or(0.0) * win[k]).collect();
        let mut im = vec![0f64; n];
        fft_f(&mut re, &mut im);
        let pw: Vec<f64> = (lo..=hi).map(|k| re[k] * re[k] + im[k] * im[k]).collect();
        const NEAR: usize = 12;
        let floors: Vec<f64> = (0..pw.len())
            .map(|k| {
                let mut near: Vec<f64> = pw[k.saturating_sub(NEAR)..(k + NEAR + 1).min(pw.len())].to_vec();
                near.sort_by(|a, b| a.total_cmp(b));
                near[near.len() / 4]
            })
            .collect();
        let mut is_peak = vec![false; pw.len()];
        for k in 1..pw.len().saturating_sub(1) {
            if pw[k] > pw[k - 1] && pw[k] >= pw[k + 1] && pw[k] >= 19.0 * floors[k] {
                for m in is_peak.iter_mut().take((k + 4).min(pw.len())).skip(k.saturating_sub(3)) {
                    *m = true;
                }
            }
        }
        all += pw.iter().sum::<f64>();
        rest += pw.iter().zip(&is_peak).filter(|(_, p)| !**p).map(|(v, _)| *v).sum::<f64>();
        s += n / 2;
        if s + n / 2 >= mono.len() {
            break;
        }
    }
    if all <= 0.0 { 0.0 } else { (rest / all).clamp(0.0, 1.0) }
}

/// The pitch of frames `from..to` near `hz`: (cents away from `hz`, how far the pitch moves
/// around its mean in cents). The signal is shifted down by `hz` and averaged over whole periods,
/// which leaves only what is within a few semitones of `hz`; the turn of its phase from frame to
/// frame is the pitch, weighted by its power. None when there is next to nothing near `hz`.
pub fn pitch_near(x: &[Vec<f32>; 2], from: usize, to: usize, hz: f64) -> Option<(f64, f64)> {
    let to = to.min(x[0].len());
    if to <= from {
        return None;
    }
    let w = std::f64::consts::TAU * hz / SR;
    let mut re: Vec<f64> = (from..to).map(|k| 0.5 * (x[0][k] as f64 + x[1][k] as f64) * (w * k as f64).cos()).collect();
    let mut im: Vec<f64> = (from..to).map(|k| -0.5 * (x[0][k] as f64 + x[1][k] as f64) * (w * k as f64).sin()).collect();
    // a mean over whole periods, about 30 ms (fewer when the sound is short), twice
    let fit = (re.len() as f64 / 4.0 * hz / SR).floor();
    let periods = (0.03 * hz).ceil().max(4.0).min(fit);
    if periods < 2.0 {
        return None;
    }
    let len = (periods * SR / hz).round() as usize;
    let mean = |v: &mut Vec<f64>| {
        let mut sum = 0.0;
        let src = v.clone();
        for k in 0..src.len() {
            sum += src[k];
            if k >= len {
                sum -= src[k - len];
            }
            v[k] = sum / len as f64;
        }
    };
    for v in [&mut re, &mut im] {
        mean(v);
        mean(v);
    }
    let all: f64 = (from..to).map(|k| (0.5 * (x[0][k] as f64 + x[1][k] as f64)).powi(2)).sum::<f64>() / (to - from) as f64;
    let (mut sw, mut sf, mut sff) = (0f64, 0f64, 0f64);
    for k in 2 * len..re.len() {
        let (a, b, c, d) = (re[k], im[k], re[k - 1], im[k - 1]);
        let turn = (b * c - a * d).atan2(a * c + b * d);
        let pw = a * a + b * b;
        let f = hz + turn / std::f64::consts::TAU * SR;
        sw += pw;
        sf += pw * f;
        sff += pw * f * f;
    }
    let part = sw / (re.len() - 2 * len) as f64;
    // the part near `hz` holds at least a thousandth of the power (two sides: 2 * part)
    if all <= 0.0 || 2.0 * part < 1e-3 * all {
        return None;
    }
    let f = sf / sw;
    let var = (sff / sw - f * f).max(0.0);
    Some((1200.0 * (f / hz).log2(), 1200.0 * ((f + var.sqrt()) / f).log2()))
}

/// Everything measured about one held note.
#[derive(Clone, Debug)]
pub struct Measured {
    /// K-weighted loudness of the loudest 100 ms, in dB.
    pub loud: f64,
    pub peak_db: f64,
    /// Milliseconds to half the peak.
    pub attack_ms: f64,
    /// The level at the end of the hold against the loudest 100 ms, in dB.
    pub end_db: f64,
    /// The level a quarter into the hold against the level at its end, in dB.
    pub early_db: f64,
    /// Milliseconds from the loudest point to a tenth of it while held. None: it never falls so far.
    pub fade_ms: Option<f64>,
    /// Mean frequency in Hz while it sounds.
    pub centroid: f64,
    /// Share of the energy under 300 Hz.
    pub low: f64,
    /// The energy above 1500 Hz over the whole held note (not a share: to compare two notes).
    pub high: f64,
    /// 0 a pure tone, 1 noise.
    pub noise: f64,
    /// Band shares, to compare two notes.
    pub bands: Vec<f64>,
    /// Cents from the pitch asked about, and how far the pitch moves around its mean.
    pub pitch: Option<(f64, f64)>,
    /// The largest step between two frames after the key is up, against the largest in the last
    /// 200 ms before.
    pub release_step: f64,
    pub hold_step: f64,
    /// The largest value in the first quarter millisecond, against the peak.
    pub first: f64,
    /// The largest value in the last 10 ms of the render.
    pub last: f64,
}

/// Measure a note rendered by `note` with this `hold`. `pitch_hz` is the pitch to look for and
/// `settle` the seconds after the start that the pitch is left to settle.
pub fn measure(x: &[Vec<f32>; 2], hold: f64, pitch_hz: Option<f64>, settle: f64) -> Measured {
    let hold_n = ((hold * SR) as usize).min(x[0].len());
    let held = [x[0][..hold_n].to_vec(), x[1][..hold_n].to_vec()];
    let pk = peak(x);
    let attack = (0..hold_n).position(|k| (x[0][k].abs().max(x[1][k].abs())) as f64 >= 0.5 * peak(&held)).unwrap_or(0) as f64 / SR * 1000.0;
    // 100 ms windows every 10 ms
    let e100 = envelope(&held, 4800, 480);
    let top = e100.iter().fold(0f64, |m, v| m.max(*v));
    let at = |frac: f64| e100[((e100.len() - 1) as f64 * frac) as usize];
    let end = *e100.last().unwrap();
    // 20 ms windows every 5 ms
    let e20 = envelope(&held, 960, 240);
    let top20 = e20.iter().fold(0f64, |m, v| m.max(*v));
    let i_top = e20.iter().position(|v| *v >= top20 * 0.999).unwrap_or(0);
    let i_last = e20.iter().rposition(|v| *v > top20 * 0.1).unwrap_or(0);
    let fade_ms = (i_last + 8 < e20.len()).then(|| (i_last + 1).saturating_sub(i_top) as f64 * 5.0);
    // while it sounds: from the first to the last 20 ms window above a tenth
    let i_first = e20.iter().position(|v| *v > top20 * 0.1).unwrap_or(0);
    let (from, to) = (i_first * 240, (i_last * 240 + 960).min(hold_n));
    let n = 8192;
    let pw = spectrum(x, from, to, n);
    let pitch = pitch_hz.and_then(|hz| {
        let start = (settle * SR) as usize;
        // to where the level is still a twentieth of the top
        let stop = e20.iter().rposition(|v| *v > top20 * 0.05).map(|k| k * 240 + 960).unwrap_or(hold_n).min(hold_n);
        pitch_near(x, start, stop, hz)
    });
    let step = |a: &[f32]| a.windows(2).map(|w| (w[1] - w[0]).abs() as f64).fold(0.0, f64::max);
    let before = hold_n.saturating_sub(9600);
    let hold_step = step(&x[0][before..hold_n]).max(step(&x[1][before..hold_n]));
    // from 2 ms after the key is up: the envelope has turned by then
    let after = (hold_n + 96).min(x[0].len());
    let release_step = step(&x[0][after..]).max(step(&x[1][after..]));
    let first = x.iter().flat_map(|c| c[..12].iter()).fold(0f64, |m, v| m.max(v.abs() as f64)) / pk.max(1e-12);
    let len = x[0].len();
    let last = x.iter().flat_map(|c| c[len - 480..].iter()).fold(0f64, |m, v| m.max(v.abs() as f64));
    Measured {
        loud: loudness(x),
        peak_db: db(pk),
        attack_ms: attack,
        end_db: db(end / top.max(1e-12)),
        early_db: db(at(0.25) / end.max(1e-12)),
        fade_ms,
        centroid: centroid(&pw, n),
        low: share_below(&pw, n, 300.0),
        high: {
            let all = spectrum(x, 0, hold_n, n);
            all[(1500.0 * n as f64 / SR) as usize..].iter().sum()
        },
        noise: noise(x, from, to),
        bands: bands(&pw, n),
        pitch,
        release_step,
        hold_step,
        first,
        last,
    }
}

/// The pitch a key plays, `semis` semitones away.
pub fn hz_of(key: u8, semis: i32) -> f64 {
    key_hz(key as f64 + semis as f64)
}
