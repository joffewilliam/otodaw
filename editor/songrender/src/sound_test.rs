//! The sound test: what test notes show about an instrument's sound (docs/plughost.md, "Sound
//! test"). `run` plays the notes on a `Player` (a hosted plugin, or a made-up instrument in the
//! tests) and measures:
//!
//! - whether it makes a sound at all, and how long it took to load before it did;
//! - the lowest and highest keys that play;
//! - from one held note: how fast it starts, whether it holds, how bright it is, how long it
//!   takes to fade and how much of it is noise;
//! - from a few held notes: how the pitch heard relates to the key played.
//!
//! Nothing here knows about plugins or files, so it runs on every platform.

use rustfft::{num_complex::Complex, Fft, FftPlanner};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The sample rate and block size the test notes are played at.
pub const RATE: f64 = 48000.0;
pub const BLOCK: usize = 256;
/// A note sounds when its peak passes this.
pub const AUDIBLE: f32 = 1e-3;

/// Blocks a key gets to start sounding (160 ms).
const LISTEN: usize = 30;
/// Blocks a held key gets to start sounding (2 s): a sound with a slow start.
const SLOW: usize = 375;
/// The most blocks a key gets to start sounding (3.2 s).
const LONGEST: usize = 600;
/// A note's tail has ended after this many blocks in a row without sound (1 s: longer than the
/// gap between the echoes of a delay).
const QUIET: usize = 188;
/// The longest wait for a tail to end (10 s), then the instrument is reset.
const TAIL_CAP: usize = 1875;
/// The held note: 3 s. The first 1.5 s give the attack, the hold and the tone.
const HELD_BLOCKS: usize = 563;
const DESCRIBE_S: f64 = 1.5;
/// The other notes the pitch is measured on: 1 s each.
const PITCH_BLOCKS: usize = 188;
/// How many notes the pitch is measured on, the held note included.
const PITCH_NOTES: usize = 4;
/// Keys tried together at the edges of the range: when none of them sounds, none plays.
const GROUP: usize = 4;
/// A key plays when its note reaches this share of the level of the first note heard.
const PLAYS: f32 = 0.03;
/// A tail has ended when it is under this share of the loudest note so far.
const ENDED: f32 = 0.01;

fn top(a: &[f32]) -> f32 {
    a.iter().fold(0f32, |m, x| m.max(if x.is_finite() { x.abs() } else { 0.0 }))
}

fn rms(a: &[f32]) -> f32 {
    (a.iter().map(|x| x * x).sum::<f32>() / a.len().max(1) as f32).sqrt()
}

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    if s.is_empty() { 0.0 } else { s[s.len() / 2] }
}

fn midi_of(hz: f64) -> f64 {
    69.0 + 12.0 * (hz / 440.0).log2()
}

// ---------------------------------------------------------------- one held note

/// Facts about one held note of a sound.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    /// Milliseconds to half the peak.
    pub attack_ms: i64,
    /// It keeps playing while held, rather than fading out.
    pub sustains: bool,
    /// dark, warm or bright.
    pub tone: String,
    /// The same for two sounds that play the same audio.
    pub fingerprint: String,
    /// The mean frequency in Hz: higher is brighter.
    pub mean_hz: f64,
    pub decay_ms: i64,
    pub noise: f64,
}

/// Facts about a held note `a` (from its note-on). The attack, the hold, the tone and the mean
/// frequency are from its first 1.5 s; the fade and the noise from all of it.
pub fn describe(a: &[f32], rate: f64) -> Held {
    let all = a;
    let a = &a[..a.len().min((DESCRIBE_S * rate) as usize)];
    let peak = top(a);
    let attack = a.iter().position(|x| x.abs() >= peak * 0.5).unwrap_or(0) as f64 / rate * 1000.0;
    let at = |s: f64| ((s * rate) as usize).min(a.len());
    let (early, late) = (rms(&a[at(0.1)..at(0.4)]), rms(&a[at(1.0)..at(1.5)]));
    // the mean frequency of a signal, from how fast it moves against how big it is
    let moved = (a.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f32>() / a.len().max(1) as f32).sqrt();
    let mean_hz = (moved / rms(a).max(1e-9)) as f64 * rate / std::f64::consts::TAU;
    let tone = if mean_hz < 500.0 { "dark" } else if mean_hz < 1800.0 { "warm" } else { "bright" };
    Held {
        attack_ms: attack.round() as i64,
        sustains: late >= early * 0.4,
        tone: tone.to_string(),
        fingerprint: format!("{:.5}/{mean_hz:.1}", rms(a)),
        mean_hz: (mean_hz * 10.0).round() / 10.0,
        decay_ms: decay_ms(all, rate),
        noise: (noise(all, rate) * 1000.0).round() / 1000.0,
    }
}

/// Milliseconds a held note `a` takes to fall to a tenth of its peak, 0 when it holds. A note
/// that is still above a tenth at its end but falling gets the time its fall would take; one
/// that falls slower than 2 dB a second holds.
pub fn decay_ms(a: &[f32], rate: f64) -> i64 {
    let w = ((rate * 0.01) as usize).max(1);
    let raw: Vec<f32> = a.chunks(w).map(top).collect();
    // the highest of 50 ms, so the dips of a slow wave or a tremolo don't count as a fall
    let env: Vec<f32> = (0..raw.len()).map(|i| raw[i.saturating_sub(2)..(i + 3).min(raw.len())].iter().fold(0f32, |m, x| m.max(*x))).collect();
    let peak = env.iter().fold(0f32, |m, x| m.max(*x));
    if peak < 1e-5 {
        return 0;
    }
    let ip = env.iter().position(|e| *e >= peak * 0.999).unwrap_or(0);
    let last = env.iter().rposition(|e| *e > peak * 0.1).unwrap_or(ip);
    if last + 6 < env.len() {
        return ((last + 1).saturating_sub(ip) * 10) as i64;
    }
    // still above a tenth at the end: the slope of its level in dB over time
    let pts: Vec<(f64, f64)> = env[ip..].iter().enumerate().filter(|(_, e)| **e > 0.0).map(|(i, e)| (i as f64 * 0.01, 20.0 * (*e as f64).log10())).collect();
    if pts.len() < 50 {
        return 0;
    }
    let n = pts.len() as f64;
    let (mx, my) = (pts.iter().map(|p| p.0).sum::<f64>() / n, pts.iter().map(|p| p.1).sum::<f64>() / n);
    let sxx: f64 = pts.iter().map(|p| (p.0 - mx).powi(2)).sum();
    let slope = pts.iter().map(|p| (p.0 - mx) * (p.1 - my)).sum::<f64>() / sxx.max(1e-12);
    if slope > -2.0 {
        return 0;
    }
    (20.0 / -slope * 1000.0).round() as i64
}

/// How much like noise `a` is: the share of its energy that is not in clear peaks of its
/// spectrum. 0 is a pure tone, 1 is noise. The lower of two frame lengths: long frames tell the
/// close harmonics of a low note apart, short ones follow a pitch that moves.
pub fn noise(a: &[f32], rate: f64) -> f64 {
    noise_at(a, rate, 2048).min(noise_at(a, rate, 8192))
}

fn noise_at(a: &[f32], rate: f64, n: usize) -> f64 {
    if top(a) < 1e-6 {
        return 0.0;
    }
    let fft = FftPlanner::<f64>::new().plan_fft_forward(n);
    let win: Vec<f64> = (0..n).map(|k| 0.5 - 0.5 * (std::f64::consts::TAU * k as f64 / n as f64).cos()).collect();
    let (lo, hi) = (((30.0 * n as f64 / rate).ceil() as usize).max(1), ((12000.0 * n as f64 / rate) as usize).min(n / 2 - 1));
    let mut buf = vec![Complex::new(0.0, 0.0); n];
    let (mut all, mut rest) = (0f64, 0f64);
    let mut s = 0;
    loop {
        for k in 0..n {
            buf[k] = Complex::new(a.get(s + k).copied().unwrap_or(0.0) as f64 * win[k], 0.0);
        }
        fft.process(&mut buf);
        let pw: Vec<f64> = (lo..=hi).map(|k| buf[k].norm_sqr()).collect();
        // the level between the peaks: the lower quarter of the 25 bins around each bin
        const NEAR: usize = 12;
        let floors: Vec<f64> = (0..pw.len())
            .map(|k| {
                let mut near: Vec<f64> = pw[k.saturating_sub(NEAR)..(k + NEAR + 1).min(pw.len())].to_vec();
                near.sort_by(|x, y| x.total_cmp(y));
                near[near.len() / 4]
            })
            .collect();
        let mut peak = vec![false; pw.len()];
        for k in 1..pw.len().saturating_sub(1) {
            // noise passes 19 times its lower quarter in 1 bin of 250
            if pw[k] > pw[k - 1] && pw[k] >= pw[k + 1] && pw[k] >= 19.0 * floors[k] {
                for m in peak.iter_mut().take((k + 4).min(pw.len())).skip(k.saturating_sub(3)) {
                    *m = true;
                }
            }
        }
        all += pw.iter().sum::<f64>();
        rest += pw.iter().zip(&peak).filter(|(_, p)| !**p).map(|(v, _)| *v).sum::<f64>();
        s += n / 2;
        if s + n / 2 >= a.len() {
            break;
        }
    }
    if all <= 0.0 { 0.0 } else { (rest / all).clamp(0.0, 1.0) }
}

// ---------------------------------------------------------------- the pitch of one note

/// The pitch of one held note.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NotePitch {
    /// One clear pitch, as a MIDI number with a fraction.
    One(f64),
    /// One pitch, at this number or an octave below it: the lower octave's own part is in the
    /// sound, but weak. The other notes of the sound decide.
    OneOrLower(f64),
    /// More than one pitch at once (a chord), or a pitch that steps (an arpeggio, a sequence).
    Many,
    /// Noise: no pitch.
    None,
    /// Not clear enough to say.
    Unclear,
}

const FRAME: usize = 4096;
const HOP: usize = 1024;
const YIN_FFT: usize = 8192;
/// The pitches looked for.
const FMIN: f64 = 27.0;
const FMAX: f64 = 3000.0;
/// A frame has a pitch when it is at most this far from repeating exactly.
const VOICED: f64 = 0.2;

/// YIN, one frame at a time, with its sums made by FFT.
struct Yin {
    fwd: Arc<dyn Fft<f64>>,
    inv: Arc<dyn Fft<f64>>,
    a: Vec<Complex<f64>>,
    b: Vec<Complex<f64>>,
    tau_min: usize,
    tau_max: usize,
    rate: f64,
}

impl Yin {
    fn new(rate: f64) -> Yin {
        let mut p = FftPlanner::<f64>::new();
        let zero = vec![Complex::new(0.0, 0.0); YIN_FFT];
        Yin { fwd: p.plan_fft_forward(YIN_FFT), inv: p.plan_fft_inverse(YIN_FFT), a: zero.clone(), b: zero, tau_min: ((rate / FMAX) as usize).max(2), tau_max: ((rate / FMIN) as usize).min(FRAME / 2), rate }
    }

    /// The pitch of the `FRAME` samples of `x` as a MIDI number, and how far the frame is from
    /// repeating at that pitch (0: exactly). None for silence.
    fn frame(&mut self, x: &[f32]) -> Option<(f64, f64)> {
        let mean = x.iter().map(|v| *v as f64).sum::<f64>() / x.len() as f64;
        let w = FRAME - self.tau_max;
        let mut cs = vec![0f64; FRAME + 1];
        for i in 0..FRAME {
            let v = x[i] as f64 - mean;
            cs[i + 1] = cs[i] + v * v;
            self.a[i] = Complex::new(if i < w { v } else { 0.0 }, 0.0);
            self.b[i] = Complex::new(v, 0.0);
        }
        for i in FRAME..YIN_FFT {
            self.a[i] = Complex::new(0.0, 0.0);
            self.b[i] = Complex::new(0.0, 0.0);
        }
        let e0 = cs[w];
        if e0 < 1e-12 {
            return None;
        }
        self.fwd.process(&mut self.a);
        self.fwd.process(&mut self.b);
        for i in 0..YIN_FFT {
            self.a[i] = self.a[i].conj() * self.b[i];
        }
        self.inv.process(&mut self.a);
        // d(tau) = e0 + e(tau) - 2 r(tau), then its cumulative mean normalized form
        let mut cmnd = vec![1f64; self.tau_max + 1];
        let mut run = 0f64;
        for t in 1..=self.tau_max {
            let d = (e0 + (cs[t + w] - cs[t]) - 2.0 * self.a[t].re / YIN_FFT as f64).max(0.0);
            run += d;
            cmnd[t] = d * t as f64 / run.max(1e-12);
        }
        let mut tau = None;
        let mut t = self.tau_min;
        while t + 1 < self.tau_max {
            if cmnd[t] < 0.12 {
                while t + 1 < self.tau_max && cmnd[t + 1] < cmnd[t] {
                    t += 1;
                }
                tau = Some(t);
                break;
            }
            t += 1;
        }
        let tau = tau.unwrap_or_else(|| (self.tau_min..self.tau_max).min_by(|a, b| cmnd[*a].total_cmp(&cmnd[*b])).unwrap_or(self.tau_min));
        let mut tf = tau as f64;
        if tau >= 1 && tau + 1 < cmnd.len() {
            let (y0, y1, y2) = (cmnd[tau - 1], cmnd[tau], cmnd[tau + 1]);
            let den = y0 - 2.0 * y1 + y2;
            if den.abs() > 1e-12 {
                tf += (0.5 * (y0 - y2) / den).clamp(-1.0, 1.0);
            }
        }
        Some((midi_of(self.rate / tf), cmnd[tau]))
    }
}

/// A stretch of frames with one pitch.
struct Plateau {
    first: usize,
    last: usize,
    vals: Vec<f64>,
}

impl Plateau {
    fn pitch(&self) -> f64 {
        // a pitch that is still settling: where it ends up
        if self.drift().abs() > 0.5 { median(&self.vals[self.vals.len() / 2..]) } else { median(&self.vals) }
    }
    fn drift(&self) -> f64 {
        let h = self.vals.len() / 2;
        let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len().max(1) as f64;
        mean(&self.vals[self.vals.len() - h..]) - mean(&self.vals[..h])
    }
    /// It stays on its pitch: not a slide passing through.
    fn flat(&self) -> bool {
        let (lo, hi) = self.vals.iter().fold((f64::MAX, f64::MIN), |(l, h), v| (l.min(*v), h.max(*v)));
        self.drift().abs() <= 0.25 && hi - lo <= 1.0
    }
}

/// A strong peak of a spectrum.
#[derive(Clone, Copy, Debug)]
struct Peak {
    hz: f64,
    amp: f64,
}

fn cents(a: f64, b: f64) -> f64 {
    1200.0 * (a / b).log2()
}

/// The most samples a spectrum is made of (a third of a second).
const SPECTRUM: usize = 16384;

/// The strong peaks of `seg` between 20 Hz and 6 kHz, lowest first: the ones within 26 dB of the
/// strongest (a Hann window's own side peaks are 31 dB down). Peaks within 60 cents are one.
fn peaks(seg: &[f32], rate: f64) -> Vec<Peak> {
    const N: usize = SPECTRUM;
    let seg = &seg[..seg.len().min(N)];
    if seg.len() < 512 {
        return vec![];
    }
    let mut buf: Vec<Complex<f64>> = (0..N)
        .map(|k| Complex::new(seg.get(k).map(|v| *v as f64 * (0.5 - 0.5 * (std::f64::consts::TAU * k as f64 / seg.len() as f64).cos())).unwrap_or(0.0), 0.0))
        .collect();
    FftPlanner::<f64>::new().plan_fft_forward(N).process(&mut buf);
    let (lo, hi) = ((20.0 * N as f64 / rate) as usize + 1, (6000.0 * N as f64 / rate) as usize);
    let mag: Vec<f64> = buf[..=hi + 1].iter().map(|c| c.norm()).collect();
    let most = mag[lo..=hi].iter().fold(0f64, |m, v| m.max(*v));
    if most <= 0.0 {
        return vec![];
    }
    let mut out: Vec<Peak> = vec![];
    for k in lo..=hi {
        if mag[k] < 0.05 * most || mag[k] <= mag[k - 1] || mag[k] < mag[k + 1] {
            continue;
        }
        let (y0, y1, y2) = (mag[k - 1].max(1e-30).ln(), mag[k].ln(), mag[k + 1].max(1e-30).ln());
        let den = y0 - 2.0 * y1 + y2;
        let off = if den.abs() > 1e-12 { (0.5 * (y0 - y2) / den).clamp(-0.5, 0.5) } else { 0.0 };
        let p = Peak { hz: (k as f64 + off) * rate / N as f64, amp: mag[k] / most };
        match out.last_mut() {
            Some(q) if cents(p.hz, q.hz).abs() <= 60.0 => {
                let sum = q.amp + p.amp;
                q.hz = (q.hz * q.amp + p.hz * p.amp) / sum;
                q.amp = q.amp.max(p.amp);
            }
            _ => out.push(p),
        }
    }
    out
}

/// `hz` is a harmonic of `f0`: within 50 cents of it, and for the high harmonics, which sit
/// closer together than that, within a quarter of the way to the next one.
fn harmonic_of(hz: f64, f0: f64) -> bool {
    let r = hz / f0;
    let n = r.round();
    n >= 1.0 && (r - n).abs() <= (0.03 * n).min(0.25)
}

/// A note's part of a spectrum counts as a note of its own from this share of the strongest peak
/// (8 dB under it). A string that rings along with the note played is weaker than that.
const NOTE: f64 = 0.4;

/// The notes in a spectrum, from its strong peaks: the lowest peak is a note, the peaks that are
/// its harmonics go with it, the lowest left is the next note, and so on. A note is as strong as
/// its strongest harmonic, and the weak ones don't count.
fn notes_in(ps: &[Peak], noise: f64) -> NotePitch {
    if noise >= 0.5 {
        return NotePitch::None;
    }
    let mut rest: Vec<Peak> = ps.to_vec();
    let mut found: Vec<Peak> = vec![];
    while let Some(low) = rest.first().copied() {
        let has = |x: f64| rest.iter().any(|p| cents(p.hz, low.hz * x).abs() <= 50.0);
        // harmonics 2, 3, 4 and 5 of a note whose own pitch is missing
        let f0 = if has(1.5) && has(2.0) && has(2.5) { low.hz / 2.0 } else { low.hz };
        let amp = rest.iter().filter(|p| harmonic_of(p.hz, f0)).fold(0f64, |m, p| m.max(p.amp));
        rest.retain(|p| !harmonic_of(p.hz, f0));
        if amp >= NOTE {
            found.push(Peak { hz: f0, amp });
        }
    }
    match found.len() {
        0 => NotePitch::Unclear,
        1 => NotePitch::One(midi_of(found[0].hz)),
        2..=6 => {
            // a chord: every other note sits a whole number of semitones above the lowest
            let on_a_key = |p: &Peak| {
                let semis = 12.0 * (p.hz / found[0].hz).log2();
                (semis - semis.round()).abs() <= 0.3 && (1.0..=24.0).contains(&semis.round())
            };
            if found[1..].iter().all(on_a_key) { NotePitch::Many } else { NotePitch::Unclear }
        }
        _ => NotePitch::Unclear,
    }
}

/// Up to `n` samples from the middle of `a[from..to]`: past a note's attack, which has more in it
/// than the note.
fn middle(a: &[f32], from: usize, to: usize, n: usize) -> &[f32] {
    let to = to.min(a.len());
    let from = from.min(to);
    let start = from + (to - from).saturating_sub(n) / 2;
    &a[start..(start + n).min(to)]
}

/// The pitch of one held note `a` (from its note-on).
pub fn note_pitch(a: &[f32], rate: f64) -> NotePitch {
    if a.len() < FRAME + HOP || top(a) < 1e-4 {
        return NotePitch::Unclear;
    }
    let mut yin = Yin::new(rate);
    let n = (a.len() - FRAME) / HOP + 1;
    let frames: Vec<(Option<(f64, f64)>, f32)> = (0..n).map(|i| (yin.frame(&a[i * HOP..i * HOP + FRAME]), rms(&a[i * HOP..i * HOP + FRAME]))).collect();
    let loudest = frames.iter().fold(0f32, |m, f| m.max(f.1));
    let loud = |i: usize| frames[i].1 >= 0.1 * loudest;
    let voiced = |i: usize| -> Option<f64> { frames[i].0.filter(|f| loud(i) && f.1 <= VOICED).map(|f| f.0) };
    // stretches of frames that stay within 0.6 semitones
    let mut plats: Vec<Plateau> = vec![];
    let mut cur: Option<Plateau> = None;
    let mut missed = 0;
    let close = |c: Option<Plateau>, plats: &mut Vec<Plateau>| {
        if let Some(c) = c.filter(|c| c.vals.len() >= 3) {
            plats.push(c);
        }
    };
    for i in 0..n {
        match voiced(i) {
            Some(m) => {
                missed = 0;
                match cur.as_mut() {
                    Some(c) if (m - median(&c.vals)).abs() <= 0.6 => {
                        c.vals.push(m);
                        c.last = i;
                    }
                    _ => {
                        close(cur.take(), &mut plats);
                        cur = Some(Plateau { first: i, last: i, vals: vec![m] });
                    }
                }
            }
            None => {
                missed += 1;
                if missed > 2 {
                    close(cur.take(), &mut plats);
                }
            }
        }
    }
    close(cur.take(), &mut plats);
    let hz_of = |midi: f64| 440.0 * 2f64.powf((midi - 69.0) / 12.0);
    // a pitch that steps: two or more jumps from one steady pitch straight to another. The new
    // pitch must be new: when it was in the sound before the jump, or the two pitches are
    // harmonics of one note, the measurement moved between the parts of one sound.
    let mut jumps = 0;
    for w in plats.windows(2) {
        let (from, to) = (w[0].pitch(), w[1].pitch());
        let between = (w[0].last + 1..w[1].first).filter(|i| voiced(*i).is_some()).count();
        if !(w[0].flat() && w[1].flat() && (to - from).abs() >= 0.8 && w[1].first - w[0].last <= 9 && between <= 2) {
            continue;
        }
        let ratio = 2f64.powf((to - from).abs() / 12.0);
        if (2.0..=8.0).contains(&ratio.round()) && (ratio - ratio.round()).abs() <= 0.03 * ratio.round() {
            continue;
        }
        // the sound before the jump, short of the frames that reach into the new pitch
        let before = &a[w[0].first * HOP..(w[0].last * HOP + FRAME / 2).min(a.len())];
        if peaks(before, rate).iter().any(|q| cents(q.hz, hz_of(to)).abs() <= 50.0) {
            continue;
        }
        jumps += 1;
    }
    if jumps >= 2 {
        return NotePitch::Many;
    }
    let loud_frames: Vec<usize> = (0..n).filter(|i| loud(*i)).collect();
    let (first_loud, last_loud) = (loud_frames[0], *loud_frames.last().unwrap());
    // the steady pitch the note spends the most frames on, over all its stretches
    let frames_at = |m: f64| plats.iter().filter(|q| (q.pitch() - m).abs() <= 0.5).map(|q| q.vals.len()).sum::<usize>();
    let best = plats.iter().max_by_key(|p| (frames_at(p.pitch()), p.vals.len(), p.first)).filter(|p| frames_at(p.pitch()) >= 4 && frames_at(p.pitch()) * 4 >= loud_frames.len());
    if let Some(p) = best {
        let seg = middle(a, p.first * HOP, p.last * HOP + FRAME, SPECTRUM);
        let ps = peaks(seg, rate);
        let (pitch, f0) = (p.pitch(), hz_of(p.pitch()));
        let has = |f: f64| ps.iter().any(|q| cents(q.hz, f).abs() <= 50.0);
        // a note at `f` is in the peaks: its own pitch, or its harmonics 2 to 5 without a gap
        let there = |f: f64| has(f) || (has(2.0 * f) && has(3.0 * f) && has(4.0 * f) && has(5.0 * f));
        // no strong peak sits between the harmonics of `f`
        let alone = |f: f64| !ps.iter().any(|q| q.amp >= 0.2 && !harmonic_of(q.hz, f));
        if alone(f0) && there(f0) {
            // a weak part an octave below: the measurement can't tell which octave is heard
            return if has(f0 / 2.0) { NotePitch::OneOrLower(pitch) } else { NotePitch::One(pitch) };
        }
        if !alone(f0) && alone(f0 / 2.0) && there(f0 / 2.0) {
            // strong parts halfway between the harmonics, and nowhere else: the sound repeats
            // half as often, an octave lower
            return NotePitch::One(pitch - 12.0);
        }
        return match notes_in(&ps, noise(seg, rate)) {
            // the peaks say one note, so the measured pitch stands
            NotePitch::One(m) if (m - pitch).abs() <= 0.5 => NotePitch::One(pitch),
            NotePitch::One(_) => NotePitch::Unclear,
            other => other,
        };
    }
    // no steady pitch: the loud part of the note, past its first 30 ms when it is long enough
    let (s0, s1) = (first_loud * HOP, (last_loud * HOP + FRAME).min(a.len()));
    let s0 = if s1 - s0 > (0.2 * rate) as usize { s0 + (0.03 * rate) as usize } else { s0 };
    let seg = &a[s0..s1];
    notes_in(&peaks(seg, rate), noise(seg, rate))
}

/// How the pitch heard relates to the key played (`SoundFacts::pitch`, `off_semis`, `off_cents`).
#[derive(Clone, Debug, PartialEq)]
pub struct Pitch {
    pub kind: &'static str,
    pub off_semis: i64,
    pub off_cents: f64,
}

/// What the notes measured say together. `follows` needs every note to have one pitch the same
/// distance from its key; `fixed` needs every note to have the same pitch; `many` needs two notes
/// with more than one pitch and none with one; `none` needs every note to be noise. Anything else
/// is left open ("").
pub fn classify(notes: &[(u8, NotePitch)]) -> Pitch {
    let open = Pitch { kind: "", off_semis: 0, off_cents: 0.0 };
    let count = |f: fn(&NotePitch) -> bool| notes.iter().filter(|n| f(&n.1)).count();
    let (one, many, none) = (count(|p| matches!(p, NotePitch::One(_) | NotePitch::OneOrLower(_))), count(|p| matches!(p, NotePitch::Many)), count(|p| matches!(p, NotePitch::None)));
    if notes.is_empty() {
        return open;
    }
    if none == notes.len() {
        return Pitch { kind: "none", ..open };
    }
    if many >= 2 && one == 0 && none == 0 {
        return Pitch { kind: "many", ..open };
    }
    let (lo, hi) = notes.iter().fold((u8::MAX, 0u8), |(l, h), n| (l.min(n.0), h.max(n.0)));
    if one != notes.len() || hi - lo < 3 {
        return open;
    }
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    // `of(key, pitch)` is what must agree between the notes. The notes sure of their octave say
    // where it lies; a note that isn't takes the octave nearer to them, or its upper one when no
    // note is sure.
    let agreed = |of: fn(f64, f64) -> f64| -> Option<f64> {
        let sure: Vec<f64> = notes.iter().filter_map(|n| if let NotePitch::One(m) = n.1 { Some(of(n.0 as f64, m)) } else { None }).collect();
        let vals: Vec<f64> = notes
            .iter()
            .map(|n| match n.1 {
                NotePitch::OneOrLower(m) if !sure.is_empty() => {
                    let (up, down, at) = (of(n.0 as f64, m), of(n.0 as f64, m - 12.0), mean(&sure));
                    if (down - at).abs() < (up - at).abs() { down } else { up }
                }
                NotePitch::One(m) | NotePitch::OneOrLower(m) => of(n.0 as f64, m),
                _ => 0.0,
            })
            .collect();
        let at = mean(&vals);
        vals.iter().all(|v| (v - at).abs() <= 0.35).then_some(at)
    };
    if let Some(off) = agreed(|key, m| m - key) {
        let semis = off.round();
        return Pitch { kind: "follows", off_semis: semis as i64, off_cents: ((off - semis) * 1000.0).round() / 10.0 };
    }
    if agreed(|_, m| m).is_some() {
        return Pitch { kind: "fixed", ..open };
    }
    open
}

// ---------------------------------------------------------------- playing the test notes

/// What the test notes are played on.
pub trait Player {
    /// Release the keys `off`, press the keys `on`, then run `blocks` blocks of `BLOCK` frames:
    /// every frame of the output, its channels mixed to one.
    fn play(&mut self, on: &[u8], off: &[u8], blocks: usize) -> Result<Vec<f32>, String>;
    /// Stop every voice, as far as the instrument can.
    fn reset(&mut self) -> Result<(), String> {
        Ok(())
    }
}

/// How to test one sound.
#[derive(Clone, Debug)]
pub struct Options {
    /// The keys the instrument is known to play (a sampled instrument's catalogue keys), tried
    /// first. Empty: not known.
    pub keys: Vec<u8>,
    /// The key to hold for the facts about its sound, when one is known to suit (a catalogue
    /// test note). Otherwise 60, or the nearest key that plays.
    pub held_key: Option<u8>,
    /// How long to wait for the first sound.
    pub limit: Duration,
    /// The wait between two tries for a first sound.
    pub pause: Duration,
}

impl Options {
    pub fn new(limit: Duration) -> Options {
        Options { keys: vec![], held_key: None, limit, pause: Duration::from_millis(150) }
    }
}

/// The first sound of an instrument.
#[derive(Clone, Copy, Debug)]
pub struct First {
    pub key: u8,
    pub peak: f32,
    /// Milliseconds from the start of the test to the sound.
    pub load_ms: u64,
    /// Blocks a key needs to start sounding.
    listen: usize,
}

/// What a sound test found.
#[derive(Clone, Debug, PartialEq)]
pub struct Measured {
    pub low: u8,
    pub high: u8,
    pub load_ms: u64,
    pub held: Held,
    pub pitch: Pitch,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// No key made a sound within the limit: the instrument may still have been loading.
    NotLoaded,
    /// It made a sound, but what it puts out is not audio (not finite numbers).
    Broken,
    Sound(Measured),
}

/// The keys of one try for a first sound. Known keys go first, up to 12 of them spread over
/// their range. Every other try also goes through every key: 21 to 108 from the middle outwards,
/// then the keys outside.
fn round_keys(opt: &Options, round: usize) -> Vec<u8> {
    let mut out: Vec<u8> = vec![];
    let mut add = |k: u8| {
        if k < 128 && !out.contains(&k) {
            out.push(k);
        }
    };
    if !opt.keys.is_empty() {
        let n = opt.keys.len();
        let step = n.div_ceil(12);
        // a different part of a long list each round
        for i in 0..n.min(12) {
            add(opt.keys[(n / 2 + i * step + round) % n]);
        }
    }
    for k in [60u8, 48, 72, 36, 84, 67, 40] {
        add(k);
    }
    if round % 2 == 1 {
        for d in 0..=44i32 {
            for k in [64 - d, 65 + d] {
                if (21..=108).contains(&k) {
                    add(k as u8);
                }
            }
        }
        for k in (0..21).rev().chain(109..128) {
            add(k);
        }
    }
    out
}

/// Blocks a key gets to start sounding, for a sound whose first sample over the level was
/// `onset` samples after the note-on: twice that long and 10 blocks more.
fn listen_after(onset: usize) -> usize {
    (2 * (onset / BLOCK) + 10).clamp(LISTEN, LONGEST)
}

/// Play notes until one sounds: instruments load their samples in the background. None when
/// nothing sounded within `opt.limit`. Every key is tried once, however short the limit is.
pub fn first_sound(p: &mut dyn Player, opt: &Options) -> Result<Option<First>, String> {
    let t0 = Instant::now();
    let mut round = 0;
    loop {
        let keys = round_keys(opt, round);
        for k in &keys {
            // once every key has had its try, the limit ends the search at once
            if round >= 2 && t0.elapsed() >= opt.limit {
                return Ok(None);
            }
            let mut a = p.play(&[*k], &[], LISTEN)?;
            a.extend(p.play(&[], &[*k], 10)?);
            let peak = top(&a);
            if peak > AUDIBLE {
                return Ok(Some(First { key: *k, peak, load_ms: t0.elapsed().as_millis() as u64, listen: LISTEN }));
            }
        }
        if round % 2 == 1 {
            // a sound that starts late: one key held for 2 s
            let a = p.play(&[keys[0]], &[], SLOW)?;
            p.play(&[], &[keys[0]], 10)?;
            if let Some(i) = a.iter().position(|x| x.is_finite() && x.abs() > AUDIBLE) {
                let listen = listen_after(i);
                // the level it reaches in the time a key gets, not the level it reaches in the end
                return Ok(Some(First { key: keys[0], peak: top(&a[..(listen * BLOCK).min(a.len())]), load_ms: t0.elapsed().as_millis() as u64, listen }));
            }
        }
        if round >= 1 && t0.elapsed() >= opt.limit {
            return Ok(None);
        }
        std::thread::sleep(opt.pause);
        round += 1;
    }
}

/// The notes of one test.
struct Notes<'a> {
    p: &'a mut dyn Player,
    /// The level of the first note heard, and of the loudest so far.
    first: f32,
    loudest: f32,
    /// Blocks a key gets to start sounding.
    listen: usize,
    /// The last note's tail has ended, so what the next note measures is its own. Once a tail
    /// doesn't end, even after a reset, no later note is measured against the ones before it.
    quiet: bool,
}

impl Notes<'_> {
    /// Run until the last note's tail has ended (`quiet`): first on its own, then after a reset.
    fn settle(&mut self) -> Result<(), String> {
        let level = AUDIBLE.max(ENDED * self.loudest);
        for (cap, reset) in [(TAIL_CAP, false), (375 + QUIET, true)] {
            if reset {
                self.p.reset()?;
            }
            let mut quiet = 0;
            for _ in 0..cap {
                if top(&self.p.play(&[], &[], 1)?) < level {
                    quiet += 1;
                    if quiet >= QUIET {
                        self.quiet = true;
                        return Ok(());
                    }
                } else {
                    quiet = 0;
                }
            }
        }
        self.quiet = false;
        Ok(())
    }

    /// The level a key must reach to count as playing.
    fn level(&self) -> f32 {
        AUDIBLE.max(PLAYS * self.first)
    }

    /// Whether any of `keys` plays: pressed together, the output rises over the level a key must
    /// reach and over three times what was there before. Also what was there before. Asked only
    /// while `quiet`.
    fn plays(&mut self, keys: &[u8]) -> Result<(bool, f32), String> {
        self.plays_within(keys, self.listen)
    }

    /// `plays`, with `blocks` blocks for the keys to start sounding.
    fn plays_within(&mut self, keys: &[u8], blocks: usize) -> Result<(bool, f32), String> {
        let before = top(&self.p.play(&[], &[], 2)?);
        let level = self.level().max(3.0 * before);
        let mut hit = false;
        for i in 0..blocks {
            let peak = top(&self.p.play(if i == 0 { keys } else { &[] }, &[], 1)?);
            if peak > level {
                self.loudest = self.loudest.max(peak);
                hit = true;
                break;
            }
        }
        self.p.play(&[], keys, 4)?;
        Ok((hit, before))
    }

    /// The first key that plays, going through `keys` in order, a few at a time. When the tail of
    /// the keys pressed together doesn't end, the first of them stands for the one that plays:
    /// at most three keys off.
    ///
    /// Keys that didn't play in time can leave a sound behind that wasn't there before them: they
    /// play, late (a sound that comes up slowly, slower on some keys than on the held one). Then
    /// the keys are gone through again from quiet, with twice the time for a key.
    fn first_playing(&mut self, keys: &[u8]) -> Result<Option<u8>, String> {
        'again: loop {
            let mut start = None;
            for group in keys.chunks(GROUP) {
                let (hit, before) = self.plays(group)?;
                let start = *start.get_or_insert(before);
                if self.listen < LONGEST && 3.0 * before > self.level() && before > 2.0 * start {
                    self.settle()?;
                    if !self.quiet {
                        return Ok(Some(keys[0]));
                    }
                    self.listen = (2 * self.listen).min(LONGEST);
                    continue 'again;
                }
                if !hit {
                    continue;
                }
                self.settle()?;
                if group.len() == 1 || !self.quiet {
                    return Ok(Some(group[0]));
                }
                for k in group {
                    if self.plays(&[*k])?.0 {
                        self.settle()?;
                        return Ok(Some(*k));
                    }
                }
                return Ok(Some(group[0]));
            }
            return Ok(None);
        }
    }

    /// The key at one end of the range: the first key that plays, going through `keys` in order,
    /// from outside the range inwards. The keys just before it are then held for 2 s, from
    /// quiet. When they sound after all, keys play later than a key was given: the search runs
    /// again with twice the time for a key.
    fn edge(&mut self, keys: &[u8]) -> Result<Option<u8>, String> {
        loop {
            let found = self.first_playing(keys)?;
            let to = found.and_then(|k| keys.iter().position(|x| *x == k)).unwrap_or(keys.len());
            let past = &keys[to.saturating_sub(GROUP)..to];
            if past.is_empty() || !self.quiet || self.listen >= SLOW {
                return Ok(found);
            }
            if 3.0 * top(&self.p.play(&[], &[], 2)?) > self.level() {
                self.settle()?;
            }
            if !self.quiet || !self.plays_within(past, SLOW)?.0 {
                return Ok(found);
            }
            self.settle()?;
            if !self.quiet {
                return Ok(found);
            }
            self.listen = (2 * self.listen).min(LONGEST);
        }
    }

    /// Hold `key` for `blocks` blocks: its audio from the note-on, or None when the key doesn't
    /// play. Then the tail gets its time to end.
    fn hold(&mut self, key: u8, blocks: usize) -> Result<Option<Vec<f32>>, String> {
        self.hold_over(key, blocks, self.listen, self.level())
    }

    /// `hold`, where the key plays when it passes `level` within `listen` blocks.
    fn hold_over(&mut self, key: u8, blocks: usize, listen: usize, level: f32) -> Result<Option<Vec<f32>>, String> {
        let listen = listen.min(blocks);
        let mut a = self.p.play(&[key], &[], listen)?;
        // over a tail that didn't end, a key can't be heard not to play
        if self.quiet && top(&a) <= level && !a.iter().any(|x| !x.is_finite()) {
            self.p.play(&[], &[key], 4)?;
            return Ok(None);
        }
        a.extend(self.p.play(&[], &[], blocks - listen)?);
        self.p.play(&[], &[key], 1)?;
        self.loudest = self.loudest.max(top(&a));
        if self.quiet {
            self.settle()?;
        }
        Ok(Some(a))
    }
}

/// Test one sound: its first sound, a held note, the highest key that plays, the notes for the
/// pitch, then the lowest key that plays. The lowest keys come last because some sample players
/// switch articulation on them.
///
/// The held note also sets what a key must do to count as playing. The first sound can't: a sound
/// with a slow start may have been heard only after its key was up, or through the notes before it.
///
/// A sound whose tail never ends (a drone, an endless echo) can't have its notes told apart:
/// its range is kept as every key, 0 to 127, and its pitch is left open.
pub fn run(p: &mut dyn Player, opt: &Options) -> Result<Outcome, String> {
    let Some(first) = first_sound(p, opt)? else { return Ok(Outcome::NotLoaded) };
    let mut t = Notes { p, first: first.peak, loudest: first.peak, listen: first.listen, quiet: false };
    t.settle()?;
    let from_quiet = t.quiet;
    // the held note: the key asked for, 60, then the first key heard
    let mut wanted: Vec<u8> = opt.held_key.into_iter().chain([60, first.key]).collect();
    if !from_quiet {
        // nothing tells whether a key plays: the one that was heard
        wanted.insert(0, first.key);
    }
    let mut held: Option<(u8, Vec<f32>)> = None;
    for (i, k) in wanted.iter().enumerate() {
        if wanted[..i].contains(k) {
            continue;
        }
        // it gets 2 s to pass what is audible, and three times what was there before
        let level = AUDIBLE.max(3.0 * top(&t.p.play(&[], &[], 2)?));
        let Some(a) = t.hold_over(*k, HELD_BLOCKS, SLOW, level)? else { continue };
        if from_quiet {
            let onset = a.iter().position(|x| x.abs() > level).unwrap_or(0);
            t.listen = listen_after(onset);
            t.first = t.first.min(top(&a[..(t.listen * BLOCK).min(a.len())]));
        }
        held = Some((*k, a));
        break;
    }
    // a sound that was heard once and never again is not a sound to keep
    let Some((key, a)) = held else { return Ok(Outcome::NotLoaded) };
    if a.iter().any(|x| !x.is_finite()) {
        return Ok(Outcome::Broken);
    }
    let high = if t.quiet {
        let down: Vec<u8> = (key + 1..128).rev().collect();
        Some(t.edge(&down)?.unwrap_or(key))
    } else {
        None
    };
    let top_key = high.unwrap_or(127);
    // the pitch, on the held note and on keys around it: only notes played into quiet count
    let mut notes = vec![];
    if from_quiet {
        notes.push((key, note_pitch(&a, RATE)));
    }
    let mut tries = 0;
    for d in [5i32, -7, 10, -12, 3, -4, 15, -17] {
        let k = key as i32 + d;
        if notes.len() >= PITCH_NOTES || tries >= 6 || !t.quiet {
            break;
        }
        if k < 0 || k > top_key as i32 {
            continue;
        }
        tries += 1;
        if let Some(b) = t.hold(k as u8, PITCH_BLOCKS)? {
            notes.push((k as u8, note_pitch(&b, RATE)));
        }
    }
    let low = match high {
        Some(_) if t.quiet => {
            let up: Vec<u8> = (0..key).collect();
            t.edge(&up)?.unwrap_or(key)
        }
        _ => 0,
    };
    Ok(Outcome::Sound(Measured { low, high: top_key, load_ms: first.load_ms, held: describe(&a, RATE), pitch: classify(&notes) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::TAU;

    const SR: f64 = RATE;

    fn hz(key: f64) -> f64 {
        440.0 * 2f64.powf((key - 69.0) / 12.0)
    }

    /// `secs` of a wave: `f(t)` is its frequency at time t, `shape` its wave from the phase.
    fn wave(secs: f64, f: impl Fn(f64) -> f64, shape: impl Fn(f64) -> f64) -> Vec<f32> {
        let mut ph = 0.0;
        (0..(secs * SR) as usize)
            .map(|i| {
                ph += f(i as f64 / SR) / SR;
                (0.3 * shape(ph)) as f32
            })
            .collect()
    }

    fn sine(ph: f64) -> f64 {
        (TAU * ph).sin()
    }

    /// A saw with 20 harmonics.
    fn saw(ph: f64) -> f64 {
        (1..=20).map(|n| (TAU * ph * n as f64).sin() / n as f64).sum::<f64>() * 0.6
    }

    fn mix(parts: &[Vec<f32>]) -> Vec<f32> {
        (0..parts[0].len()).map(|i| parts.iter().map(|p| p[i]).sum::<f32>() / parts.len() as f32).collect()
    }

    /// White noise, the same every run.
    fn hiss(secs: f64) -> Vec<f32> {
        let mut s = 0x2545F4914F6CDD1Du64;
        (0..(secs * SR) as usize)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                ((s >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.6
            })
            .collect()
    }

    fn fade(a: Vec<f32>, tau: f64) -> Vec<f32> {
        a.into_iter().enumerate().map(|(i, v)| v * (-(i as f64 / SR) / tau).exp() as f32).collect()
    }

    const KEYS: [u8; 4] = [60, 65, 53, 70];

    /// The pitch of a sound that plays `note(key)` on each test key.
    fn pitch_of(note: impl Fn(u8) -> Vec<f32>) -> Pitch {
        classify(&KEYS.iter().map(|k| (*k, note_pitch(&note(*k), SR))).collect::<Vec<_>>())
    }

    fn follows(semis: i64) -> Pitch {
        Pitch { kind: "follows", off_semis: semis, off_cents: 0.0 }
    }

    fn close(got: &Pitch, want: &Pitch) {
        assert_eq!((got.kind, got.off_semis), (want.kind, want.off_semis), "{got:?}");
        assert!((got.off_cents - want.off_cents).abs() <= 3.0, "{got:?} wants {want:?}");
    }

    /// Sines at `parts` (semitones from `key`, share of the loudest).
    fn sines(key: f64, parts: &[(f64, f64)]) -> Vec<f32> {
        let mut out = vec![0f32; SR as usize];
        for (semis, amp) in parts {
            for (o, v) in out.iter_mut().zip(wave(1.0, |_| hz(key + semis), sine)) {
                *o += v * *amp as f32;
            }
        }
        out
    }

    /// Semitones from a pitch to its harmonic `n` (halves are the parts between the harmonics).
    fn harmonic(n: f64) -> f64 {
        12.0 * n.log2()
    }

    #[test]
    fn a_weak_part_an_octave_below_leaves_the_octave_to_the_other_notes() {
        // harmonics 1 to 4, and a part an octave below at a tenth of the loudest
        let note = |k: u8| sines(k as f64, &[(-12.0, 0.1), (0.0, 1.0), (harmonic(2.0), 0.5), (harmonic(3.0), 0.3), (harmonic(4.0), 0.2)]);
        for k in KEYS {
            let NotePitch::OneOrLower(m) = note_pitch(&note(k), SR) else { panic!("key {k}: {:?}", note_pitch(&note(k), SR)) };
            assert!((m - k as f64).abs() < 0.05, "key {k}: {m}");
        }
        // no note is sure: the upper octave
        close(&pitch_of(note), &follows(0));
        let (one, either) = (|m: f64| NotePitch::One(m), |m: f64| NotePitch::OneOrLower(m));
        // the notes that are sure are an octave below their keys: so is this one
        close(&classify(&[(60, one(48.0)), (65, either(65.0)), (53, one(41.0))]), &follows(-12));
        // the notes that are sure are on their keys: so is this one
        close(&classify(&[(60, one(60.0)), (65, either(65.0)), (53, one(53.0))]), &follows(0));
        // neither octave fits
        assert_eq!(classify(&[(60, one(67.0)), (65, either(65.0)), (53, one(60.0))]).kind, "");
        // a drum: the same pitch on every key
        assert_eq!(classify(&[(60, one(45.0)), (65, either(57.0)), (53, one(45.0))]).kind, "fixed");
    }

    #[test]
    fn weak_parts_between_the_harmonics_keep_the_pitch() {
        // harmonics 1 to 4, and parts at 1.5 and 2.5 times the pitch, 21 dB under the loudest
        let note = |k: u8| sines(k as f64, &[(0.0, 1.0), (harmonic(1.5), 0.09), (harmonic(2.0), 0.5), (harmonic(2.5), 0.09), (harmonic(3.0), 0.3), (harmonic(4.0), 0.2)]);
        close(&pitch_of(note), &follows(0));
    }

    #[test]
    fn strong_parts_between_the_harmonics_are_an_octave_below() {
        // every harmonic of the octave below but its first, the even ones the strongest
        let note = |k: u8| sines(k as f64 - 12.0, &[(harmonic(2.0), 1.0), (harmonic(3.0), 0.5), (harmonic(4.0), 0.8), (harmonic(5.0), 0.4), (harmonic(6.0), 0.5)]);
        close(&pitch_of(note), &follows(-12));
    }

    #[test]
    fn a_weak_second_note_is_not_a_chord() {
        // another string ringing along, a fourth below and 10 dB under the note
        let note = |k: u8| mix(&[wave(1.0, |_| hz(k as f64), saw), wave(1.0, |_| hz(k as f64 - 5.0), saw).into_iter().map(|v| v * 0.3).collect()]);
        close(&pitch_of(note), &follows(0));
    }

    #[test]
    fn a_pitch_that_comes_back_after_a_break_counts_as_one() {
        // the key's pitch in three stretches with noise between them: no stretch alone is a
        // quarter of the note
        let note = |k: u8| {
            let (tone, noise) = (wave(2.0, |_| hz(k as f64), saw), hiss(2.0));
            (0..tone.len()).map(|i| if (i as f64 / SR / 0.25) as usize % 2 == 0 { tone[i] } else { noise[i] * 0.5 }).collect::<Vec<f32>>()
        };
        for k in KEYS {
            assert!(matches!(note_pitch(&note(k), SR), NotePitch::One(m) if (m - k as f64).abs() < 0.1), "key {k}: {:?}", note_pitch(&note(k), SR));
        }
    }

    #[test]
    fn a_sine_and_a_saw_on_pitch_follow_the_key() {
        close(&pitch_of(|k| wave(1.0, |_| hz(k as f64), sine)), &follows(0));
        close(&pitch_of(|k| wave(1.0, |_| hz(k as f64), saw)), &follows(0));
    }

    #[test]
    fn an_octave_down_and_a_fifth_up_are_measured() {
        close(&pitch_of(|k| wave(1.0, |_| hz(k as f64 - 12.0), sine)), &follows(-12));
        close(&pitch_of(|k| wave(1.0, |_| hz(k as f64 - 12.0), saw)), &follows(-12));
        close(&pitch_of(|k| wave(1.0, |_| hz(k as f64 + 7.0), sine)), &follows(7));
        close(&pitch_of(|k| wave(1.0, |_| hz(k as f64 + 7.0), saw)), &follows(7));
    }

    #[test]
    fn thirty_cents_sharp_is_measured() {
        let want = Pitch { kind: "follows", off_semis: 0, off_cents: 30.0 };
        close(&pitch_of(|k| wave(1.0, |_| hz(k as f64 + 0.3), sine)), &want);
        close(&pitch_of(|k| wave(1.0, |_| hz(k as f64 + 0.3), saw)), &want);
        // 60 cents sharp is 40 cents under the next key
        close(&pitch_of(|k| wave(1.0, |_| hz(k as f64 + 0.6), saw)), &Pitch { kind: "follows", off_semis: 1, off_cents: -40.0 });
    }

    #[test]
    fn a_saw_with_a_second_one_an_octave_below_or_above_is_one_pitch() {
        close(&pitch_of(|k| mix(&[wave(1.0, |_| hz(k as f64), saw), wave(1.0, |_| hz(k as f64 - 12.0), saw)])), &follows(-12));
        close(&pitch_of(|k| mix(&[wave(1.0, |_| hz(k as f64), saw), wave(1.0, |_| hz(k as f64 + 12.0), saw)])), &follows(0));
    }

    #[test]
    fn triads_are_many() {
        for third in [4.0, 3.0] {
            for shape in [sine as fn(f64) -> f64, saw] {
                let chord = |k: u8| mix(&[wave(1.0, |_| hz(k as f64), shape), wave(1.0, |_| hz(k as f64 + third), shape), wave(1.0, |_| hz(k as f64 + 7.0), shape)]);
                for k in KEYS {
                    assert_eq!(note_pitch(&chord(k), SR), NotePitch::Many, "third {third} key {k}");
                }
                assert_eq!(pitch_of(chord).kind, "many");
            }
        }
    }

    #[test]
    fn a_note_with_a_second_one_a_fifth_above_is_many() {
        let two = |k: u8| mix(&[wave(1.0, |_| hz(k as f64), saw), wave(1.0, |_| hz(k as f64 + 7.0), saw)]);
        assert_eq!(pitch_of(two).kind, "many");
    }

    #[test]
    fn a_two_step_arpeggio_is_many() {
        // the key and 7 semitones above it, an eighth note each at 120 bpm
        let arp = |k: u8| wave(1.5, |t| hz(k as f64 + if ((t / 0.25) as usize) % 2 == 0 { 0.0 } else { 7.0 }), saw);
        for k in KEYS {
            assert_eq!(note_pitch(&arp(k), SR), NotePitch::Many, "key {k}");
        }
        assert_eq!(pitch_of(arp).kind, "many");
        // sixteenth notes, three steps
        let fast = |k: u8| wave(1.5, |t| hz(k as f64 + [0.0, 3.0, 7.0][((t / 0.125) as usize) % 3]), saw);
        assert_eq!(pitch_of(fast).kind, "many");
    }

    #[test]
    fn vibrato_is_one_pitch() {
        // 5.5 Hz, 40 cents each way
        let vib = |k: u8| wave(1.5, |t| hz(k as f64 + 0.4 * (TAU * 5.5 * t).sin()), saw);
        let got = pitch_of(vib);
        assert_eq!((got.kind, got.off_semis), ("follows", 0), "{got:?}");
        assert!(got.off_cents.abs() <= 12.0, "{got:?}");
    }

    #[test]
    fn a_pitch_drop_at_the_start_is_one_pitch() {
        // starts an octave up and falls to the key's pitch
        let drop = |k: u8| wave(1.0, |t| hz(k as f64 + 12.0 * (-t / 0.03).exp()), sine);
        close(&pitch_of(drop), &follows(0));
        // a kick: the same fall to 50 Hz on every key, fading
        let kick = |_: u8| fade(wave(1.0, |t| 50.0 + 250.0 * (-t / 0.025).exp(), sine), 0.25);
        assert_eq!(pitch_of(kick).kind, "fixed");
    }

    #[test]
    fn a_glide_between_two_pitches_is_not_many() {
        // 300 ms from 5 semitones below
        let glide = |k: u8| wave(1.5, |t| hz(k as f64 - 5.0 * (1.0 - t / 0.3).max(0.0)), saw);
        close(&pitch_of(glide), &follows(0));
    }

    #[test]
    fn detuned_voices_are_one_pitch() {
        let uni = |k: u8| mix(&[-18.0, -9.0, 0.0, 9.0, 18.0].map(|c| wave(1.0, |_| hz(k as f64 + c / 100.0), saw)));
        let got = pitch_of(uni);
        assert_eq!((got.kind, got.off_semis), ("follows", 0), "{got:?}");
        assert!(got.off_cents.abs() <= 10.0, "{got:?}");
    }

    #[test]
    fn noise_has_no_pitch() {
        assert_eq!(note_pitch(&hiss(1.0), SR), NotePitch::None);
        assert_eq!(pitch_of(|_| hiss(1.0)).kind, "none");
        // a hi-hat: a short burst
        assert_eq!(pitch_of(|_| fade(hiss(1.0), 0.03)).kind, "none");
    }

    #[test]
    fn a_drum_with_one_pitch_on_every_key_is_fixed() {
        // a tom: 147 Hz fading, with a click of noise at its start
        let tom = |_: u8| {
            let (body, click) = (fade(wave(1.0, |_| 147.0, sine), 0.2), fade(hiss(1.0), 0.004));
            body.iter().zip(&click).map(|(b, c)| b + 0.3 * c).collect::<Vec<f32>>()
        };
        assert_eq!(pitch_of(tom), Pitch { kind: "fixed", off_semis: 0, off_cents: 0.0 });
    }

    #[test]
    fn notes_that_disagree_leave_the_pitch_open() {
        let one = |m: f64| NotePitch::One(m);
        // an octave off on one key
        assert_eq!(classify(&[(60, one(60.0)), (65, one(65.0)), (53, one(41.0))]).kind, "");
        // one pitch and a chord
        assert_eq!(classify(&[(60, one(60.0)), (65, NotePitch::Many), (53, one(53.0))]).kind, "");
        // one unclear note
        assert_eq!(classify(&[(60, one(60.0)), (65, NotePitch::Unclear), (53, one(53.0))]).kind, "");
        // one note alone can't tell a pitch that follows from one that is fixed
        assert_eq!(classify(&[(60, one(60.0))]).kind, "");
        assert_eq!(classify(&[(60, NotePitch::None)]).kind, "none");
        assert_eq!(classify(&[(60, NotePitch::Many)]).kind, "");
        assert_eq!(classify(&[]).kind, "");
    }

    #[test]
    fn noise_is_measured_from_a_tone_to_hiss() {
        let n = |a: &[f32]| noise(a, SR);
        assert!(n(&wave(3.0, |_| hz(60.0), sine)) < 0.01);
        assert!(n(&wave(3.0, |_| hz(60.0), saw)) < 0.03);
        // a low note: harmonics 65 Hz apart
        assert!(n(&wave(3.0, |_| hz(36.0), saw)) < 0.05);
        let chord = mix(&[wave(3.0, |_| hz(60.0), saw), wave(3.0, |_| hz(64.0), saw), wave(3.0, |_| hz(67.0), saw)]);
        assert!(n(&chord) < 0.05, "{}", n(&chord));
        assert!(n(&hiss(3.0)) > 0.85, "{}", n(&hiss(3.0)));
        // hiss with its highs taken off is still noise
        let mut y = 0.0;
        let dull: Vec<f32> = hiss(3.0).into_iter().map(|x| { y += 0.05 * (x - y); y }).collect();
        assert!(n(&dull) > 0.85, "{}", n(&dull));
        // a tone and hiss of the same power (the dull hiss: only what is under 12 kHz counts)
        let (tone, h) = (wave(3.0, |_| hz(60.0), sine), dull.clone());
        let k = rms(&tone) / rms(&h);
        let both: Vec<f32> = tone.iter().zip(&h).map(|(a, b)| a + k * b).collect();
        assert!((0.35..0.65).contains(&n(&both)), "{}", n(&both));
        // a kick's falling pitch is not noise
        let kick = fade(wave(1.0, |t| 50.0 + 250.0 * (-t / 0.025).exp(), sine), 0.25);
        assert!(n(&kick) < 0.3, "{}", n(&kick));
    }

    #[test]
    fn the_fade_is_timed() {
        let tone = || wave(3.0, |_| hz(60.0), saw);
        assert_eq!(decay_ms(&tone(), SR), 0);
        // falls to a tenth after 2.3 time constants
        let d = decay_ms(&fade(tone(), 0.1), SR);
        assert!((200..=260).contains(&d), "{d}");
        let d = decay_ms(&fade(tone(), 1.0), SR);
        assert!((2250..=2350).contains(&d), "{d}");
        // not there within the note: from how fast it falls
        let d = decay_ms(&fade(tone(), 3.0), SR);
        assert!((6500..=7300).contains(&d), "{d}");
        // a tremolo holds
        let trem: Vec<f32> = tone().into_iter().enumerate().map(|(i, v)| v * (0.55 + 0.45 * (TAU * 6.0 * i as f64 / SR).sin()) as f32).collect();
        assert_eq!(decay_ms(&trem, SR), 0);
        // a slow swell holds
        let swell: Vec<f32> = tone().into_iter().enumerate().map(|(i, v)| v * (i as f64 / SR / 3.0) as f32).collect();
        assert_eq!(decay_ms(&swell, SR), 0);
    }

    #[test]
    fn a_held_note_is_described() {
        let h = describe(&wave(3.0, |_| hz(60.0), sine), SR);
        assert!(h.sustains && h.tone == "dark" && h.decay_ms == 0 && h.noise < 0.01, "{h:?}");
        assert!((h.mean_hz - 261.6).abs() < 2.0, "{h:?}");
        let h = describe(&fade(wave(3.0, |_| hz(84.0), saw), 0.1), SR);
        assert!(!h.sustains && h.tone == "bright" && (200..=260).contains(&h.decay_ms), "{h:?}");
        // the first 1.5 s set the fingerprint, as they did when the note was that long
        let a = wave(3.0, |_| hz(60.0), saw);
        assert_eq!(describe(&a, SR).fingerprint, describe(&a[..(1.5 * SR) as usize], SR).fingerprint);
    }

    // ------------------------------------------------------------ a made-up instrument

    /// One voice of the made-up instrument.
    struct Voice {
        key: u8,
        phase: f64,
        /// Frames since its note-on, and since its note-off.
        age: usize,
        released: Option<usize>,
    }

    /// A made-up instrument: sines on the keys in `keys`, `semis` above the key, with a release
    /// of `release` seconds to a thousandth. It plays nothing until `loads_after` calls, and it
    /// can echo what it played `echo` seconds ago at half the level.
    struct Fake {
        keys: Vec<u8>,
        semis: f64,
        release: f64,
        /// Seconds from a note-on to its sound.
        late: f64,
        /// Seconds its level takes to come up, slowly at first (0: at once).
        attack: f64,
        /// Keys under 60 come up more slowly: twice as slowly every 6 keys down.
        slower_low: bool,
        loads_after: usize,
        echo: f64,
        /// From its first note on it hums, and a reset doesn't stop that.
        drone: bool,
        humming: bool,
        calls: usize,
        voices: Vec<Voice>,
        past: Vec<f32>,
        pressed: Vec<u8>,
        resets: usize,
    }

    impl Fake {
        fn new(keys: impl IntoIterator<Item = u8>) -> Fake {
            Fake { keys: keys.into_iter().collect(), semis: 0.0, release: 0.05, late: 0.0, attack: 0.0, slower_low: false, loads_after: 0, echo: 0.0, drone: false, humming: false, calls: 0, voices: vec![], past: vec![], pressed: vec![], resets: 0 }
        }
    }

    impl Player for Fake {
        fn play(&mut self, on: &[u8], off: &[u8], blocks: usize) -> Result<Vec<f32>, String> {
            self.calls += 1;
            for k in off {
                for v in self.voices.iter_mut().filter(|v| v.key == *k && v.released.is_none()) {
                    v.released = Some(0);
                }
            }
            if self.calls > self.loads_after {
                for k in on {
                    self.pressed.push(*k);
                    if self.keys.contains(k) {
                        self.voices.push(Voice { key: *k, phase: 0.0, age: 0, released: None });
                        self.humming = self.drone;
                    }
                }
            }
            let mut out = Vec::with_capacity(blocks * BLOCK);
            for _ in 0..blocks * BLOCK {
                let mut s = 0f64;
                for v in &mut self.voices {
                    v.phase += hz(v.key as f64 + self.semis) / SR;
                    v.age += 1;
                    let mut g = if (v.age as f64) < self.late * SR { 0.0 } else { 0.25 };
                    if self.attack > 0.0 {
                        let slower = if self.slower_low { 2f64.powf((60.0 - v.key as f64).max(0.0) / 6.0) } else { 1.0 };
                        g *= (v.age as f64 / SR / (self.attack * slower)).min(1.0).powi(3);
                    }
                    if let Some(r) = v.released.as_mut() {
                        *r += 1;
                        g *= (-(*r as f64 / SR) / self.release * 6.9).exp();
                    }
                    s += g * (TAU * v.phase).sin();
                }
                if self.humming {
                    s += 0.05 * (TAU * 110.0 * self.past.len() as f64 / SR).sin();
                }
                if self.echo > 0.0 {
                    let back = (self.echo * SR) as usize;
                    if self.past.len() >= back {
                        s += 0.5 * self.past[self.past.len() - back] as f64;
                    }
                }
                self.past.push(s as f32);
                out.push(s as f32);
            }
            self.voices.retain(|v| v.released.map(|r| (r as f64) < self.release * SR * 2.0).unwrap_or(true));
            Ok(out)
        }
        fn reset(&mut self) -> Result<(), String> {
            self.resets += 1;
            self.voices.clear();
            Ok(())
        }
    }

    fn opts() -> Options {
        Options { keys: vec![], held_key: None, limit: Duration::from_secs(20), pause: Duration::from_millis(1) }
    }

    fn sound(f: &mut Fake, o: &Options) -> Measured {
        match run(f, o).unwrap() {
            Outcome::Sound(m) => m,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_range_is_exact_and_tails_do_not_count() {
        // a release of 3 s: every note rings on long after its key is up
        let mut f = Fake::new(40..=70);
        f.release = 3.0;
        let m = sound(&mut f, &opts());
        assert_eq!((m.low, m.high), (40, 70));
        assert_eq!(m.pitch, follows(0));
        assert!(m.held.sustains && m.held.tone == "dark" && m.held.decay_ms == 0, "{:?}", m.held);
        assert_eq!(f.resets, 0);
    }

    #[test]
    fn echoes_do_not_count_as_notes() {
        // each note comes back 0.6 s later at half the level, again and again
        let mut f = Fake::new(48..=72);
        f.echo = 0.6;
        let m = sound(&mut f, &opts());
        assert_eq!((m.low, m.high), (48, 72));
        assert_eq!(m.pitch, follows(0));
    }

    #[test]
    fn a_tail_longer_than_the_wait_is_ended_by_a_reset() {
        // a minute of release: no wait is long enough
        let mut f = Fake::new(40..=70);
        f.release = 60.0;
        let m = sound(&mut f, &opts());
        assert_eq!((m.low, m.high), (40, 70));
        assert_eq!(m.pitch, follows(0));
        assert!(f.resets > 0);
    }

    #[test]
    fn a_sound_that_never_goes_quiet_keeps_every_key_and_no_pitch() {
        let mut f = Fake::new(40..=70);
        f.drone = true;
        let m = sound(&mut f, &opts());
        assert_eq!((m.low, m.high), (0, 127));
        assert_eq!(m.pitch.kind, "");
        assert!(m.held.sustains, "{:?}", m.held);
    }

    #[test]
    fn every_key_of_a_synth_plays() {
        let m = sound(&mut Fake::new(0..=127), &opts());
        assert_eq!((m.low, m.high), (0, 127));
    }

    #[test]
    fn an_instrument_with_gaps_gets_its_lowest_and_highest_keys() {
        // a drum kit: 60, the usual key to hold, has no sample
        let kit = [36u8, 38, 40, 42, 46, 48, 49, 51, 62, 70, 82];
        let m = sound(&mut Fake::new(kit), &opts());
        assert_eq!((m.low, m.high), (36, 82));
    }

    #[test]
    fn one_key_is_found_with_and_without_its_catalogue_key() {
        for known in [vec![35u8], vec![]] {
            let mut f = Fake::new([35u8]);
            let m = sound(&mut f, &Options { keys: known.clone(), ..opts() });
            assert_eq!((m.low, m.high), (35, 35), "{known:?}");
            // one key can't tell a pitch that follows from a fixed one
            assert_eq!(m.pitch.kind, "");
            // with the catalogue key it is the first key pressed
            if !known.is_empty() {
                assert_eq!(f.pressed[0], 35);
            }
        }
    }

    #[test]
    fn catalogue_keys_are_tried_first() {
        let o = Options { keys: (67..=120).collect(), ..opts() };
        let keys = round_keys(&o, 0);
        assert!(keys[..12].iter().all(|k| (67..=120).contains(k)), "{keys:?}");
        assert!(keys.contains(&60));
        // every key is in the second try, and in every other one after it
        for round in [1, 3] {
            let mut all = round_keys(&opts(), round);
            all.sort();
            assert_eq!(all, (0..128).collect::<Vec<u8>>());
        }
        assert_eq!(round_keys(&opts(), 0), [60, 48, 72, 36, 84, 67, 40]);
    }

    #[test]
    fn a_sound_that_loads_late_is_waited_for() {
        let mut f = Fake::new(36..=84);
        f.loads_after = 400;
        let m = sound(&mut f, &opts());
        assert_eq!((m.low, m.high), (36, 84));
    }

    #[test]
    fn no_sound_within_the_limit_is_not_loaded() {
        let mut f = Fake::new(36..=84);
        f.loads_after = usize::MAX;
        let o = Options { limit: Duration::from_millis(30), ..opts() };
        assert_eq!(run(&mut f, &o).unwrap(), Outcome::NotLoaded);
        // every key was tried
        let mut pressed = f.pressed.clone();
        pressed.sort();
        pressed.dedup();
        assert_eq!(pressed.len(), 0, "nothing is pressed before it loads in this fake");
        assert!(f.calls > 256);
    }

    #[test]
    fn a_sound_that_starts_late_is_found_and_ranged() {
        // half a second from the key to the sound: the short test notes hear nothing
        let mut f = Fake::new(50..=60);
        f.late = 0.5;
        let m = sound(&mut f, &opts());
        assert_eq!((m.low, m.high), (50, 60));
    }

    #[test]
    fn a_sound_that_comes_up_slowly_gets_its_whole_range() {
        // audible 0.18 s after the key goes down: the short test notes (0.16 s) hear it only
        // after the key is up, in its long release
        let mut f = Fake::new(40..=70);
        f.attack = 1.15;
        f.release = 2.0;
        let first = first_sound(&mut f, &opts()).unwrap().unwrap();
        assert_eq!((first.key, first.listen), (60, LISTEN), "heard on a short note: {first:?}");
        let mut f = Fake::new(40..=70);
        f.attack = 1.15;
        f.release = 2.0;
        let m = sound(&mut f, &opts());
        assert_eq!((m.low, m.high), (40, 70));
        assert_eq!(m.pitch, follows(0));
        assert!(m.held.sustains && m.held.attack_ms > 500, "{:?}", m.held);
    }

    #[test]
    fn keys_that_come_up_more_slowly_than_the_held_one_are_in_the_range() {
        // key 60 is audible after 0.06 s, key 40 after 0.64 s
        let mut f = Fake::new(40..=70);
        f.attack = 0.4;
        f.slower_low = true;
        f.release = 2.0;
        let m = sound(&mut f, &opts());
        assert_eq!((m.low, m.high), (40, 70));
    }

    #[test]
    fn a_transposed_instrument_is_measured_through_the_whole_test() {
        let mut f = Fake::new(30..=90);
        f.semis = -12.0;
        assert_eq!(sound(&mut f, &opts()).pitch, follows(-12));
        let mut f = Fake::new(30..=90);
        f.semis = 7.3;
        let p = sound(&mut f, &opts()).pitch;
        assert_eq!((p.kind, p.off_semis), ("follows", 7));
        assert!((p.off_cents - 30.0).abs() <= 3.0, "{p:?}");
    }

    #[test]
    fn a_player_that_stops_is_an_error() {
        struct Dead;
        impl Player for Dead {
            fn play(&mut self, _: &[u8], _: &[u8], _: usize) -> Result<Vec<f32>, String> {
                Err("the plugin stopped".into())
            }
        }
        assert_eq!(run(&mut Dead, &opts()), Err("the plugin stopped".into()));
    }
}
