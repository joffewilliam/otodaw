//! The steady tones in a sound: which notes it holds, how much of its energy they are, and how far
//! they sit from concert pitch. The key check (`measure::keys`) reads rendered stems and built
//! samples with it.
//!
//! How it reads a sound:
//!
//! - The sound goes down to about 12 kHz and into 4096-point Hann frames (0.34 s, a step of
//!   0.085 s). A frame that long averages a vibrato out and tells notes a semitone apart from
//!   about 200 Hz up.
//! - A tone starts at a peak that stands 13 dB above the bins around it. Noise and dense cymbal
//!   sound have no such peaks.
//! - The peak that gathers the most energy in the bands around its whole multiples is a
//!   fundamental and takes those bands with it, then the next. So the overtones of a note (its
//!   fifth, its major third) count as that note, not as notes of their own, and so does what a
//!   vibrato or a detuned unison spreads around them.
//! - A tone counts when it stays within 40 cents from frame to frame for 3 frames or more. One
//!   that keeps moving one way (a glide, a kick's sweep, a riser) is set apart as moving.
//! - A tone is held when its energy is spread over about 0.25 s or more. A short hit that dies
//!   away (a kick's tail, a pluck) is steady but not held.

use super::key::decimate_to;
use engine::fft::Rfft;
use music_model::theory::Pcs;
use std::ops::Range;

/// The rate the sound is read at.
const RATE: f64 = 12000.0;
const N: usize = 4096;
const HOP: usize = 1024;
/// Seconds one frame covers.
pub const FRAME_S: f64 = N as f64 / RATE;
/// The band that is read. A0 is 27.5 Hz.
const F_LO: f64 = 27.0;
const F_HI: f64 = 5500.0;
/// The highest fundamental (C7 is 2093 Hz).
const F0_HI: f64 = 2100.0;
/// A peak is at least this share of the frame's strongest bin, and this many times the median of
/// the 65 bins around it (13 dB: one noise bin in a million reaches that).
const PEAK_FLOOR: f64 = 1e-4;
const STAND_OUT: f64 = 20.0;
const AROUND: usize = 32;
/// A frame is read when it has this share of the loudest frame's energy (-60 dB).
const FRAME_FLOOR: f64 = 1e-6;
const MAX_TONES: usize = 8;
/// The strongest peaks of a frame that can start a tone.
const MAX_STARTS: usize = 16;
const HARMONICS: f64 = 20.0;
/// A bin can belong to a tone when it is this many times the median of the bins around its block.
const OVER_FLOOR: f64 = 4.0;
const BLOCK: usize = 32;
/// The band around an overtone that belongs to its tone: 40 cents each way (the width of a
/// detuned unison or a vibrato), at least 2.5 bins (the width of one steady partial), and never
/// more than 0.3 of the fundamental, so the bands of a low note leave room between them.
const OVERTONE_WIDTH: f64 = 0.0234;
const BAND_MIN_BINS: f64 = 2.5;
const BAND_MAX: f64 = 0.3;
/// A fundamental's own peak holds at least this share of what it gathers, so a weak low peak
/// can't take a chord above it as its overtones.
const OWN_SHARE: f64 = 0.02;
/// A tone is at least this share of the frame's peak energy.
const TONE_SHARE: f64 = 0.02;
/// Tones of one frame nearer than this many semitones are one tone.
const SAME_TONE: f64 = 0.6;
/// Semitones a tone can move from one frame to the next.
const LINK: f64 = 0.4;
const MIN_FRAMES: usize = 3;
/// Frames a tone's energy is spread over before it is held (`spread`): about 0.25 s of sound.
const HELD_FRAMES: f64 = 4.5;
/// Semitones a tone's trend covers over the 4 frames each side before it is a glide.
const GLIDE: f64 = 0.35;
const GLIDE_FRAMES: usize = 4;
/// The tuning offset is used when the tones agree on it this well (1 is all the same offset).
pub const TUNING_AGREES: f64 = 0.5;

/// One steady tone in one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tone {
    pub frame: usize,
    /// The fundamental as a MIDI number with cents.
    pub midi: f64,
    /// Energy of the fundamental and its overtones.
    pub energy: f64,
    /// Part of a tone whose energy is spread over about 0.25 s or more.
    pub held: bool,
    /// Part of a glide.
    pub moving: bool,
}

/// The tones of a sound, frame by frame.
#[derive(Clone, Debug, Default)]
pub struct Tones {
    /// The rate the frames were read at, and the frames of silence put before the sound.
    rate: f64,
    pad: usize,
    /// Energy of each frame in the band.
    pub total: Vec<f64>,
    /// In frame order.
    pub tones: Vec<Tone>,
}

/// What a stretch of a sound holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    /// Energy of everything in the band.
    pub total: f64,
    /// Energy of the steady tones by the pitch class of their fundamental (C first), after the
    /// tuning offset is taken out. Glides are not in it.
    pub pcs: Pcs,
    /// The part of `pcs` in held tones.
    pub held: f64,
    /// Energy of the glides.
    pub moving: f64,
    /// Cents the steady tones sit above (+) or below (-) concert pitch, -50 to 50.
    pub cents: f64,
    /// How well the tones agree on `cents`: 1 when all sit at the same offset, near 0 when they
    /// are spread all over.
    pub agree: f64,
}

impl Heard {
    /// Energy of the steady tones.
    pub fn pitched(&self) -> f64 {
        self.pcs.iter().sum()
    }
}

impl Tones {
    pub fn frames(&self) -> usize {
        self.total.len()
    }

    /// The frames whose middle is in seconds `t0..t1` of the sound.
    pub fn frames_in(&self, t0: f64, t1: f64) -> Range<usize> {
        let at = |t: f64| -> usize {
            let x = (t * self.rate + self.pad as f64 - (N / 2) as f64) / HOP as f64;
            (x.ceil().max(0.0) as usize).min(self.total.len())
        };
        let (a, b) = (at(t0), at(t1));
        a..b.max(a)
    }

    /// The tuning of the steady tones in `frames`: (cents from concert pitch, how well they agree).
    pub fn tuning(&self, frames: &Range<usize>) -> (f64, f64) {
        let (mut re, mut im, mut all) = (0.0, 0.0, 0.0);
        for t in self.tones.iter().filter(|t| frames.contains(&t.frame) && !t.moving) {
            let a = 2.0 * std::f64::consts::PI * (t.midi - t.midi.round());
            re += t.energy * a.cos();
            im += t.energy * a.sin();
            all += t.energy;
        }
        if all <= 0.0 {
            return (0.0, 0.0);
        }
        (im.atan2(re) / (2.0 * std::f64::consts::PI) * 100.0, (re * re + im * im).sqrt() / all)
    }

    /// What `frames` hold, with the pitch classes read `cents` off concert pitch.
    pub fn read_at(&self, frames: &Range<usize>, cents: f64) -> Heard {
        let mut h = Heard { total: self.total[frames.start.min(self.total.len())..frames.end.min(self.total.len())].iter().sum(), ..Heard::default() };
        for t in self.tones.iter().filter(|t| frames.contains(&t.frame)) {
            if t.moving {
                h.moving += t.energy;
                continue;
            }
            let pc = ((t.midi - cents / 100.0).round() as i64).rem_euclid(12) as usize;
            h.pcs[pc] += t.energy;
            if t.held {
                h.held += t.energy;
            }
        }
        let (cents, agree) = self.tuning(frames);
        h.cents = cents;
        h.agree = agree;
        h
    }

    /// What `frames` hold. The pitch classes are read at the stretch's own tuning when its tones
    /// agree on one.
    pub fn read(&self, frames: &Range<usize>) -> Heard {
        let (cents, agree) = self.tuning(frames);
        self.read_at(frames, if agree >= TUNING_AGREES { cents } else { 0.0 })
    }

    /// The whole sound.
    pub fn read_all(&self) -> Heard {
        self.read(&(0..self.frames()))
    }
}

/// The frames a tone's energy is spread over: all of them for a level tone, about 1 / (1 - r)
/// for one that falls by `r` a frame.
fn spread(e: &[f64]) -> f64 {
    let (s, q) = e.iter().fold((0.0, 0.0), |(s, q), v| (s + v, q + v * v));
    if q > 0.0 {
        s * s / q
    } else {
        0.0
    }
}

/// The slope of the line through the values, per step: which way they move, whatever wobble is
/// on top.
fn trend(v: &[f64]) -> f64 {
    let n = v.len() as f64;
    if v.len() < 2 {
        return 0.0;
    }
    let (mx, my) = ((n - 1.0) / 2.0, v.iter().sum::<f64>() / n);
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for (i, y) in v.iter().enumerate() {
        sxy += (i as f64 - mx) * (y - my);
        sxx += (i as f64 - mx) * (i as f64 - mx);
    }
    sxy / sxx
}

/// Where a Hann-windowed sine sits between the bins around its strongest bin `k` (Grandke).
fn fine(p: &[f64], k: usize) -> f64 {
    let (m0, ml, mr) = (p[k].sqrt(), p[k - 1].sqrt(), p[k + 1].sqrt());
    if m0 <= 0.0 {
        return k as f64;
    }
    let d = if mr >= ml {
        let r = mr / m0;
        (2.0 * r - 1.0) / (r + 1.0)
    } else {
        let r = ml / m0;
        -(2.0 * r - 1.0) / (r + 1.0)
    };
    k as f64 + d.clamp(-0.5, 0.5)
}

/// The bins of one frame's power spectrum that can start a tone: peaks that stand out from the
/// bins around them, strongest first, at most `MAX_STARTS`.
fn starts(p: &[f64], lo: usize, hi: usize, scratch: &mut Vec<f64>) -> Vec<usize> {
    let top = p[lo..=hi].iter().cloned().fold(0.0, f64::max);
    let mut out = vec![];
    if top <= 0.0 {
        return out;
    }
    for k in lo..=hi {
        if !(p[k] > p[k - 1] && p[k] >= p[k + 1] && p[k] >= top * PEAK_FLOOR) {
            continue;
        }
        let (a, b) = (k.saturating_sub(AROUND).max(1), (k + AROUND).min(p.len() - 1));
        scratch.clear();
        scratch.extend_from_slice(&p[a..=b]);
        let mid = scratch.len() / 2;
        let med = *scratch.select_nth_unstable_by(mid, |x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal)).1;
        if p[k] >= STAND_OUT * med {
            out.push(k);
        }
    }
    out.sort_by(|x, y| p[*y].partial_cmp(&p[*x]).unwrap_or(std::cmp::Ordering::Equal));
    out.truncate(MAX_STARTS);
    out
}

/// The spectrum with everything near the floor taken out: a bin stays when it is `OVER_FLOOR`
/// times the median of the 96 bins around its block of 32. What stays is what a tone can hold.
fn over_floor(p: &[f64], lo: usize, hi: usize, scratch: &mut Vec<f64>) -> Vec<f64> {
    let mut live = vec![0.0; p.len()];
    let mut a = lo;
    while a <= hi {
        let b = (a + BLOCK - 1).min(hi);
        let (wa, wb) = (a.saturating_sub(BLOCK).max(1), (b + BLOCK).min(p.len() - 1));
        scratch.clear();
        scratch.extend_from_slice(&p[wa..=wb]);
        let mid = scratch.len() / 2;
        let med = *scratch.select_nth_unstable_by(mid, |x, y| x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal)).1;
        for k in a..=b {
            if p[k] >= OVER_FLOOR * med && p[k] > 0.0 {
                live[k] = p[k];
            }
        }
        a = b + 1;
    }
    live
}

/// The tones of one frame: (fundamental in Hz, energy), strongest first. A tone starts at a peak
/// and holds what is left of the spectrum in a band around each whole multiple of it.
fn frame_tones(p: &[f64], bin: f64, lo: usize, hi: usize, scratch: &mut Vec<f64>) -> Vec<(f64, f64)> {
    let cands: Vec<(usize, f64)> = starts(p, lo, hi, scratch).into_iter().map(|k| (k, fine(p, k) * bin)).filter(|c| c.1 <= F0_HI).collect();
    let mut out = vec![];
    if cands.is_empty() {
        return out;
    }
    let mut live = over_floor(p, lo, hi, scratch);
    let all: f64 = live.iter().sum();
    // the bins of the band around overtone `h` of `f0`
    let band = |f0: f64, h: f64| -> Option<(usize, usize)> {
        let half = (h * f0 * OVERTONE_WIDTH).max(BAND_MIN_BINS * bin).min(BAND_MAX * f0);
        let (a, b) = ((((h * f0 - half) / bin).ceil() as usize).max(lo), (((h * f0 + half) / bin).floor() as usize).min(hi));
        (a <= b).then_some((a, b))
    };
    let mut sums = vec![0.0; live.len() + 1];
    while out.len() < MAX_TONES {
        for k in 0..live.len() {
            sums[k + 1] = sums[k] + live[k];
        }
        let in_band = |f0: f64, h: f64| band(f0, h).map_or(0.0, |(a, b)| sums[b + 1] - sums[a]);
        let mut best: Option<(f64, f64)> = None;
        for (_, f0) in cands.iter().filter(|c| live[c.0] > 0.0) {
            let own = in_band(*f0, 1.0);
            let got: f64 = (1..=(F_HI / f0).min(HARMONICS) as usize).map(|h| in_band(*f0, h as f64)).sum();
            if own >= OWN_SHARE * got && best.is_none_or(|b| got > b.1) {
                best = Some((*f0, got));
            }
        }
        let Some((f0, got)) = best.filter(|b| b.1 >= TONE_SHARE * all) else { break };
        // the fundamental from the middle of the energy in its first four bands: the middle holds
        // still when a vibrato or a detuned unison moves the peak, and the higher bands place it
        // more finely
        let (mut num, mut den) = (0.0, 0.0);
        for h in 1..=(F_HI / f0).min(HARMONICS) as usize {
            let Some((a, b)) = band(f0, h as f64) else { continue };
            if h <= 4 {
                num += (a..=b).map(|k| live[k] * k as f64 * bin).sum::<f64>();
                den += (sums[b + 1] - sums[a]) * h as f64;
            }
            for v in &mut live[a..=b] {
                *v = 0.0;
            }
        }
        let f = if den > 0.0 { num / den } else { f0 };
        // two tones closer than a semitone are one detuned sound: no music holds notes that near
        match out.iter_mut().find(|(g, _): &&mut (f64, f64)| (12.0 * (f / *g).log2()).abs() < SAME_TONE) {
            Some(t) => {
                t.0 = (t.0.ln() * t.1 + f.ln() * got) / (t.1 + got);
                t.0 = t.0.exp();
                t.1 += got;
            }
            None => out.push((f, got)),
        }
    }
    out
}

/// The steady tones of a mono sound at rate `sr`.
pub fn tones(mono: &[f32], sr: f64) -> Tones {
    let (x, rate) = decimate_to(mono, sr, RATE);
    // silence before and after, so a sound shorter than a frame is still in several frames
    let pad = N - HOP;
    let frames = if x.is_empty() { 0 } else { (x.len() + pad).div_ceil(HOP) };
    let mut out = Tones { rate, pad, total: vec![0.0; frames], tones: vec![] };
    if frames == 0 {
        return out;
    }
    let win: Vec<f64> = (0..N).map(|k| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * k as f64 / N as f64).cos()).collect();
    let bin = rate / N as f64;
    let (lo, hi) = (((F_LO / bin).ceil() as usize).max(2), ((F_HI / bin).floor() as usize).min(N / 2 - 1));
    let mut fft = Rfft::new(N);
    let mut buf = vec![0.0; N];
    let mut spec: Vec<Vec<f64>> = Vec::with_capacity(frames);
    for (t, total) in out.total.iter_mut().enumerate() {
        let start = (t * HOP) as i64 - pad as i64;
        let mut any = false;
        for (k, b) in buf.iter_mut().enumerate() {
            let i = start + k as i64;
            let v = if i >= 0 && (i as usize) < x.len() { x[i as usize] as f64 } else { 0.0 };
            any |= v != 0.0;
            *b = v * win[k];
        }
        let mut p = vec![0.0; N / 2 + 1];
        if any {
            fft.power(&buf, &mut p);
        }
        *total = p[lo..=hi].iter().sum();
        spec.push(p);
    }
    let loudest = out.total.iter().cloned().fold(0.0, f64::max);
    if loudest <= 0.0 {
        return out;
    }
    // tones frame by frame, linked into chains: a tone goes on from the nearest tone of the frame
    // before, strongest first
    let mut chains: Vec<Vec<Tone>> = vec![];
    let mut prev: Vec<(usize, f64)> = vec![];
    let mut scratch = vec![];
    for (t, p) in spec.iter().enumerate() {
        let mut now: Vec<(usize, f64)> = vec![];
        if out.total[t] >= loudest * FRAME_FLOOR {
            let mut used = vec![false; prev.len()];
            for (f0, energy) in frame_tones(p, bin, lo, hi, &mut scratch) {
                let midi = 69.0 + 12.0 * (f0 / 440.0).log2();
                let near = (0..prev.len()).filter(|i| !used[*i] && (prev[*i].1 - midi).abs() <= LINK).min_by(|a, b| (prev[*a].1 - midi).abs().partial_cmp(&(prev[*b].1 - midi).abs()).unwrap_or(std::cmp::Ordering::Equal));
                let chain = match near {
                    Some(i) => {
                        used[i] = true;
                        prev[i].0
                    }
                    None => {
                        chains.push(vec![]);
                        chains.len() - 1
                    }
                };
                chains[chain].push(Tone { frame: t, midi, energy, held: false, moving: false });
                now.push((chain, midi));
            }
        }
        prev = now;
    }
    for mut c in chains {
        if c.len() < MIN_FRAMES {
            continue;
        }
        let held = spread(&c.iter().map(|t| t.energy).collect::<Vec<_>>()) >= HELD_FRAMES;
        let midi: Vec<f64> = c.iter().map(|t| t.midi).collect();
        for (i, t) in c.iter_mut().enumerate() {
            let (a, b) = (i.saturating_sub(GLIDE_FRAMES), (i + GLIDE_FRAMES).min(midi.len() - 1));
            t.moving = (trend(&midi[a..=b]) * (2 * GLIDE_FRAMES) as f64).abs() > GLIDE;
            t.held = held;
        }
        out.tones.extend(c);
    }
    out.tones.sort_by_key(|t| t.frame);
    out
}

/// The mono mix of a stereo sound. When the two sides cancel (one is the other flipped), the left.
pub fn mono_mix(l: &[f32], r: &[f32]) -> Vec<f32> {
    let n = l.len().min(r.len());
    let mid: Vec<f32> = (0..n).map(|i| 0.5 * (l[i] + r[i])).collect();
    let e = |x: &[f32]| x.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>();
    if e(&mid) < 0.05 * e(&l[..n]) {
        return l[..n].to_vec();
    }
    mid
}

#[cfg(test)]
pub mod testing {
    //! Sounds for the tests of this file and of the key check: built from sines, with a fixed
    //! noise sequence, so every run reads the same audio.

    pub const SR: f64 = 48000.0;
    const TAU: f64 = 2.0 * std::f64::consts::PI;

    pub fn hz(midi: f64) -> f64 {
        440.0 * 2f64.powf((midi - 69.0) / 12.0)
    }

    /// Noise from -1 to 1, the same every time for the same seed.
    pub fn noise(n: usize, seed: u64) -> Vec<f32> {
        let mut s = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                ((s >> 33) as f64 / (1u64 << 31) as f64 - 1.0) as f32
            })
            .collect()
    }

    /// A note of `secs` seconds starting at `at` seconds, added to `out`: partials with the given
    /// levels (the first is the fundamental), a 5 ms attack, and a fall of `decay` seconds to
    /// 1/e (0: a level note with a 20 ms release).
    pub fn note(out: &mut Vec<f32>, at: f64, secs: f64, midi: f64, partials: &[f64], amp: f64, decay: f64) {
        let (a, n) = ((at * SR) as usize, (secs * SR) as usize);
        if out.len() < a + n {
            out.resize(a + n, 0.0);
        }
        let f = hz(midi);
        for i in 0..n {
            let t = i as f64 / SR;
            let env = (t / 0.005).min(1.0) * if decay > 0.0 { (-t / decay).exp() } else { ((secs - t) / 0.02).min(1.0) };
            let mut v = 0.0;
            for (h, lv) in partials.iter().enumerate() {
                v += lv * (TAU * f * (h + 1) as f64 * t).sin();
            }
            out[a + i] += (amp * env * v) as f32;
        }
    }

    /// The partials of a saw wave (1/h) up to `n`.
    pub fn saw(n: usize) -> Vec<f64> {
        (1..=n).map(|h| 1.0 / h as f64).collect()
    }

    /// A kick: a sine that falls from 220 Hz to `low` Hz in about 60 ms and dies away in 0.25 s.
    pub fn kick(out: &mut Vec<f32>, at: f64, low: f64) {
        let (a, n) = ((at * SR) as usize, (0.4 * SR) as usize);
        if out.len() < a + n {
            out.resize(a + n, 0.0);
        }
        let mut ph = 0.0;
        for i in 0..n {
            let t = i as f64 / SR;
            ph += TAU * (low + (220.0 - low) * (-t / 0.02).exp()) / SR;
            out[a + i] += (0.8 * (-t / 0.07).exp() * ph.sin()) as f32;
        }
    }

    /// A tone whose pitch follows `midi_at(t)`.
    pub fn sweep(secs: f64, partials: &[f64], amp: f64, midi_at: impl Fn(f64) -> f64) -> Vec<f32> {
        let n = (secs * SR) as usize;
        let mut ph = 0.0;
        (0..n)
            .map(|i| {
                let t = i as f64 / SR;
                ph += TAU * hz(midi_at(t)) / SR;
                let env = (t / 0.005).min(1.0) * ((secs - t) / 0.02).min(1.0);
                (amp * env * partials.iter().enumerate().map(|(h, lv)| lv * (ph * (h + 1) as f64).sin()).sum::<f64>()) as f32
            })
            .collect()
    }

    /// A feedback echo: `x` plus copies `secs` apart, each `gain` of the one before.
    pub fn echo(x: &[f32], secs: f64, gain: f32, tail: f64) -> Vec<f32> {
        let d = (secs * SR) as usize;
        let mut y = x.to_vec();
        y.resize(x.len() + (tail * SR) as usize, 0.0);
        for i in d..y.len() {
            y[i] += gain * y[i - d];
        }
        y
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    fn share(h: &Heard, pc: usize) -> f64 {
        h.pcs[pc] / h.total
    }

    #[test]
    fn a_note_with_strong_overtones_is_one_pitch_class() {
        // A2 as a saw, and as a sound whose third and fifth harmonics are louder than its fundamental
        for partials in [saw(20), vec![0.5, 0.3, 1.0, 0.2, 0.8, 0.1, 0.3]] {
            let mut x = vec![];
            note(&mut x, 0.0, 2.0, 45.0, &partials, 0.2, 0.0);
            let h = tones(&x, SR).read_all();
            assert!(share(&h, 9) > 0.9, "A holds {} of the sound: {:?}", share(&h, 9), h.pcs);
            assert!(h.held / h.total > 0.9);
            assert!(h.cents.abs() < 3.0 && h.agree > 0.95, "{} {}", h.cents, h.agree);
        }
    }

    #[test]
    fn a_low_sine_is_placed_within_a_few_cents() {
        for midi in [28.0, 33.0, 36.0, 40.3, 47.0] {
            let mut x = vec![];
            note(&mut x, 0.0, 2.0, midi, &[1.0], 0.5, 0.0);
            let t = tones(&x, SR);
            let h = t.read_all();
            let want = (midi - (midi as f64).round()) * 100.0;
            assert!((h.cents - want).abs() < 5.0, "midi {midi}: {} cents, want {want}", h.cents);
            assert!(h.pitched() / h.total > 0.9, "midi {midi}");
        }
    }

    #[test]
    fn a_chord_gives_each_of_its_notes() {
        // C minor, close and spread
        for keys in [[48.0, 51.0, 55.0], [43.0, 60.0, 63.0]] {
            let mut x = vec![];
            for k in keys {
                note(&mut x, 0.0, 2.0, k, &saw(12), 0.15, 0.0);
            }
            let h = tones(&x, SR).read_all();
            for pc in [0, 3, 7] {
                assert!(share(&h, pc) > 0.12, "{keys:?}: pitch class {pc} holds {}: {:?}", share(&h, pc), h.pcs);
            }
            let rest: f64 = (0..12).filter(|p| ![0, 3, 7].contains(p)).map(|p| h.pcs[p]).sum();
            assert!(rest / h.total < 0.03, "{keys:?}: {:?}", h.pcs);
        }
        // a note that is a whole multiple of the bass (G4 is 6 times C2) counts as its overtone;
        // the minor third above it does not
        let mut x = vec![];
        for k in [36.0, 63.0, 67.0] {
            note(&mut x, 0.0, 2.0, k, &saw(12), 0.15, 0.0);
        }
        let h = tones(&x, SR).read_all();
        assert!(share(&h, 0) > 0.3 && share(&h, 3) > 0.12, "{:?} of {}", h.pcs, h.total);
        let rest: f64 = (0..12).filter(|p| ![0, 3, 7].contains(p)).map(|p| h.pcs[p]).sum();
        assert!(rest / h.total < 0.03, "{:?}", h.pcs);
    }

    #[test]
    fn a_detuned_tone_reads_its_cents() {
        for cents in [-40.0, -25.0, 30.0, 45.0] {
            let mut x = vec![];
            note(&mut x, 0.0, 2.0, 57.0 + cents / 100.0, &saw(10), 0.2, 0.0);
            note(&mut x, 2.0, 2.0, 60.0 + cents / 100.0, &saw(10), 0.2, 0.0);
            let h = tones(&x, SR).read_all();
            assert!((h.cents - cents).abs() < 3.0, "{cents}: read {}", h.cents);
            assert!(h.agree > 0.95);
            // the pitch classes are read at that tuning: A and C, not their neighbours
            assert!(share(&h, 9) > 0.4 && share(&h, 0) > 0.4, "{cents}: {:?}", h.pcs);
        }
    }

    #[test]
    fn a_unison_detuned_both_ways_is_in_tune() {
        // seven saws spread over 30 cents each way, like a supersaw
        let mut x = vec![];
        for d in [-30.0, -20.0, -10.0, 0.0, 10.0, 20.0, 30.0] {
            note(&mut x, 0.0, 3.0, 57.0 + d / 100.0, &saw(16), 0.05, 0.0);
        }
        let h = tones(&x, SR).read_all();
        assert!(h.cents.abs() < 8.0, "{}", h.cents);
        assert!(share(&h, 9) > 0.6, "{:?} of {}", h.pcs, h.total);
        let rest: f64 = (0..12).filter(|p| *p != 9).map(|p| h.pcs[p]).sum();
        assert!(rest / h.total < 0.05, "{:?}", h.pcs);
    }

    #[test]
    fn vibrato_reads_as_the_note_it_is_around() {
        // 40 cents each way, 5.5 times a second
        let x = sweep(3.0, &saw(8), 0.2, |t| 62.0 + 0.4 * (2.0 * std::f64::consts::PI * 5.5 * t).sin());
        let h = tones(&x, SR).read_all();
        assert!(share(&h, 2) > 0.5, "{:?} of {}", h.pcs, h.total);
        let rest: f64 = (0..12).filter(|p| *p != 2).map(|p| h.pcs[p]).sum();
        assert!(rest / h.total < 0.05, "{:?}", h.pcs);
        assert!(h.cents.abs() < 12.0, "{}", h.cents);
    }

    #[test]
    fn a_glide_is_moving_and_adds_no_pitch_classes() {
        // an octave up over 4 seconds, as a riser does
        let x = sweep(4.0, &saw(8), 0.2, |t| 48.0 + 3.0 * t);
        let h = tones(&x, SR).read_all();
        assert!(h.pitched() / h.total < 0.05, "{:?} of {}", h.pcs, h.total);
        assert!(h.moving / h.total > 0.5, "{} of {}", h.moving, h.total);
        // a slide from one held note to the next: the two notes count, the way between does not
        let x = sweep(3.0, &saw(8), 0.2, |t| if t < 1.2 { 45.0 } else if t < 1.5 { 45.0 + (t - 1.2) / 0.3 * 7.0 } else { 52.0 });
        let h = tones(&x, SR).read_all();
        assert!(share(&h, 9) > 0.25 && share(&h, 4) > 0.25, "{:?} of {}", h.pcs, h.total);
        let rest: f64 = (0..12).filter(|p| *p != 9 && *p != 4).map(|p| h.pcs[p]).sum();
        assert!(rest / h.total < 0.04, "{:?} of {}", h.pcs, h.total);
    }

    #[test]
    fn noise_and_drums_have_no_held_tone() {
        let n = noise(3 * 48000, 7);
        let h = tones(&n, SR).read_all();
        assert!(h.pitched() / h.total < 0.02, "noise: {} of {}", h.pitched(), h.total);
        // a kick on every beat: its tail is a tone, but not a held one
        let mut k = vec![];
        for b in 0..8 {
            kick(&mut k, b as f64 * 0.5, 50.0);
        }
        let h = tones(&k, SR).read_all();
        assert!(h.held / h.total < 0.2, "kick: held {} of {}", h.held, h.total);
        // a snare: a short 190 Hz body under a burst of noise
        let mut s = vec![0f32; 4 * 48000];
        let nz = noise(9600, 3);
        for hit in 0..4 {
            let a = hit * 48000 + 24000;
            for i in 0..9600 {
                let t = i as f64 / SR;
                s[a + i] += (0.5 * (-t / 0.04).exp()) as f32 * nz[i] + (0.4 * (-t / 0.05).exp() * (2.0 * std::f64::consts::PI * 190.0 * t).sin()) as f32;
            }
        }
        let h = tones(&s, SR).read_all();
        assert!(h.held / h.total < 0.2, "snare: held {} of {}", h.held, h.total);
        // a long 808 is held
        let mut b = vec![];
        note(&mut b, 0.0, 1.5, 31.0, &[1.0, 0.3, 0.1], 0.6, 0.6);
        let h = tones(&b, SR).read_all();
        assert!(h.held / h.total > 0.8 && share(&h, 7) > 0.8, "808: {:?} of {}, held {}", h.pcs, h.total, h.held);
    }

    #[test]
    fn short_notes_are_steady_but_not_held() {
        // sixteenth notes at 140 bpm that die away, around A4
        let mut x = vec![];
        for (i, k) in [69.0, 72.0, 76.0, 81.0].iter().cycle().take(32).enumerate() {
            note(&mut x, i as f64 * 0.107, 0.107, *k, &saw(8), 0.3, 0.05);
        }
        let h = tones(&x, SR).read_all();
        assert!(h.pitched() / h.total > 0.6, "{} of {}", h.pitched(), h.total);
        let named: f64 = [9, 0, 4].iter().map(|p| h.pcs[*p]).sum();
        assert!(named / h.pitched() > 0.95, "{:?}", h.pcs);
        assert!(h.held / h.total < 0.3, "held {} of {}", h.held, h.total);
    }

    #[test]
    fn frames_follow_the_seconds() {
        let mut x = vec![];
        note(&mut x, 0.0, 2.0, 57.0, &[1.0], 0.3, 0.0);
        note(&mut x, 2.0, 2.0, 62.0, &[1.0], 0.3, 0.0);
        let t = tones(&x, SR);
        let (a, b) = (t.read(&t.frames_in(0.0, 2.0)), t.read(&t.frames_in(2.0, 4.0)));
        assert!(a.pcs[9] / a.pitched() > 0.9 && b.pcs[2] / b.pitched() > 0.9, "{:?} {:?}", a.pcs, b.pcs);
        assert_eq!(t.frames_in(0.0, 4.0).end, t.frames_in(4.0, 9.0).start);
        assert!(tones(&[], SR).read_all().total == 0.0);
        assert!(tones(&vec![0.0; 48000], SR).read_all().pitched() == 0.0);
    }

    #[test]
    fn a_wide_stereo_sound_still_has_a_mono_mix() {
        let l: Vec<f32> = (0..4800).map(|i| (i as f32 * 0.05).sin()).collect();
        let r: Vec<f32> = l.iter().map(|v| -v).collect();
        assert_eq!(mono_mix(&l, &r), l);
        assert_eq!(mono_mix(&l, &l), l);
    }
}
