//! `pitchfix`: a monophonic pitch corrector. It finds the pitch of the mono sum, pulls it to the
//! nearest allowed note of a scale, and shifts the sound with pitch-synchronous overlap-add, which
//! leaves the formants about where they were.
//!
//! Pitch detection is YIN on a decimated copy of the input, refined on the full-rate signal, every
//! 5 ms or so. The range is 65 Hz to 1600 Hz. A window whose level is under -90 dBFS, or with no
//! clear period, counts as unvoiced.
//!
//! `root` and `scale` choose the notes; `scale=custom` uses the twelve `note_*` switches. `speed`
//! is the time constant of the pull in ms (0 is instant, the pull has no glide at all). `strength`
//! scales the correction (0 leaves the pitch alone).
//!
//! The shifter works on grains two periods long (a Hann window centred on an analysis position in
//! the input), written into an output buffer every `period / ratio` frames and divided by the sum
//! of the windows, so the level does not change with the shift. Analysis positions are one period
//! apart, so the grains stay in phase with the waveform and the spectral envelope stays where the
//! input had it. While the input is unvoiced the shift is zero and a grain copies its place in the
//! input exactly, so noise and silence pass unchanged at the reported latency.
//!
//! The latency is fixed for a sample rate: 2.5 of the longest period plus a small margin, which
//! comes to about 39 ms. It never changes with the settings.

use crate::biquad::{butter_q, rbj, Coef, Kind, State};
use crate::common::{flush, Bank, Core, Fx, PDef};
use engine::device::{ProcessCtx, Tail};
use std::f64::consts::PI;

const ROOT: usize = 0;
const SCALE: usize = 1;
const SPEED: usize = 2;
const STRENGTH: usize = 3;
const NOTE_0: usize = 4;

const MAJOR: usize = 0;
const MINOR: usize = 1;
const CUSTOM: usize = 3;

/// The twelve note switches, from C.
const NOTE_NAMES: [&str; 12] = ["note_c", "note_cs", "note_d", "note_ds", "note_e", "note_f", "note_fs", "note_g", "note_gs", "note_a", "note_as", "note_b"];

static DEFS: [PDef; 16] = [
    PDef::new("root", "choice", 0.0, 11.0, 0.0).stepped(12),
    // 0 major, 1 minor, 2 chromatic, 3 custom
    PDef::new("scale", "choice", 0.0, 3.0, 2.0).stepped(4),
    PDef::new("speed", "ms", 0.0, 500.0, 30.0),
    PDef::new("strength", "frac", 0.0, 1.0, 1.0),
    PDef::new(NOTE_NAMES[0], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[1], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[2], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[3], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[4], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[5], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[6], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[7], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[8], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[9], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[10], "", 0.0, 1.0, 1.0).stepped(2),
    PDef::new(NOTE_NAMES[11], "", 0.0, 1.0, 1.0).stepped(2),
];

/// The notes of a scale as bits from the root.
const MAJOR_BITS: u16 = 0b1010_1011_0101;
const MINOR_BITS: u16 = 0b0101_1010_1101;

const MIN_HZ: f64 = 65.0;
const MAX_HZ: f64 = 1600.0;
/// The decimated rate the first search runs at, roughly.
const DECIMATED_HZ: f64 = 12000.0;
/// A difference function dip under this is a pitch.
const THRESHOLD: f32 = 0.15;
/// Failing that, the deepest dip counts if it is under this.
const WEAK_THRESHOLD: f32 = 0.3;
/// Windows of no pitch before the voice counts as gone.
const HOLD_HOPS: u32 = 3;
/// A note keeps its pull while it is within this many semitones of being the nearest.
const HYSTERESIS: f64 = 0.1;
/// Frames between pitch checks, in decimated frames (about 5 ms at the decimated rate).
const HOP_DECIMATED: usize = 64;
/// The largest shift, semitones.
const MAX_SHIFT: f32 = 12.0;

/// A 4th-order Butterworth low-pass for the decimator.
#[derive(Clone, Copy, Default)]
struct Lp4 {
    a: State,
    b: State,
}

pub struct PitchFixCore {
    sr: f64,
    /// The longest period and the longest grain half length, frames.
    hmax: usize,
    /// The latency, frames.
    lat: usize,
    decimate: usize,
    hop: usize,
    tau_max: usize,
    tau_min: usize,
    /// The grain length while unvoiced: a third of the longest period.
    unvoiced: f64,
    // input history, absolute frame number & mask
    input: [Vec<f32>; 2],
    mono: Vec<f32>,
    mask: usize,
    // output
    ola: [Vec<f32>; 2],
    norm: Vec<f32>,
    ola_mask: usize,
    // decimator
    lp_coef: [Coef; 2],
    lp: Lp4,
    dec_ring: Vec<f32>,
    dec_mask: usize,
    dec_w: usize,
    dec_count: usize,
    since_hop: usize,
    // analysis scratch
    win: Vec<f32>,
    diff: Vec<f32>,
    // pitch state
    t: i64,
    mark: f64,
    a_prev: f64,
    has_prev: bool,
    voiced: bool,
    hold: u32,
    period: f64,
    raw: f32,
    shift: f32,
    speed_c: f32,
    allowed: u16,
    target: Option<i32>,
}

impl PitchFixCore {
    fn notes(&mut self, bank: &Bank) {
        let root = bank.get(ROOT).round() as u32 % 12;
        let scale = bank.get(SCALE).round() as usize;
        let turn = |bits: u16| (((bits as u32) << root | (bits as u32) >> (12 - root)) & 0x0fff) as u16;
        self.allowed = match scale {
            MAJOR => turn(MAJOR_BITS),
            MINOR => turn(MINOR_BITS),
            CUSTOM => {
                let mut m = 0u16;
                for k in 0..12 {
                    if bank.get(NOTE_0 + k) >= 0.5 {
                        m |= 1 << k;
                    }
                }
                m
            }
            _ => 0x0fff,
        };
    }

    /// The pitch class bit of a MIDI note is allowed.
    fn is_allowed(&self, m: i32) -> bool {
        self.allowed & (1 << m.rem_euclid(12)) != 0
    }

    /// The nearest allowed note to `note` (fractional MIDI), with hysteresis against the last
    /// target. None when no note is allowed.
    fn nearest(&self, note: f64) -> Option<i32> {
        if self.allowed == 0 {
            return None;
        }
        let c = note.round() as i32;
        let mut best = None;
        let mut best_d = f64::MAX;
        for d in 0..=6 {
            for m in [c - d, c + d] {
                let dist = (note - m as f64).abs();
                if self.is_allowed(m) && dist < best_d - 1e-9 {
                    best = Some(m);
                    best_d = dist;
                }
            }
            if best.is_some() && d as f64 > best_d + 1.0 {
                break;
            }
        }
        if let (Some(t), Some(_)) = (self.target, best) {
            if self.is_allowed(t) && (note - t as f64).abs() <= best_d + HYSTERESIS {
                return Some(t);
            }
        }
        best
    }

    /// YIN over the newest two periods' worth of decimated frames. Returns the period in full-rate
    /// frames, refined on the full-rate signal.
    fn detect(&mut self) -> Option<f64> {
        let w = self.tau_max;
        let total = 2 * w;
        // oldest first
        let end = self.dec_w;
        for j in 0..total {
            self.win[j] = self.dec_ring[(end.wrapping_sub(total - 1 - j)) & self.dec_mask];
        }
        let energy: f32 = self.win[..total].iter().map(|v| v * v).sum::<f32>() / total as f32;
        if energy < 1e-9 {
            return None;
        }
        self.diff[0] = 1.0;
        let mut cum = 0f32;
        for tau in 1..w {
            let mut d = 0f32;
            for j in 0..w {
                let e = self.win[j] - self.win[j + tau];
                d += e * e;
            }
            cum += d;
            self.diff[tau] = if cum > 0.0 { d * tau as f32 / cum } else { 1.0 };
        }
        // first dip under the threshold, walked to its bottom
        let mut pick: Option<usize> = None;
        let mut tau = self.tau_min;
        while tau + 1 < w {
            if self.diff[tau] < THRESHOLD {
                while tau + 1 < w && self.diff[tau + 1] < self.diff[tau] {
                    tau += 1;
                }
                pick = Some(tau);
                break;
            }
            tau += 1;
        }
        let tau = match pick {
            Some(t) => t,
            None => {
                let mut best = self.tau_min;
                for t in self.tau_min..w {
                    if self.diff[t] < self.diff[best] {
                        best = t;
                    }
                }
                if self.diff[best] < WEAK_THRESHOLD {
                    best
                } else {
                    return None;
                }
            }
        };
        Some(self.refine(tau))
    }

    /// The period around `tau` decimated frames, on the full-rate signal, to a fraction of a frame.
    fn refine(&self, tau: usize) -> f64 {
        let d = self.decimate as i64;
        let centre = (tau * self.decimate) as i64;
        let lo = (centre - d).max(2);
        let hi = (centre + d).min(self.hmax as i64 - 1).max(lo + 2);
        let w = (2 * centre).min(2 * self.hmax as i64);
        let t = self.t;
        let m = &self.mono;
        let mask = self.mask as i64;
        let get = |i: i64| m[(i & mask) as usize];
        let mut best = lo;
        let mut best_v = f32::MAX;
        let mut vals = [0f32; 32];
        let span = ((hi - lo + 1) as usize).min(vals.len());
        for (k, v) in vals[..span].iter_mut().enumerate() {
            let lag = lo + k as i64;
            let mut s = 0f32;
            for j in 0..w {
                let e = get(t - j) - get(t - j - lag);
                s += e * e;
            }
            *v = s;
            if s < best_v {
                best_v = s;
                best = lag;
            }
        }
        let k = (best - lo) as usize;
        let mut frac = 0.0f64;
        if k > 0 && k + 1 < span {
            let (a, b, c) = (vals[k - 1] as f64, vals[k] as f64, vals[k + 1] as f64);
            let den = a - 2.0 * b + c;
            if den > 1e-30 {
                frac = (0.5 * (a - c) / den).clamp(-1.0, 1.0);
            }
        }
        (best as f64 + frac).clamp(2.0, self.hmax as f64)
    }

    fn on_detect(&mut self, found: Option<f64>) {
        match found {
            Some(p) => {
                self.voiced = true;
                self.hold = HOLD_HOPS;
                self.period = p;
                let note = 69.0 + 12.0 * (self.sr / (p * 440.0)).log2();
                let target = self.nearest(note);
                self.target = target;
                self.raw = target.map_or(0.0, |t| (t as f64 - note) as f32);
            }
            None => {
                if self.hold > 0 {
                    self.hold -= 1;
                } else {
                    self.voiced = false;
                    self.target = None;
                    self.raw = 0.0;
                }
            }
        }
    }

    /// Mix one grain, whose centre is output frame `mark`, from input position `a`.
    fn grain(&mut self, mark: f64, a: f64, h: f64, now: i64) {
        let first = (mark - h).ceil() as i64;
        let last = (mark + h).floor() as i64;
        for n in first.max(now)..=last {
            let u = n as f64 - mark;
            let w = (0.5 * (1.0 + (PI * u / h).cos())) as f32;
            let pos = a + u;
            let idx = (n as usize) & self.ola_mask;
            self.ola[0][idx] += w * read(&self.input[0], self.mask, pos);
            self.ola[1][idx] += w * read(&self.input[1], self.mask, pos);
            self.norm[idx] += w;
        }
    }

    fn schedule(&mut self) {
        let t = self.t;
        let hmax = self.hmax as f64;
        while self.mark <= t as f64 + hmax {
            let voiced = self.voiced;
            let (p_in, shift) = if voiced { (self.period, self.shift.clamp(-MAX_SHIFT, MAX_SHIFT)) } else { (self.unvoiced, 0.0) };
            let ratio = 2f64.powf(shift as f64 / 12.0);
            // a grain can be no longer than the buffer allows, so the shift may not spread the marks wider
            let p_out = (p_in / ratio).clamp(2.0, hmax);
            let h = p_in.max(p_out).min(hmax);
            let target = self.mark - self.lat as f64;
            let a = if voiced && self.has_prev {
                let k = ((target - self.a_prev) / p_in).round();
                self.a_prev + k * p_in
            } else {
                target
            };
            self.a_prev = a;
            self.has_prev = voiced;
            let mark = self.mark;
            self.grain(mark, a, h, t);
            self.mark += p_out;
        }
    }
}

/// Catmull-Rom interpolation of a ring of samples at absolute position `pos`.
#[inline(always)]
fn read(b: &[f32], mask: usize, pos: f64) -> f32 {
    let i = pos.floor();
    let f = (pos - i) as f32;
    let i = i as i64;
    let at = |k: i64| b[((i + k) as usize) & mask];
    let (y0, y1, y2, y3) = (at(-1), at(0), at(1), at(2));
    if f == 0.0 {
        return y1;
    }
    let c1 = 0.5 * (y2 - y0);
    let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
    let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
    ((c3 * f + c2) * f + c1) * f + y1
}

impl Core for PitchFixCore {
    const NAME: &'static str = "Pitch Fix";
    const TAG: [u8; 4] = *b"DPFX";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        PitchFixCore {
            sr: 48000.0,
            hmax: 0,
            lat: 0,
            decimate: 4,
            hop: HOP_DECIMATED,
            tau_max: 0,
            tau_min: 0,
            unvoiced: 256.0,
            input: [Vec::new(), Vec::new()],
            mono: Vec::new(),
            mask: 0,
            ola: [Vec::new(), Vec::new()],
            norm: Vec::new(),
            ola_mask: 0,
            lp_coef: [Coef::THRU; 2],
            lp: Lp4::default(),
            dec_ring: Vec::new(),
            dec_mask: 0,
            dec_w: 0,
            dec_count: 0,
            since_hop: 0,
            win: Vec::new(),
            diff: Vec::new(),
            t: 0,
            mark: 0.0,
            a_prev: 0.0,
            has_prev: false,
            voiced: false,
            hold: 0,
            period: 256.0,
            raw: 0.0,
            shift: 0.0,
            speed_c: 1.0,
            allowed: 0x0fff,
            target: None,
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        self.hmax = (sr / MIN_HZ).ceil() as usize;
        self.lat = self.hmax * 5 / 2 + 16;
        self.decimate = (sr / DECIMATED_HZ).round().max(1.0) as usize;
        let dsr = sr / self.decimate as f64;
        self.tau_max = (dsr / MIN_HZ).ceil() as usize;
        self.tau_min = (dsr / MAX_HZ).floor().max(2.0) as usize;
        self.unvoiced = (self.hmax / 3).max(4) as f64;
        // the input history reaches back one latency plus a detection window
        let n = (self.lat + 3 * self.hmax + 64).next_power_of_two();
        self.input = [vec![0.0; n], vec![0.0; n]];
        self.mono = vec![0.0; n];
        self.mask = n - 1;
        let m = (3 * self.hmax + 64).next_power_of_two();
        self.ola = [vec![0.0; m], vec![0.0; m]];
        self.norm = vec![0.0; m];
        self.ola_mask = m - 1;
        let d = (2 * self.tau_max + 4).next_power_of_two();
        self.dec_ring = vec![0.0; d];
        self.dec_mask = d - 1;
        self.win = vec![0.0; 2 * self.tau_max + 1];
        self.diff = vec![0.0; self.tau_max + 1];
        let fc = (dsr * 0.4).min(sr * 0.45);
        self.lp_coef = [rbj(Kind::LowPass, fc, 0.0, butter_q(2, 0), sr), rbj(Kind::LowPass, fc, 0.0, butter_q(2, 1), sr)];
        self.hop = ((HOP_DECIMATED as f64 * dsr / 12000.0).round() as usize).max(8);
    }
    fn latency(&self, _bank: &Bank) -> u32 {
        self.lat as u32
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames((self.lat + 2 * self.hmax) as u64)
    }
    fn reset(&mut self) {
        for v in self.input.iter_mut().chain(self.ola.iter_mut()) {
            v.iter_mut().for_each(|x| *x = 0.0);
        }
        self.mono.iter_mut().for_each(|x| *x = 0.0);
        self.norm.iter_mut().for_each(|x| *x = 0.0);
        self.lp = Lp4::default();
        self.dec_ring.iter_mut().for_each(|x| *x = 0.0);
        self.dec_w = 0;
        self.dec_count = 0;
        self.since_hop = 0;
        self.t = 0;
        self.mark = 0.0;
        self.a_prev = 0.0;
        self.has_prev = false;
        self.voiced = false;
        self.hold = 0;
        self.period = self.unvoiced;
        self.raw = 0.0;
        self.shift = 0.0;
        self.target = None;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                if bank.is_dirty(SPEED) {
                    let ms = bank.get(SPEED);
                    self.speed_c = if ms <= 0.0 { 1.0 } else { (1.0 - (-1.0 / (self.sr * ms as f64 * 0.001)).exp()) as f32 };
                }
                self.notes(bank);
                bank.clean();
            }
            let (xl, xr) = (il[i], ir[i]);
            let t = self.t;
            let w = (t as usize) & self.mask;
            self.input[0][w] = xl;
            self.input[1][w] = xr;
            let mono = 0.5 * (xl + xr);
            self.mono[w] = mono;

            // the decimated copy, and a pitch check every hop
            let y = self.lp.a.run(&self.lp_coef[0], mono as f64);
            let y = self.lp.b.run(&self.lp_coef[1], y);
            self.dec_count += 1;
            if self.dec_count == self.decimate {
                self.dec_count = 0;
                self.dec_w = self.dec_w.wrapping_add(1);
                self.dec_ring[self.dec_w & self.dec_mask] = y as f32;
                self.since_hop += 1;
                if self.since_hop == self.hop {
                    self.since_hop = 0;
                    let found = self.detect();
                    self.on_detect(found);
                }
            }

            // the pull: towards the nearest note at the retune speed, none while unvoiced
            let want = self.raw * bank.get(STRENGTH);
            if self.voiced {
                self.shift += (want - self.shift) * self.speed_c;
            } else {
                self.shift = 0.0;
            }

            self.schedule();

            let idx = (t as usize) & self.ola_mask;
            let w = self.norm[idx];
            let (a, b) = if w > 1e-5 {
                (self.ola[0][idx] / w, self.ola[1][idx] / w)
            } else {
                (0.0, 0.0)
            };
            self.ola[0][idx] = 0.0;
            self.ola[1][idx] = 0.0;
            self.norm[idx] = 0.0;
            ol[i] = flush(a);
            or[i] = flush(b);
            self.t = t + 1;
        }
    }
}

pub type PitchFixFx = Fx<PitchFixCore>;
