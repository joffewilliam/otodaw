//! Shared helpers for the audit examples (audit_synth.rs, audit_sampler.rs) and the sound-quality
//! tests (tests/synth_quality.rs, tests/sampler_quality.rs), which include this file.
#![allow(dead_code)]

use engine::{Device, Event, ProcessCtx, Transport};
use instruments::fft::fft;

pub const BLOCK: usize = 256;

/// Renders `frames` frames; events are (frame, event) with offsets rewritten per block.
pub fn render(d: &mut dyn Device, sr: f64, frames: usize, events: &[(usize, Event)]) -> (Vec<f32>, Vec<f32>) {
    d.prepare(sr, BLOCK);
    let (mut l, mut r) = (vec![0f32; frames], vec![0f32; frames]);
    let z = vec![0f32; BLOCK];
    let (mut done, mut k) = (0, 0);
    while done < frames {
        let n = BLOCK.min(frames - done);
        let mut evs = vec![];
        while k < events.len() && events[k].0 < done + n {
            let off = (events[k].0 - done) as u32;
            evs.push(match events[k].1 {
                Event::NoteOn { key, velocity, channel, id, .. } => Event::NoteOn { offset: off, key, velocity, channel, id },
                Event::NoteOff { key, channel, id, velocity, .. } => Event::NoteOff { offset: off, key, channel, id, velocity },
                e => e,
            });
            k += 1;
        }
        let beat = done as f64 / sr * 2.0;
        let t = Transport { playing: true, frame: done as i64, sample_rate: sr, bpm: 120.0, beat, bar: (beat / 4.0) as i64, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
        d.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [&mut l[done..done + n], &mut r[done..done + n]], sidechain: None, events: &evs, automation: &[], transport: &t });
        done += n;
    }
    (l, r)
}

pub fn on(frame: usize, key: u8, id: u32) -> (usize, Event) {
    (frame, Event::NoteOn { offset: 0, key, velocity: 1.0, channel: 0, id })
}
pub fn off(frame: usize, key: u8, id: u32) -> (usize, Event) {
    (frame, Event::NoteOff { offset: 0, key, channel: 0, id, velocity: 0.0 })
}

fn bessel_i0(x: f64) -> f64 {
    let (mut sum, mut term) = (1.0, 1.0);
    let q = x * x / 4.0;
    for k in 1..400 {
        term *= q / (k * k) as f64;
        sum += term;
        if term < sum * 1e-18 {
            break;
        }
    }
    sum
}

/// Kaiser window, beta 20: side lobes under -150 dB, main lobe about +-6.5 bins.
pub fn window(n: usize) -> Vec<f64> {
    let beta = 20.0;
    let i0b = bessel_i0(beta);
    (0..n)
        .map(|i| {
            let t = 2.0 * i as f64 / (n - 1) as f64 - 1.0;
            bessel_i0(beta * (1.0 - t * t).max(0.0).sqrt()) / i0b
        })
        .collect()
}

/// Amplitude spectrum of `x` (power-of-two length): a sine of amplitude 1 reads 1.0 at its peak.
pub fn spectrum(x: &[f32]) -> Vec<f64> {
    let n = x.len();
    let w = window(n);
    let sum: f64 = w.iter().sum();
    let mut re: Vec<f64> = x.iter().zip(&w).map(|(&a, &b)| a as f64 * b).collect();
    let mut im = vec![0f64; n];
    fft(&mut re, &mut im);
    (0..n / 2).map(|i| 2.0 * (re[i] * re[i] + im[i] * im[i]).sqrt() / sum).collect()
}

pub fn db(a: f64) -> f64 {
    20.0 * a.max(1e-30).log10()
}

/// Peak bin near `b` (+-`span` bins), refined by a parabola through the log magnitudes.
pub fn refine(s: &[f64], b: f64, span: usize) -> (f64, f64) {
    let c = b.round() as isize;
    let lo = (c - span as isize).max(1) as usize;
    let hi = ((c + span as isize) as usize).min(s.len() - 2);
    let mut pk = lo;
    for i in lo..=hi {
        if s[i] > s[pk] {
            pk = i;
        }
    }
    let (a, m, c2) = (s[pk - 1].max(1e-300).ln(), s[pk].max(1e-300).ln(), s[pk + 1].max(1e-300).ln());
    let den = a - 2.0 * m + c2;
    let d = if den.abs() > 1e-12 { 0.5 * (a - c2) / den } else { 0.0 };
    (pk as f64 + d, s[pk])
}

#[derive(Clone, Copy, Debug)]
pub struct Worst {
    pub hz: f64,
    pub amp: f64,
}

pub struct Report {
    /// measured fundamental (Hz, amplitude)
    pub f0: f64,
    pub fund: f64,
    /// strongest component that is not a harmonic below Nyquist: anywhere, under 20 kHz, under 16 kHz
    pub all: Worst,
    pub b20: Worst,
    pub b16: Worst,
    /// median of the bins that are not harmonics
    pub floor: f64,
}

/// Strongest inharmonic component of a steady tone. `f0s`: nominal fundamentals (several for
/// unison); harmonics 1..=`kmax` of each below Nyquist are legitimate (kmax 0: all of them).
pub fn harmonic_report(x: &[f32], sr: f64, f0s: &[f64], kmax: usize) -> Report {
    let s = spectrum(x);
    let n = x.len();
    let hz = sr / n as f64;
    let mut ok = vec![false; s.len()];
    for b in ok.iter_mut().take(14) {
        *b = true;
    }
    let (mut f0m, mut fund) = (0.0, 0.0);
    for &f in f0s {
        let (b, a) = refine(&s, f / hz, 20);
        if a > fund {
            fund = a;
            f0m = b * hz;
        }
        let mut k = 1usize;
        while (k as f64) * b < s.len() as f64 + 20.0 && (kmax == 0 || k <= kmax) {
            let w = 12.0 + 0.03 * k as f64;
            let lo = ((k as f64 * b - w).floor().max(0.0)) as usize;
            let hi = ((k as f64 * b + w).ceil() as usize).min(s.len() - 1);
            for i in lo..=hi.max(lo).min(s.len() - 1) {
                if lo < s.len() {
                    ok[i] = true;
                }
            }
            k += 1;
        }
    }
    let mut all = Worst { hz: 0.0, amp: 0.0 };
    let (mut b20, mut b16) = (all, all);
    let mut rest = vec![];
    for i in 0..s.len() {
        if ok[i] {
            continue;
        }
        rest.push(s[i]);
        let f = i as f64 * hz;
        if s[i] > all.amp {
            all = Worst { hz: f, amp: s[i] };
        }
        if f < 20000.0 && s[i] > b20.amp {
            b20 = Worst { hz: f, amp: s[i] };
        }
        if f < 16000.0 && s[i] > b16.amp {
            b16 = Worst { hz: f, amp: s[i] };
        }
    }
    rest.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let floor = if rest.is_empty() { 0.0 } else { rest[rest.len() / 2] };
    Report { f0: f0m, fund, all, b20, b16, floor }
}

pub fn row(name: &str, r: &Report) {
    println!(
        "{name:<46} f0 {:>8.1} Hz {:>6.1} dBFS | worst any {:>7.1} dB @ {:>7.0} Hz | <20k {:>7.1} dB @ {:>7.0} | <16k {:>7.1} dB @ {:>7.0} | floor {:>6.1}",
        r.f0,
        db(r.fund),
        db(r.all.amp / r.fund),
        r.all.hz,
        db(r.b20.amp / r.fund),
        r.b20.hz,
        db(r.b16.amp / r.fund),
        r.b16.hz,
        db(r.floor / r.fund)
    );
}

/// The strongest `count` separate peaks of a spectrum as (Hz, amplitude).
pub fn peaks(x: &[f32], sr: f64, count: usize) -> Vec<(f64, f64)> {
    let s = spectrum(x);
    let hz = sr / x.len() as f64;
    let mut used = vec![false; s.len()];
    let mut out = vec![];
    for _ in 0..count {
        let mut pk = usize::MAX;
        for i in 14..s.len() - 1 {
            if !used[i] && (pk == usize::MAX || s[i] > s[pk]) {
                pk = i;
            }
        }
        if pk == usize::MAX {
            break;
        }
        out.push((pk as f64 * hz, s[pk]));
        for u in used.iter_mut().take((pk + 14).min(s.len())).skip(pk.saturating_sub(14)) {
            *u = true;
        }
    }
    out
}

pub struct Lattice {
    pub r: f64,
    pub fund: f64,
    /// strongest component off every legitimate class: anywhere, under 20 kHz
    pub off_all: Worst,
    pub off_20: Worst,
    pub off_16: Worst,
    /// strongest component on the DC class (k = 0) away from DC, and on a harmonic's class
    /// farther than `mlim(k)` modulation steps from that harmonic
    pub far_dc: Worst,
    pub far_harm: Worst,
    pub collide: Vec<usize>,
}

/// For a tone modulated by an LFO whose period is exactly `period` frames: every legitimate
/// component sits at k * f + m / period (k = harmonic below Nyquist, m any whole number), which
/// is bin class (k * r) mod M with M = N / period. Components folded from above Nyquist sit on
/// class (-k * r) mod M, so they can be told apart. `mlim(k)`: sidebands farther than this many
/// LFO steps from harmonic k are not expected from smooth modulation.
pub fn lattice_report(x: &[f32], sr: f64, f0: f64, period: usize, mlim: &dyn Fn(usize) -> f64) -> Lattice {
    let n = x.len();
    assert!(n % period == 0);
    let m = (n / period) as f64;
    let s = spectrum(x);
    let hz = sr / n as f64;
    // the strongest line near the nominal fundamental (carrier or a sideband: same class)
    let (bp, fund) = refine(&s, f0 / hz, (3.0 * m) as usize);
    let r = bp.rem_euclid(m);
    // the carrier bin: the class member nearest the nominal fundamental
    let b1 = bp + ((f0 / hz - bp) / m).round() * m;
    let kmax = ((sr / 2.0) / f0).floor() as usize;
    let w = 9.0;
    let dist = |c: f64, t: f64| {
        let d = (c - t).rem_euclid(m);
        d.min(m - d)
    };
    let mut collide = vec![];
    for kk in kmax + 1..kmax + 40 {
        let c = (-(kk as f64) * r).rem_euclid(m);
        if (0..=kmax).any(|k| dist(c, (k as f64 * r).rem_euclid(m)) <= 2.0 * w) {
            collide.push(kk);
        }
    }
    let z = Worst { hz: 0.0, amp: 0.0 };
    let (mut off_all, mut off_20, mut far_dc, mut far_harm) = (z, z, z, z);
    let mut off_16 = z;
    for i in 14..s.len() {
        let c = (i as f64).rem_euclid(m);
        let f = i as f64 * hz;
        let mut legit = None;
        for k in 0..=kmax {
            // wider for high harmonics: the class estimate error grows with k
            if dist(c, (k as f64 * r).rem_euclid(m)) <= w + 0.02 * k as f64 {
                legit = Some(k);
                break;
            }
        }
        match legit {
            None => {
                if s[i] > off_all.amp {
                    off_all = Worst { hz: f, amp: s[i] };
                }
                if f < 20000.0 && s[i] > off_20.amp {
                    off_20 = Worst { hz: f, amp: s[i] };
                }
                if f < 16000.0 && s[i] > off_16.amp {
                    off_16 = Worst { hz: f, amp: s[i] };
                }
            }
            Some(0) => {
                if f < 20000.0 && (i as f64 / m) > mlim(0) && s[i] > far_dc.amp {
                    far_dc = Worst { hz: f, amp: s[i] };
                }
            }
            Some(k) => {
                let steps = ((i as f64 - k as f64 * b1) / m).abs();
                if f < 20000.0 && steps > mlim(k) && s[i] > far_harm.amp {
                    far_harm = Worst { hz: f, amp: s[i] };
                }
            }
        }
    }
    Lattice { r, fund, off_all, off_20, off_16, far_dc, far_harm, collide }
}

pub fn lattice_row(name: &str, l: &Lattice) {
    println!(
        "{name:<46} class {:>6.1} | off-lattice any {:>7.1} dB @ {:>7.0} Hz | <20k {:>7.1} dB @ {:>7.0} | <16k {:>7.1} dB @ {:>7.0} | <20k far on DC class {:>7.1} dB @ {:>7.0} | <20k far on harmonic class {:>7.1} dB @ {:>7.0} | folds hidden {:?}",
        l.r,
        db(l.off_all.amp / l.fund),
        l.off_all.hz,
        db(l.off_20.amp / l.fund),
        l.off_20.hz,
        db(l.off_16.amp / l.fund),
        l.off_16.hz,
        db(l.far_dc.amp / l.fund),
        l.far_dc.hz,
        db(l.far_harm.amp / l.fund),
        l.far_harm.hz,
        &l.collide[..l.collide.len().min(6)]
    );
}
