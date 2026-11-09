//! Helpers for the effect tests and the example programs: run a device over a buffer in blocks,
//! make test signals, and measure levels, tones, tails and true peaks.

use engine::device::{Device, Event, ParamLane, ProcessCtx};
use engine::time::Transport;

pub struct Run<'a> {
    pub block: usize,
    pub sidechain: Option<&'a [Vec<f32>; 2]>,
    /// (frame, param id, value) set values, applied at their frames.
    pub sets: &'a [(usize, u32, f64)],
    /// Automation: (param id, one value per frame).
    pub lanes: &'a [(u32, Vec<f32>)],
    pub bpm: f64,
}

impl Default for Run<'_> {
    fn default() -> Self {
        Run { block: 256, sidechain: None, sets: &[], lanes: &[], bpm: 120.0 }
    }
}

pub fn transport(sr: f64, bpm: f64) -> Transport {
    Transport { playing: true, frame: 0, sample_rate: sr, bpm, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() }
}

/// Run `dev` (already prepared) over the stereo input and return the output, same length.
pub fn run_with(dev: &mut dyn Device, x: &[Vec<f32>; 2], sr: f64, o: &Run) -> [Vec<f32>; 2] {
    let n = x[0].len();
    let mut out = [vec![0f32; n], vec![0f32; n]];
    let mut t = transport(sr, o.bpm);
    let map = engine::time::TempoMap::constant(sr, o.bpm);
    let mut pos = 0;
    while pos < n {
        let m = o.block.min(n - pos);
        // the song position moves with the blocks, as in the engine
        map.transport_at(pos as i64, true, &mut t);
        let ev: Vec<Event> = o
            .sets
            .iter()
            .filter(|s| s.0 >= pos && s.0 < pos + m)
            .map(|s| Event::Param { offset: (s.0 - pos) as u32, id: s.1, value: s.2 })
            .collect();
        let lanes: Vec<ParamLane> = o.lanes.iter().map(|(id, v)| ParamLane { id: *id, values: &v[pos..pos + m] }).collect();
        let (ol, or) = out.split_at_mut(1);
        let sc = o.sidechain.map(|s| [&s[0][pos..pos + m], &s[1][pos..pos + m]]);
        dev.process(ProcessCtx {
            frames: m,
            input: [&x[0][pos..pos + m], &x[1][pos..pos + m]],
            output: [&mut ol[0][pos..pos + m], &mut or[0][pos..pos + m]],
            sidechain: sc,
            events: &ev,
            automation: &lanes,
            transport: &t,
        });
        pos += m;
    }
    out
}

pub fn run(dev: &mut dyn Device, x: &[Vec<f32>; 2], sr: f64) -> [Vec<f32>; 2] {
    run_with(dev, x, sr, &Run::default())
}

/// Prepare for `sr` and run.
pub fn prep_run(dev: &mut dyn Device, x: &[Vec<f32>; 2], sr: f64) -> [Vec<f32>; 2] {
    dev.prepare(sr, 4096);
    run(dev, x, sr)
}

pub fn sine(hz: f64, amp: f32, sr: f64, n: usize) -> [Vec<f32>; 2] {
    let v: Vec<f32> = (0..n).map(|i| (amp as f64 * (2.0 * std::f64::consts::PI * hz * i as f64 / sr).sin()) as f32).collect();
    [v.clone(), v]
}

pub fn silence(n: usize) -> [Vec<f32>; 2] {
    [vec![0.0; n], vec![0.0; n]]
}

/// White noise, uniform, peak `amp`, different in the two channels.
pub fn noise(amp: f32, seed: u32, n: usize) -> [Vec<f32>; 2] {
    let mut r = crate::common::Rng::new(seed);
    let a: Vec<f32> = (0..n).map(|_| r.next_f32() * amp).collect();
    let b: Vec<f32> = (0..n).map(|_| r.next_f32() * amp).collect();
    [a, b]
}

pub fn impulse(n: usize, at: usize, amp: f32) -> [Vec<f32>; 2] {
    let mut x = silence(n);
    x[0][at] = amp;
    x[1][at] = amp;
    x
}

pub fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / x.len() as f64).sqrt()
}

pub fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

pub fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0f32, |m, &v| m.max(v.abs()))
}

/// Amplitude of the component at `hz` in x (single-bin DFT over the whole slice).
pub fn tone_amp(x: &[f32], hz: f64, sr: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    let w = 2.0 * std::f64::consts::PI * hz / sr;
    for (i, &v) in x.iter().enumerate() {
        re += v as f64 * (w * i as f64).cos();
        im += v as f64 * (w * i as f64).sin();
    }
    2.0 * (re * re + im * im).sqrt() / x.len() as f64
}

/// THD+N in dB of a steady sine at `hz`: everything but the fitted fundamental, re the fundamental.
pub fn thd_n_db(x: &[f32], hz: f64, sr: f64) -> f64 {
    let n = x.len();
    let w = 2.0 * std::f64::consts::PI * hz / sr;
    let (mut sc, mut ss, mut dc) = (0.0, 0.0, 0.0);
    for (i, &v) in x.iter().enumerate() {
        sc += v as f64 * (w * i as f64).cos();
        ss += v as f64 * (w * i as f64).sin();
        dc += v as f64;
    }
    let (a, b, c) = (2.0 * sc / n as f64, 2.0 * ss / n as f64, dc / n as f64);
    let mut res = 0.0;
    let mut fund = 0.0;
    for (i, &v) in x.iter().enumerate() {
        let f = a * (w * i as f64).cos() + b * (w * i as f64).sin();
        fund += f * f;
        let r = v as f64 - f - c;
        res += r * r;
    }
    10.0 * (res.max(1e-30) / fund.max(1e-30)).log10()
}

/// True peak (linear) of a stereo buffer, 8x oversampled with a 48-tap windowed sinc.
pub fn true_peak(x: &[Vec<f32>; 2]) -> f32 {
    let n = x[0].len();
    let mut lr = Vec::with_capacity(2 * n);
    for i in 0..n {
        lr.push(x[0][i]);
        lr.push(x[1][i]);
    }
    engine::limiter::true_peak(&lr, 8, 48)
}

/// True peak (linear) over the frames `from..to` only, reading the signal on both sides of that
/// range. `true_peak` treats the ends of a buffer as silence, so a signal cut off in mid-cycle
/// rings in its meter; this one does not.
pub fn true_peak_between(x: &[Vec<f32>; 2], from: usize, to: usize) -> f32 {
    let taps = 48usize;
    let back = taps / 2 - 1;
    let h = engine::limiter::interp_taps(8, taps);
    let mut p = 0f64;
    for ch in x.iter() {
        for c in from..to {
            p = p.max(ch[c].abs() as f64);
            for ph in &h {
                let acc: f64 = ph.iter().enumerate().map(|(j, v)| v * ch[c + j - back] as f64).sum();
                p = p.max(acc.abs());
            }
        }
    }
    p as f32
}

pub fn all_finite(x: &[Vec<f32>; 2]) -> bool {
    x[0].iter().chain(x[1].iter()).all(|v| v.is_finite())
}

/// Largest absolute difference between neighbouring samples.
pub fn max_step(x: &[f32]) -> f32 {
    x.windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()))
}
