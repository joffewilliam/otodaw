//! Limiter: a true-peak limiter with look-ahead, a hold and a release, with an input `gain` and a
//! `ceiling`.
//!
//! The limiter works on the input divided by the ceiling against a fixed 0 dBTP, and multiplies
//! the output by the ceiling, so the true peak never passes `ceiling`, quiet signals pass
//! unchanged, and a ceiling move is a smooth gain move. It aims 0.25 dB under the ceiling to cover
//! the peaks between samples after the gain is applied.
//!
//! The gain, frame by frame (`sr` the sample rate):
//!
//! 1. Peak: the larger of |x| at the frame and the points between it and its neighbours (8 points
//!    a frame, the engine's 48-tap windowed-sinc interpolator), over both channels.
//! 2. Needed gain: `thr / peak` where the peak is over `thr` (0.25 dB under 0 dBTP), else 1.
//! 3. Hold: the lowest needed gain of the last `HOLD_MS` (25 ms). A low note has a peak in every
//!    half cycle, so down to 20 Hz the held gain stays still for as long as the note does, and the
//!    limiter does not ride the waveform (that ripple is what made bass distort).
//! 4. Release: the gain jumps down at once and recovers towards 1 with a 60 ms one-pole,
//!    `e = min(held, e + (1 - e) (1 - exp(-1 / (0.06 sr))))`. With the hold in front, the release
//!    starts 25 ms after the last peak that needed the gain.
//! 5. Look-ahead: the lowest value of step 4 over `2 l + 1` frames (`l` = 1.5 ms), then the mean
//!    of that over `2 l + 1` frames. The frame the gain is for lies in every window it is drawn
//!    from, so the gain is never above what that frame needs, and it moves down over 2 l frames
//!    instead of stepping.
//! 6. The gain is applied to the input delayed by the detector's 24 frames and `2 l` frames: the
//!    latency (24 + 144 = 168 frames at 48 kHz).
//!
//! Measured with a 32x, 128-tap true-peak meter at a -1 dBTP ceiling: sines, a square, a step and
//! bass come out at -1.23 to -1.25 dBTP. Full-band white noise limited by 12 dB comes out at
//! -0.54 dBTP, because the detector's 48-tap filter under-reads content near 24 kHz (a 96-tap,
//! 16-point detector brings that to -0.91 dBTP at about six times the detector's work).
//!
//! All buffers are made in `prepare`; `process` does not allocate.

use crate::common::{db2a, Bank, Core, Fx, PDef};
use engine::device::{ProcessCtx, Tail};
use engine::limiter::interp_taps;
use std::collections::VecDeque;

pub const GAIN: usize = 0;
pub const CEILING: usize = 1;

static DEFS: [PDef; 2] = [PDef::new("gain", "dB", 0.0, 24.0, 0.0), PDef::new("ceiling", "dB", -24.0, 0.0, -1.0)];

/// Taps of each interpolation phase, and points looked at between two frames (the engine's
/// detector).
const TAPS: usize = 48;
const OVERSAMPLE: usize = 8;
const LOOKAHEAD_MS: f64 = 1.5;
const HOLD_MS: f64 = 25.0;
const RELEASE_MS: f64 = 60.0;

/// A sliding minimum over the last `w` values (a queue of candidates, increasing from the front).
struct SlideMin {
    q: VecDeque<(u64, f32)>,
    w: u64,
}

impl SlideMin {
    fn new(w: usize) -> SlideMin {
        SlideMin { q: VecDeque::with_capacity(w + 2), w: w as u64 }
    }
    #[inline]
    fn push(&mut self, i: u64, v: f32) -> f32 {
        while let Some(&(_, b)) = self.q.back() {
            if b >= v {
                self.q.pop_back();
            } else {
                break;
            }
        }
        self.q.push_back((i, v));
        while let Some(&(j, _)) = self.q.front() {
            if j + self.w <= i {
                self.q.pop_front();
            } else {
                break;
            }
        }
        self.q.front().map_or(1.0, |x| x.1)
    }
    fn clear(&mut self) {
        self.q.clear();
    }
}

/// The limiter at a fixed 0 dBTP.
struct TpLimiter {
    thr: f32,
    rel: f32,
    l: usize,
    back: usize,
    /// Interpolation phases, one after the other (`TAPS` each).
    h: Vec<f32>,
    /// Largest sum of |taps| over the phases: below `thr / hsum` the interpolation is skipped.
    hsum: f32,
    /// Input history per channel, written twice (at i and i + TAPS) so the window is one slice.
    hist: [Vec<f32>; 2],
    hi: usize,
    /// Largest |x| (both channels) over the last `TAPS` frames.
    win_max: VecDeque<(u64, f32)>,
    prev_between: f32,
    hold: SlideMin,
    env: f32,
    look: SlideMin,
    avg: Vec<f32>,
    avg_at: usize,
    sum: f64,
    since_resum: u32,
    delay: Vec<(f32, f32)>,
    delay_at: usize,
    n: u64,
}

impl TpLimiter {
    fn new(sr: f64) -> TpLimiter {
        let back = TAPS / 2 - 1;
        let l = (sr * LOOKAHEAD_MS * 0.001).round().max(1.0) as usize;
        let phases = interp_taps(OVERSAMPLE, TAPS);
        let hsum = phases.iter().map(|p| p.iter().map(|v| v.abs()).sum::<f64>()).fold(1.0f64, f64::max) as f32;
        let w = 2 * l + 1;
        let hold = (sr * HOLD_MS * 0.001).round().max(1.0) as usize;
        let mut t = TpLimiter {
            thr: db2a(-0.25),
            rel: (1.0 - (-1.0 / (sr * RELEASE_MS * 0.001)).exp()) as f32,
            l,
            back,
            h: phases.iter().flatten().map(|&v| v as f32).collect(),
            hsum: hsum * 1.0001,
            hist: [vec![0.0; 2 * TAPS], vec![0.0; 2 * TAPS]],
            hi: 0,
            win_max: VecDeque::with_capacity(TAPS + 2),
            prev_between: 0.0,
            hold: SlideMin::new(hold),
            env: 1.0,
            look: SlideMin::new(w),
            avg: vec![1.0; w],
            avg_at: 0,
            sum: w as f64,
            since_resum: 0,
            delay: vec![(0.0, 0.0); (TAPS - 1 - back) + 2 * l],
            delay_at: 0,
            n: 0,
        };
        t.reset();
        t
    }

    fn latency(&self) -> usize {
        (TAPS - 1 - self.back) + 2 * self.l
    }

    fn reset(&mut self) {
        for h in self.hist.iter_mut() {
            h.fill(0.0);
        }
        self.hi = 0;
        self.win_max.clear();
        self.prev_between = 0.0;
        self.hold.clear();
        self.env = 1.0;
        self.look.clear();
        self.avg.fill(1.0);
        self.avg_at = 0;
        self.sum = self.avg.len() as f64;
        self.since_resum = 0;
        self.delay.fill((0.0, 0.0));
        self.delay_at = 0;
        self.n = 0;
    }

    /// Push one frame; returns the limited frame `latency()` frames back.
    #[inline]
    fn process(&mut self, l_in: f32, r_in: f32) -> (f32, f32) {
        let t = TAPS;
        let i = self.n;
        self.n += 1;
        // 1. peak: after this, hist[ch][hi..hi + t] is the window, oldest first
        self.hist[0][self.hi] = l_in;
        self.hist[0][self.hi + t] = l_in;
        self.hist[1][self.hi] = r_in;
        self.hist[1][self.hi + t] = r_in;
        self.hi = (self.hi + 1) % t;
        let a = l_in.abs().max(r_in.abs());
        while let Some(&(_, b)) = self.win_max.back() {
            if b <= a {
                self.win_max.pop_back();
            } else {
                break;
            }
        }
        self.win_max.push_back((i, a));
        while let Some(&(j, _)) = self.win_max.front() {
            if j + t as u64 <= i {
                self.win_max.pop_front();
            } else {
                break;
            }
        }
        let wmax = self.win_max.front().map_or(0.0, |x| x.1);
        // the centre frame c = newest - (t - 1 - back); points between c and c + 1
        let mut between = 0f32;
        if wmax * self.hsum > self.thr {
            for ch in 0..2 {
                let win = &self.hist[ch][self.hi..self.hi + t];
                for ph in self.h.chunks_exact(t) {
                    let acc: f32 = ph.iter().zip(win).map(|(h, x)| h * x).sum();
                    between = between.max(acc.abs());
                }
            }
        }
        let c = self.hi + self.back;
        let xc = self.hist[0][c].abs().max(self.hist[1][c].abs());
        let peak = xc.max(between).max(self.prev_between);
        self.prev_between = between;
        // 2. needed gain, 3. hold, 4. release
        let req = if peak > self.thr { self.thr / peak } else { 1.0 };
        let held = self.hold.push(i, req);
        self.env = held.min(self.env + (1.0 - self.env) * self.rel);
        // 5. look-ahead: sliding minimum, then moving average, both over 2 l + 1 frames
        let m = self.look.push(i, self.env);
        let w = self.avg.len();
        let old = std::mem::replace(&mut self.avg[self.avg_at], m);
        self.avg_at = (self.avg_at + 1) % w;
        self.sum += m as f64 - old as f64;
        self.since_resum += 1;
        if self.since_resum >= 8192 {
            self.sum = self.avg.iter().map(|&v| v as f64).sum();
            self.since_resum = 0;
        }
        let g = ((self.sum / w as f64) as f32).min(1.0);
        // 6. the delayed frame that gain belongs to
        let (dl, dr) = std::mem::replace(&mut self.delay[self.delay_at], (l_in, r_in));
        self.delay_at = (self.delay_at + 1) % self.delay.len();
        (dl * g, dr * g)
    }
}

pub struct LimiterCore {
    lim: Option<TpLimiter>,
    lat: usize,
}

impl Core for LimiterCore {
    const NAME: &'static str = "Limiter";
    const TAG: [u8; 4] = *b"DLIM";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        LimiterCore { lim: None, lat: 0 }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        let l = TpLimiter::new(sr);
        self.lat = l.latency();
        self.lim = Some(l);
    }
    fn latency(&self, _bank: &Bank) -> u32 {
        self.lat as u32
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames(self.lat as u64)
    }
    fn reset(&mut self) {
        if let Some(l) = &mut self.lim {
            l.reset();
        }
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let Some(lim) = self.lim.as_mut() else {
            ol[..ctx.frames].copy_from_slice(&il[..ctx.frames]);
            or[..ctx.frames].copy_from_slice(&ir[..ctx.frames]);
            return;
        };
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            let c = db2a(bank.get(CEILING));
            let g = db2a(bank.get(GAIN)) / c;
            let (a, b) = lim.process(il[i] * g, ir[i] * g);
            ol[i] = a * c;
            or[i] = b * c;
        }
        bank.clean();
    }
}

pub type LimiterFx = Fx<LimiterCore>;
