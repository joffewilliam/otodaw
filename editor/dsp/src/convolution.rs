//! Convolution reverb: the signal convolved with an impulse response (IR), live, with no latency.
//!
//! The IR is cut into partitions of `PART` (512) frames. The first partition is convolved
//! directly, frame by frame, so the output at frame n already holds the input at frame n and the
//! device adds no latency. The others are convolved in the frequency domain (uniform partitioned
//! overlap-save, a 1024-point FFT per block per channel): the spectra of the last input blocks are
//! kept, multiplied by the spectra of partitions 1, 2, ... and added, and the inverse FFT gives the
//! contribution to the next block. Everything is sized in `prepare`; `process` does not allocate.
//! The result does not depend on how the engine splits the audio into blocks.
//!
//! The left input goes through the IR's left channel and the right input through its right channel
//! (a mono IR is used for both). Every IR is level-matched when it is loaded: scaled so white noise
//! comes out at the level it went in (the energy of the IR is 1).
//!
//! IRs: five made by code (`ir` = room, chamber, hall, cathedral, plate: noise with an
//! exponential decay and a low-pass that closes as it decays; nothing is recorded), or one set
//! with `Fx::core_mut().set_ir` (the song's `sample=<name>`), which then replaces `ir`. An IR longer
//! than 10 s is cut at 10 s with a 50 ms fade. `wet` is a cross-fade. `predelay` delays the signal
//! into the IR. A change of `ir` takes effect at the next block start and cross-fades over that
//! block (`PART` frames, 10.7 ms at 48 kHz) from the sound through the old IR to the sound through
//! the new one, both from the same past input, so it does not click.
//!
//! FFT: the `rustfft` crate (MIT or Apache-2.0).

use crate::common::{flush, Bank, Core, Fx, PDef, Ring, Rng};
use engine::device::{ProcessCtx, Tail};
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

pub const IR: usize = 0;
pub const WET: usize = 1;
pub const PREDELAY: usize = 2;

pub const IR_NAMES: [&str; 5] = ["room", "chamber", "hall", "cathedral", "plate"];

static DEFS: [PDef; 3] = [
    PDef::new("ir", "choice", 0.0, 4.0, 2.0).stepped(5),
    PDef::new("wet", "frac", 0.0, 1.0, 0.3),
    PDef::new("predelay", "ms", 0.0, 200.0, 0.0).smooth(50.0),
];

/// Frames per partition; the FFT has twice as many points.
pub const PART: usize = 512;
const N: usize = 2 * PART;
const BINS: usize = PART + 1;
/// The longest IR, seconds.
pub const MAX_IR_SECONDS: f64 = 10.0;

/// An impulse response as audio: two channels (equal for a mono IR) at `rate`.
#[derive(Clone, Debug)]
pub struct Ir {
    pub left: Vec<f32>,
    pub right: Vec<f32>,
    pub rate: f64,
}

/// The settings of one made IR: reverb time (60 dB), seconds before the first sound, low-pass
/// start and end in Hz, early reflections (count, window in seconds), and the seed.
struct Recipe {
    rt60: f64,
    delay: f64,
    bright: f64,
    dark: f64,
    early: (usize, f64),
    seed: u32,
}

const RECIPES: [Recipe; 5] = [
    Recipe { rt60: 0.35, delay: 0.001, bright: 9000.0, dark: 2500.0, early: (12, 0.02), seed: 11 },
    Recipe { rt60: 0.8, delay: 0.004, bright: 8000.0, dark: 2000.0, early: (18, 0.04), seed: 23 },
    Recipe { rt60: 1.8, delay: 0.012, bright: 7000.0, dark: 1500.0, early: (24, 0.07), seed: 37 },
    Recipe { rt60: 3.5, delay: 0.025, bright: 5500.0, dark: 900.0, early: (30, 0.12), seed: 51 },
    Recipe { rt60: 1.4, delay: 0.0, bright: 16000.0, dark: 5000.0, early: (0, 0.0), seed: 67 },
];

/// The made IR number `k` at `sr`.
pub fn made_ir(k: usize, sr: f64) -> Ir {
    let r = &RECIPES[k.min(4)];
    let n = ((r.rt60 * 1.15 + r.delay) * sr) as usize;
    let first = (r.delay * sr) as usize;
    let mut out = [vec![0f32; n], vec![0f32; n]];
    for (ch, o) in out.iter_mut().enumerate() {
        let mut rng = Rng::new(r.seed * 2 + ch as u32 * 7919);
        let mut lp = 0f64;
        let mut dc = 0f64;
        for i in first..n {
            let t = (i - first) as f64 / sr;
            // amplitude: 60 dB down at rt60
            let env = 10f64.powf(-3.0 * t / r.rt60);
            // the low-pass closes from `bright` to `dark` over the decay (exponentially)
            let fc = r.bright * (r.dark / r.bright).powf((t / r.rt60).min(1.0));
            let a = 1.0 - (-2.0 * std::f64::consts::PI * fc / sr).exp();
            lp += (rng.next_f32() as f64 - lp) * a;
            // keep out what is below about 30 Hz
            dc += (lp - dc) * (2.0 * std::f64::consts::PI * 30.0 / sr);
            // a short rise so the start is not a click
            let rise = (t / 0.002).min(1.0);
            o[i] = ((lp - dc) * env * rise) as f32;
        }
        // early reflections: sparse spikes in the window, losing level the later they are
        let mut e = Rng::new(r.seed * 5 + 3 + ch as u32 * 104729);
        for _ in 0..r.early.0 {
            let pos = first + (((e.next_f32() as f64 + 1.0) * 0.5) * r.early.1 * sr) as usize;
            let g = e.next_f32() as f64;
            if pos < n {
                o[pos] += (g * 0.6 / (1.0 + 20.0 * (pos - first) as f64 / sr)) as f32;
            }
        }
        // fade the last 5% so the end does not step
        let f = n / 20;
        for j in 0..f {
            o[n - 1 - j] *= j as f32 / f as f32;
        }
    }
    let [left, right] = out;
    Ir { left, right, rate: sr }
}

/// The IR at `sr`: resampled with linear interpolation when the rate differs, cut at 10 s with a
/// 50 ms fade, and level-matched. Non-finite values become 0.
fn prepared(ir: &Ir, sr: f64) -> [Vec<f32>; 2] {
    let conv = |x: &[f32]| -> Vec<f32> {
        let clean = |v: f32| if v.is_finite() { v } else { 0.0 };
        let mut v: Vec<f32> = if (ir.rate - sr).abs() < 0.5 || ir.rate <= 0.0 {
            x.iter().map(|&a| clean(a)).collect()
        } else {
            let m = (x.len() as f64 * sr / ir.rate) as usize;
            (0..m)
                .map(|i| {
                    let p = i as f64 * ir.rate / sr;
                    let k = p as usize;
                    let f = (p - k as f64) as f32;
                    let a = clean(x[k.min(x.len() - 1)]);
                    let b = clean(x[(k + 1).min(x.len() - 1)]);
                    a + (b - a) * f
                })
                .collect()
        };
        let max = (MAX_IR_SECONDS * sr) as usize;
        if v.len() > max {
            v.truncate(max);
            let f = (0.05 * sr) as usize;
            for j in 0..f {
                v[max - 1 - j] *= j as f32 / f as f32;
            }
        }
        v
    };
    let mut l = conv(&ir.left);
    let mut r = if ir.right.is_empty() { l.clone() } else { conv(&ir.right) };
    if l.is_empty() {
        l = vec![0.0];
    }
    if r.is_empty() {
        r = vec![0.0];
    }
    // one scale for both channels keeps the balance of a stereo IR
    let e: f64 = l.iter().chain(r.iter()).map(|&v| (v as f64) * (v as f64)).sum::<f64>() * 0.5;
    if e > 1e-24 {
        let g = (1.0 / e.sqrt()) as f32;
        l.iter_mut().for_each(|v| *v *= g);
        r.iter_mut().for_each(|v| *v *= g);
    }
    [l, r]
}

/// One channel's IR, ready: the first partition reversed (for the direct part) and the spectra
/// of the others.
struct Filter {
    head_rev: Vec<f32>,
    /// Partitions 1..: `BINS` complex bins each, as (re, im) pairs.
    spectra: Vec<f32>,
    parts: usize,
    frames: usize,
}

struct IrSet {
    ch: [Filter; 2],
}

fn build_filter(h: &[f32], fft: &Arc<dyn Fft<f32>>, scratch: &mut Vec<Complex32>, buf: &mut Vec<Complex32>) -> Filter {
    let mut head_rev = vec![0f32; PART];
    for i in 0..PART.min(h.len()) {
        head_rev[PART - 1 - i] = h[i];
    }
    let total = h.len().div_ceil(PART).max(1);
    let late = total - 1;
    let mut spectra = vec![0f32; late * BINS * 2];
    for k in 1..total {
        for (i, b) in buf.iter_mut().enumerate() {
            let idx = k * PART + i;
            *b = if i < PART && idx < h.len() { Complex32::new(h[idx], 0.0) } else { Complex32::new(0.0, 0.0) };
        }
        fft.process_with_scratch(buf, scratch);
        let o = (k - 1) * BINS * 2;
        for (j, b) in buf[..BINS].iter().enumerate() {
            spectra[o + 2 * j] = b.re;
            spectra[o + 2 * j + 1] = b.im;
        }
    }
    Filter { head_rev, spectra, parts: late, frames: h.len() }
}

struct ChanState {
    /// The latest `PART` inputs (written twice, so a slice of them is contiguous).
    hist: Vec<f32>,
    /// Two blocks of input: the one before and the one being filled.
    window: Vec<f32>,
    /// Spectra of the last blocks, newest at `fdl_pos`.
    fdl: Vec<f32>,
    /// The contribution of the partitions after the first, for the block being played.
    late: Vec<f32>,
    /// The same through the IR being faded out, while a change of `ir` fades.
    late_old: Vec<f32>,
}

pub struct ConvolutionCore {
    sr: f64,
    user: Option<Ir>,
    sets: Vec<IrSet>,
    fwd: Option<Arc<dyn Fft<f32>>>,
    inv: Option<Arc<dyn Fft<f32>>>,
    scratch: Vec<Complex32>,
    buf: Vec<Complex32>,
    acc: Vec<f32>,
    st: [ChanState; 2],
    fdl_len: usize,
    fdl_pos: usize,
    /// Position in the block, frames since the block began.
    pos: usize,
    sel: usize,
    /// The IR asked for (taken at the next block start), and the one faded out in this block.
    want: usize,
    old: usize,
    fading: bool,
    pre: [Ring; 2],
}

impl ConvolutionCore {
    /// Use this impulse response instead of the made ones (`ir` is then ignored). Call before
    /// `prepare`. The IR is level-matched, resampled to the device's rate, and cut at 10 s.
    pub fn set_ir(&mut self, ir: Ir) {
        self.user = Some(ir);
    }
    fn index_of(&self, ir: f32) -> usize {
        if self.user.is_some() {
            self.sets.len().saturating_sub(1)
        } else {
            (ir.round() as usize).min(4)
        }
    }
}

fn empty_state(fdl_len: usize) -> ChanState {
    ChanState { hist: vec![0.0; 2 * PART], window: vec![0.0; N], fdl: vec![0.0; fdl_len * BINS * 2], late: vec![0.0; PART], late_old: vec![0.0; PART] }
}

/// The direct part: the first partition of `f` over the latest `PART` inputs, oldest first.
#[inline(always)]
fn head(f: &Filter, recent: &[f32]) -> f32 {
    let mut acc = 0f32;
    for (a, b) in f.head_rev.iter().zip(recent) {
        acc += a * b;
    }
    acc
}

/// The late partitions of `f` over the stored input spectra (`fdl`, the newest at `fdl_pos`, `len`
/// of them), for the next block, into `out` (`PART` frames).
#[allow(clippy::too_many_arguments)]
fn late_part(f: &Filter, fdl: &[f32], fdl_pos: usize, len: usize, acc: &mut [f32], buf: &mut [Complex32], scratch: &mut [Complex32], inv: &Arc<dyn Fft<f32>>, out: &mut [f32]) {
    // sum over the late partitions: partition k (k = 1..) multiplies the spectrum of the block
    // k - 1 blocks back
    acc.iter_mut().for_each(|v| *v = 0.0);
    for k in 0..f.parts {
        let back = (fdl_pos + len - k) % len;
        let x = &fdl[back * BINS * 2..(back + 1) * BINS * 2];
        let h = &f.spectra[k * BINS * 2..(k + 1) * BINS * 2];
        for ((a, xs), hs) in acc.chunks_exact_mut(2).zip(x.chunks_exact(2)).zip(h.chunks_exact(2)) {
            a[0] += xs[0] * hs[0] - xs[1] * hs[1];
            a[1] += xs[0] * hs[1] + xs[1] * hs[0];
        }
    }
    // the spectrum of a real signal: the upper half mirrors the lower
    for j in 0..BINS {
        buf[j] = Complex32::new(acc[2 * j], acc[2 * j + 1]);
    }
    for j in 1..PART {
        buf[N - j] = buf[j].conj();
    }
    buf[0].im = 0.0;
    buf[PART].im = 0.0;
    inv.process_with_scratch(buf, scratch);
    let s = 1.0 / N as f32;
    for (o, b) in out.iter_mut().zip(buf[PART..].iter()) {
        *o = flush(b.re * s);
    }
}

impl Core for ConvolutionCore {
    const NAME: &'static str = "Convolution Reverb";
    const TAG: [u8; 4] = *b"DCNV";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        ConvolutionCore {
            sr: 48000.0,
            user: None,
            sets: vec![],
            fwd: None,
            inv: None,
            scratch: vec![],
            buf: vec![],
            acc: vec![],
            st: [empty_state(0), empty_state(0)],
            fdl_len: 0,
            fdl_pos: 0,
            pos: 0,
            sel: 2,
            want: 2,
            old: 2,
            fading: false,
            pre: [Ring::new(16), Ring::new(16)],
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, bank: &Bank) {
        self.sr = sr;
        let mut planner = FftPlanner::<f32>::new();
        let fwd = planner.plan_fft_forward(N);
        let inv = planner.plan_fft_inverse(N);
        let sl = fwd.get_inplace_scratch_len().max(inv.get_inplace_scratch_len());
        self.scratch = vec![Complex32::new(0.0, 0.0); sl];
        self.buf = vec![Complex32::new(0.0, 0.0); N];
        self.acc = vec![0.0; BINS * 2];
        // the made IRs, then the user's (last)
        let mut irs: Vec<[Vec<f32>; 2]> = (0..5).map(|k| prepared(&made_ir(k, sr), sr)).collect();
        if let Some(u) = &self.user {
            irs.push(prepared(u, sr));
        }
        self.sets.clear();
        for h in &irs {
            let ch = [build_filter(&h[0], &fwd, &mut self.scratch, &mut self.buf), build_filter(&h[1], &fwd, &mut self.scratch, &mut self.buf)];
            self.sets.push(IrSet { ch });
        }
        // the spectra memory: as many blocks as the longest IR has late partitions
        self.fdl_len = self.sets.iter().flat_map(|s| s.ch.iter().map(|f| f.parts)).max().unwrap_or(0);
        self.st = [empty_state(self.fdl_len), empty_state(self.fdl_len)];
        self.fwd = Some(fwd);
        self.inv = Some(inv);
        self.pre = [Ring::new((0.2 * sr) as usize + 8), Ring::new((0.2 * sr) as usize + 8)];
        self.fdl_pos = 0;
        self.pos = 0;
        self.sel = self.index_of(bank.get(IR));
        self.want = self.sel;
        self.fading = false;
    }
    fn tail(&self, bank: &Bank) -> Tail {
        let k = self.index_of(bank.target(IR) as f32);
        let f = self.sets.get(k).map_or(0, |s| s.ch[0].frames.max(s.ch[1].frames));
        Tail::Frames(f as u64 + (bank.target(PREDELAY) * 0.001 * self.sr) as u64 + PART as u64)
    }
    fn reset(&mut self) {
        // cleared in place: a reset can come on the audio thread
        for st in self.st.iter_mut() {
            for v in [&mut st.hist, &mut st.window, &mut st.fdl, &mut st.late, &mut st.late_old] {
                v.iter_mut().for_each(|x| *x = 0.0);
            }
        }
        self.pre[0].clear();
        self.pre[1].clear();
        self.fdl_pos = 0;
        self.pos = 0;
        // no sound to fade from: the IR asked for is used from the start
        self.sel = self.want;
        self.fading = false;
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let (Some(fwd), Some(inv)) = (self.fwd.clone(), self.inv.clone()) else { return };
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                bank.clean();
            }
            // the impulse response changes only at a block start (see `end_block`)
            self.want = self.index_of(bank.get(IR));
            let pd = (bank.get(PREDELAY) as f64 * 0.001 * self.sr) as usize;
            let (xl, xr) = (il[i], ir[i]);
            let x = [xl, xr];
            let mut wet = [0f32; 2];
            // the weight of the new IR while a change fades (a raised cosine over the block)
            let t = {
                let u = (self.pos + 1) as f32 / PART as f32;
                u * u * (3.0 - 2.0 * u)
            };
            for ch in 0..2 {
                let st = &mut self.st[ch];
                let f = &self.sets[self.sel].ch[ch];
                self.pre[ch].push(x[ch]);
                let v = self.pre[ch].tap(pd);
                let w = self.pos;
                st.hist[w] = v;
                st.hist[w + PART] = v;
                st.window[PART + w] = v;
                // the latest PART inputs, oldest first
                let recent = &st.hist[w + 1..w + 1 + PART];
                let y = head(f, recent) + st.late[w];
                wet[ch] = if self.fading {
                    let y0 = head(&self.sets[self.old].ch[ch], recent) + st.late_old[w];
                    flush(y0 + (y - y0) * t)
                } else {
                    flush(y)
                };
            }
            let (wl, wr) = (wet[0], wet[1]);
            let m = bank.get(WET);
            ol[i] = xl * (1.0 - m) + wl * m;
            or[i] = xr * (1.0 - m) + wr * m;
            self.pos += 1;
            if self.pos == PART {
                self.pos = 0;
                self.end_block(&fwd, &inv);
            }
        }
    }
}

impl ConvolutionCore {
    /// A block of input is complete: store its spectrum and prepare the next block's late part.
    fn end_block(&mut self, fwd: &Arc<dyn Fft<f32>>, inv: &Arc<dyn Fft<f32>>) {
        let len = self.fdl_len;
        if len > 0 {
            self.fdl_pos = (self.fdl_pos + 1) % len;
        }
        // a new IR: the next block fades from the old IR's sound to the new one's
        self.fading = self.want != self.sel;
        if self.fading {
            self.old = self.sel;
            self.sel = self.want;
        }
        for ch in 0..2 {
            let st = &mut self.st[ch];
            if len > 0 {
                for (b, &v) in self.buf.iter_mut().zip(st.window.iter()) {
                    *b = Complex32::new(v, 0.0);
                }
                fwd.process_with_scratch(&mut self.buf, &mut self.scratch);
                let o = self.fdl_pos * BINS * 2;
                for (j, b) in self.buf[..BINS].iter().enumerate() {
                    st.fdl[o + 2 * j] = b.re;
                    st.fdl[o + 2 * j + 1] = b.im;
                }
                late_part(&self.sets[self.sel].ch[ch], &st.fdl, self.fdl_pos, len, &mut self.acc, &mut self.buf, &mut self.scratch, inv, &mut st.late);
                if self.fading {
                    late_part(&self.sets[self.old].ch[ch], &st.fdl, self.fdl_pos, len, &mut self.acc, &mut self.buf, &mut self.scratch, inv, &mut st.late_old);
                }
            }
            // the block just filled becomes the previous block
            let (a, b) = st.window.split_at_mut(PART);
            a.copy_from_slice(b);
        }
    }
}

pub type ConvolutionFx = Fx<ConvolutionCore>;
