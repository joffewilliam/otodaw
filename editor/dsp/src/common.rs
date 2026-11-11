//! What every effect shares: the parameter table and bank (smoothing, events, automation lanes),
//! the `Core` trait and `Fx` adapter that turn a core into an engine `Device`, and a few helpers.
//!
//! Rules every core follows:
//! - `process` loops over frames; at each frame it calls `bank.frame(i, &mut blk)`, which applies
//!   events and automation for that frame and moves the smoothers by one step. The result does not
//!   depend on how the engine splits frames into blocks.
//! - `process` never allocates, locks or does I/O. Everything is sized in `prepare`.
//! - A value that is set (an event) ramps to it over `smooth_ms` (linear, or in the log domain for
//!   `log` parameters), so a knob move never makes a step in the signal. Values that arrive in a
//!   stream (a knob being dragged, 20 to 60 values a second) ramp over 1.3 times the gap between
//!   them, up to 60 ms, so the ramps join into one line and the steps of the stream stay under
//!   -70 dB below a tone (a fixed 10 ms ramp left them at -34 to -46 dB).
//! - An automation lane is followed frame for frame while it moves slower than the whole range in
//!   20 ms. A faster move or a jump is followed with a 1.5 ms time constant instead, so a lane
//!   step can't click or kick a filter. Both rules work per frame: the result is the same
//!   whatever the block size.
//! - Stepped parameters (modes) switch at once; the cores that would click cross-fade.
//! - A block whose output has a NaN or an infinity is replaced by silence and the core is reset.

use engine::device::{load_params, save_params, Device, DeviceInfo, DeviceKind, Event, ParamInfo, ParamLane, ProcessCtx, Tail};

pub const MAX_PARAMS: usize = 64;

/// A parameter definition: a plain value in its own unit and range, like `ParamInfo`, plus how it
/// is smoothed.
#[derive(Clone, Copy, Debug)]
pub struct PDef {
    pub name: &'static str,
    pub unit: &'static str,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub steps: Option<u32>,
    /// Ramp time for one change, ms (values in a stream ramp longer, see the module text).
    /// 0: the value changes at once, and a lane is followed as it is.
    pub smooth_ms: f32,
    /// Ramp in the log domain (frequencies, times).
    pub log: bool,
}

impl PDef {
    pub const fn new(name: &'static str, unit: &'static str, min: f64, max: f64, default: f64) -> PDef {
        PDef { name, unit, min, max, default, steps: None, smooth_ms: 20.0, log: false }
    }
    /// A switch or a choice: whole steps, no smoothing.
    pub const fn stepped(mut self, n: u32) -> PDef {
        self.steps = Some(n);
        self.smooth_ms = 0.0;
        self
    }
    pub const fn smooth(mut self, ms: f32) -> PDef {
        self.smooth_ms = ms;
        self
    }
    pub const fn log(mut self) -> PDef {
        self.log = true;
        self
    }
    pub fn clamp(&self, v: f64) -> f64 {
        let v = v.clamp(self.min, self.max);
        match self.steps {
            Some(n) if n > 1 => {
                let step = (self.max - self.min) / (n - 1) as f64;
                self.min + ((v - self.min) / step).round() * step
            }
            _ => v,
        }
    }
    pub fn info(&self, id: u32) -> ParamInfo {
        let mut p = ParamInfo::new(id, self.name, self.unit, self.min, self.max, self.default);
        p.steps = self.steps;
        p
    }
}

/// The per-block view of automation lanes and events.
pub struct Blk<'a> {
    lanes: [Option<&'a [f32]>; MAX_PARAMS],
    lane_mask: u64,
    events: &'a [Event],
    cur: usize,
}

/// The values of all parameters of one device, with smoothing.
pub struct Bank {
    defs: &'static [PDef],
    target: Vec<f64>,
    v: Vec<f32>,
    /// Ramp state: the value being ramped (natural log for `log` parameters), per-frame step and
    /// frames left.
    u: Vec<f32>,
    step: Vec<f32>,
    left: Vec<u32>,
    len: Vec<u32>,
    /// The longest ramp for values in a stream, frames.
    len_max: Vec<u32>,
    /// `now` at the last set event of each parameter.
    last_set: Vec<u64>,
    /// Frames processed.
    now: u64,
    /// The largest move in one frame a lane is followed exactly for (in the ramp domain).
    lane_thr: Vec<f32>,
    /// One-pole coefficient for a lane that moves faster.
    lane_c: f32,
    /// Parameters whose lane is followed with smoothing.
    lane_smooth: u64,
    /// Parameters that take their first lane value as it is (no frame yet since a reset).
    lane_fresh: u64,
    active: u64,
    dirty: u64,
    sr: f64,
}

/// A stream of set values ramps over this many times the gap between two of them.
const STREAM_RAMP: f64 = 1.3;
/// The longest ramp for a stream, ms (or `smooth_ms` if that is longer).
const STREAM_MAX_MS: f64 = 60.0;
/// A lane is followed exactly while it moves slower than the whole range in this time, ms.
const LANE_EXACT_MS: f64 = 20.0;
/// The time constant for a lane that moves faster, ms.
const LANE_TAU_MS: f64 = 1.5;
/// "Long ago" for `last_set`.
const NEVER: u64 = u64::MAX / 2;

#[inline]
fn to_u(def: &PDef, v: f32) -> f32 {
    if def.log {
        v.max(1e-9).ln()
    } else {
        v
    }
}

#[inline]
fn from_u(def: &PDef, u: f32) -> f32 {
    if def.log {
        u.exp()
    } else {
        u
    }
}

impl Bank {
    pub fn new(defs: &'static [PDef]) -> Bank {
        assert!(defs.len() <= MAX_PARAMS);
        let n = defs.len();
        let mut b = Bank {
            defs,
            target: defs.iter().map(|d| d.default).collect(),
            v: defs.iter().map(|d| d.default as f32).collect(),
            u: defs.iter().map(|d| to_u(d, d.default as f32)).collect(),
            step: vec![0.0; n],
            left: vec![0; n],
            len: vec![1; n],
            len_max: vec![1; n],
            last_set: vec![0; n],
            now: NEVER,
            lane_thr: vec![0.0; n],
            lane_c: 1.0,
            lane_smooth: 0,
            lane_fresh: 0,
            active: 0,
            dirty: if n >= 64 { u64::MAX } else { (1u64 << n) - 1 },
            sr: 48000.0,
        };
        b.set_sample_rate(48000.0);
        b
    }

    pub fn set_sample_rate(&mut self, sr: f64) {
        self.sr = sr;
        self.lane_smooth = 0;
        for (k, d) in self.defs.iter().enumerate() {
            self.len[k] = ((d.smooth_ms as f64 * 0.001 * sr).round() as u32).max(1);
            self.len_max[k] = ((STREAM_MAX_MS * 0.001 * sr).round() as u32).max(self.len[k]);
            let range = to_u(d, d.max as f32) - to_u(d, d.min as f32);
            self.lane_thr[k] = (range as f64 / (LANE_EXACT_MS * 0.001 * sr)) as f32;
            if d.smooth_ms > 0.0 && d.steps.is_none() {
                self.lane_smooth |= 1u64 << k;
            }
        }
        self.lane_c = (1.0 - (-1.0 / (LANE_TAU_MS * 0.001 * sr)).exp()) as f32;
        self.snap_all();
    }

    /// Jump every smoother to its target and mark all parameters changed.
    pub fn snap_all(&mut self) {
        for k in 0..self.defs.len() {
            let d = self.defs[k];
            self.v[k] = self.target[k] as f32;
            self.u[k] = to_u(&d, self.v[k]);
            self.left[k] = 0;
            self.last_set[k] = 0;
        }
        self.now = NEVER;
        self.lane_fresh = u64::MAX;
        self.active = 0;
        self.dirty = if self.defs.len() >= 64 { u64::MAX } else { (1u64 << self.defs.len()) - 1 };
    }

    pub fn defs(&self) -> &'static [PDef] {
        self.defs
    }
    pub fn infos(&self) -> Vec<ParamInfo> {
        self.defs.iter().enumerate().map(|(k, d)| d.info(k as u32)).collect()
    }
    pub fn sr(&self) -> f64 {
        self.sr
    }

    /// The current (smoothed) value.
    #[inline(always)]
    pub fn get(&self, k: usize) -> f32 {
        self.v[k]
    }
    /// The value being moved to.
    #[inline(always)]
    pub fn target(&self, k: usize) -> f64 {
        self.target[k]
    }
    /// True when this parameter changed since the last `clear(k)`/`take`.
    #[inline(always)]
    pub fn is_dirty(&self, k: usize) -> bool {
        self.dirty & (1u64 << k) != 0
    }
    #[inline(always)]
    pub fn dirty_any(&self) -> bool {
        self.dirty != 0
    }
    #[inline(always)]
    pub fn dirty_mask(&self) -> u64 {
        self.dirty
    }
    /// Clear the changed flags (the core has recomputed what depends on them).
    #[inline(always)]
    pub fn clean(&mut self) {
        self.dirty = 0;
    }

    /// Set at once, no smoothing (state load, set_param off the audio thread).
    pub fn set_now(&mut self, k: usize, value: f64) {
        if k >= self.defs.len() || !value.is_finite() {
            return;
        }
        let d = self.defs[k];
        let v = d.clamp(value);
        self.target[k] = v;
        self.v[k] = v as f32;
        self.u[k] = to_u(&d, v as f32);
        self.left[k] = 0;
        self.active &= !(1u64 << k);
        self.dirty |= 1u64 << k;
    }

    fn set_smooth(&mut self, k: usize, value: f64) {
        if k >= self.defs.len() || !value.is_finite() {
            return;
        }
        let d = self.defs[k];
        let v = d.clamp(value);
        if v == self.target[k] {
            return;
        }
        self.target[k] = v;
        if d.smooth_ms <= 0.0 || d.steps.is_some() {
            self.v[k] = v as f32;
            self.u[k] = to_u(&d, v as f32);
            self.left[k] = 0;
            self.active &= !(1u64 << k);
            self.dirty |= 1u64 << k;
        } else {
            let tu = to_u(&d, v as f32);
            // one change: `smooth_ms`. In a stream: 1.3 times the gap to the value before, so this
            // ramp is still running when the next value arrives and the ramps join into a line
            let gap = self.now - self.last_set[k];
            self.last_set[k] = self.now;
            let len = if gap >= self.len_max[k] as u64 { self.len[k] } else { ((gap as f64 * STREAM_RAMP) as u32).clamp(self.len[k], self.len_max[k]) };
            self.left[k] = len;
            self.step[k] = (tu - self.u[k]) / len as f32;
            self.active |= 1u64 << k;
        }
    }

    /// Open a block: pick up the automation lanes and events.
    pub fn block<'a>(&self, ctx_events: &'a [Event], lanes: &[ParamLane<'a>]) -> Blk<'a> {
        let mut b = Blk { lanes: [None; MAX_PARAMS], lane_mask: 0, events: ctx_events, cur: 0 };
        for l in lanes {
            let k = l.id as usize;
            if k < self.defs.len() {
                b.lanes[k] = Some(l.values);
                b.lane_mask |= 1u64 << k;
            }
        }
        b
    }

    /// Advance to frame `i` of the block: apply events due, automation, and one smoothing step.
    #[inline]
    pub fn frame(&mut self, i: usize, blk: &mut Blk<'_>) {
        while blk.cur < blk.events.len() && blk.events[blk.cur].offset() as usize <= i {
            if let Event::Param { id, value, .. } = blk.events[blk.cur] {
                self.set_smooth(id as usize, value);
            }
            blk.cur += 1;
        }
        self.now += 1;
        let mut m = blk.lane_mask;
        while m != 0 {
            let k = m.trailing_zeros() as usize;
            m &= m - 1;
            if let Some(l) = blk.lanes[k] {
                let x = l[i] as f64;
                if x.is_finite() {
                    let d = self.defs[k];
                    let x = d.clamp(x) as f32;
                    let bit = 1u64 << k;
                    if x != self.v[k] || self.active & bit != 0 {
                        let ux = to_u(&d, x);
                        let du = ux - self.u[k];
                        if du.abs() <= self.lane_thr[k] || (self.lane_smooth & !self.lane_fresh) & bit == 0 {
                            self.v[k] = x;
                            self.u[k] = ux;
                        } else {
                            self.u[k] += du * self.lane_c;
                            self.v[k] = from_u(&d, self.u[k]);
                        }
                        self.target[k] = x as f64;
                        self.left[k] = 0;
                        self.active &= !bit;
                        self.dirty |= bit;
                    }
                    self.lane_fresh &= !bit;
                }
            }
        }
        // a parameter with no lane yet takes the lane's first value with smoothing later on
        self.lane_fresh = 0;
        let mut m = self.active;
        while m != 0 {
            let k = m.trailing_zeros() as usize;
            m &= m - 1;
            self.left[k] -= 1;
            if self.left[k] == 0 {
                self.v[k] = self.target[k] as f32;
                self.u[k] = to_u(&self.defs[k], self.v[k]);
                self.active &= !(1u64 << k);
            } else {
                self.u[k] += self.step[k];
                self.v[k] = from_u(&self.defs[k], self.u[k]);
            }
            self.dirty |= 1u64 << k;
        }
    }
}

/// An effect's signal code. `Fx<C>` wraps it as a `Device`.
pub trait Core: Send + 'static {
    const NAME: &'static str;
    /// Four bytes that start the saved state.
    const TAG: [u8; 4];
    const SIDECHAIN: bool = false;
    fn defs() -> &'static [PDef];
    fn create() -> Self;
    /// Allocate for this rate and block size. Off the audio thread.
    fn prepare(&mut self, sr: f64, max_block: usize, bank: &Bank);
    fn latency(&self, _bank: &Bank) -> u32 {
        0
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::None
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank);
    /// Clear sound state, keep parameters.
    fn reset(&mut self);
    /// Numbers for the editor to draw (see `Device::tap`).
    fn tap(&self) -> Option<std::sync::Arc<[std::sync::atomic::AtomicU32]>> {
        None
    }
}

/// Wraps a `Core` as an engine `Device`.
pub struct Fx<C: Core> {
    core: C,
    bank: Bank,
    /// Copies of the input and the sidechain with non-finite samples set to 0, used only for a
    /// block that has any (a NaN in a feedback path would stay there for good).
    clean: [Vec<f32>; 4],
}

impl<C: Core> Fx<C> {
    pub fn new() -> Fx<C> {
        Fx { core: C::create(), bank: Bank::new(C::defs()), clean: [vec![], vec![], vec![], vec![]] }
    }
    /// An effect with some parameters set (by name), for tests and the command-line renderer.
    pub fn with(mut self, settings: &[(&str, f64)]) -> Fx<C> {
        for (n, v) in settings {
            self.set_by_name(n, *v).unwrap_or_else(|e| panic!("{e}"));
        }
        self
    }
    pub fn set_by_name(&mut self, name: &str, value: f64) -> Result<(), String> {
        match C::defs().iter().position(|d| d.name == name) {
            Some(k) => {
                self.bank.set_now(k, value);
                Ok(())
            }
            None => Err(format!("{} has no parameter '{name}'", C::NAME)),
        }
    }
    pub fn id_of(name: &str) -> Option<u32> {
        C::defs().iter().position(|d| d.name == name).map(|k| k as u32)
    }
    pub fn core(&self) -> &C {
        &self.core
    }
    /// The core, for what the parameters can't set (the convolution's impulse response). Before `prepare`.
    pub fn core_mut(&mut self) -> &mut C {
        &mut self.core
    }
}

impl<C: Core> Default for Fx<C> {
    fn default() -> Self {
        Fx::new()
    }
}

/// Flush-to-zero for the duration of a block, on x86-64 (denormal numbers are very slow there);
/// the cores also flush their own recursive state, which covers other CPUs.
pub struct FtzGuard {
    #[cfg(target_arch = "x86_64")]
    old: u32,
}

impl FtzGuard {
    #[inline]
    #[allow(deprecated)]
    pub fn new() -> FtzGuard {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
            let old = _mm_getcsr();
            _mm_setcsr(old | 0x8040);
            FtzGuard { old }
        }
        #[cfg(not(target_arch = "x86_64"))]
        FtzGuard {}
    }
}

impl Drop for FtzGuard {
    #[inline]
    #[allow(deprecated)]
    fn drop(&mut self) {
        #[cfg(target_arch = "x86_64")]
        unsafe {
            std::arch::x86_64::_mm_setcsr(self.old);
        }
    }
}

impl<C: Core> Device for Fx<C> {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: C::NAME.into(), kind: DeviceKind::Effect, sidechain: C::SIDECHAIN }
    }
    fn params(&self) -> Vec<ParamInfo> {
        self.bank.infos()
    }
    fn prepare(&mut self, sample_rate: f64, max_block: usize) {
        self.bank.set_sample_rate(sample_rate);
        for c in self.clean.iter_mut() {
            *c = vec![0.0; max_block.max(1)];
        }
        self.core.prepare(sample_rate, max_block.max(1), &self.bank);
        self.core.reset();
        self.bank.snap_all();
    }
    fn latency(&self) -> u32 {
        self.core.latency(&self.bank)
    }
    fn tail(&self) -> Tail {
        self.core.tail(&self.bank)
    }
    fn process(&mut self, ctx: ProcessCtx<'_>) {
        let _g = FtzGuard::new();
        let n = ctx.frames;
        // NaN and infinity become 0; a finite value beyond +-10000 (80 dB over full scale) is clamped
        let bad = |x: &[f32]| x[..n].iter().any(|v| !(v.abs() <= 1.0e4));
        let sc_bad = ctx.sidechain.map_or(false, |s| bad(s[0]) || bad(s[1]));
        let [out_l, out_r] = ctx.output;
        let ctx = ProcessCtx {
            frames: n,
            input: ctx.input,
            output: [&mut out_l[..], &mut out_r[..]],
            sidechain: ctx.sidechain,
            events: ctx.events,
            automation: ctx.automation,
            transport: ctx.transport,
        };
        if n <= self.clean[0].len() && (bad(ctx.input[0]) || bad(ctx.input[1]) || sc_bad) {
            let [a, b, c, d] = &mut self.clean;
            let fix = |dst: &mut Vec<f32>, src: &[f32]| {
                for (o, &v) in dst[..n].iter_mut().zip(src) {
                    *o = if v.is_finite() { v.clamp(-1.0e4, 1.0e4) } else { 0.0 };
                }
            };
            fix(a, ctx.input[0]);
            fix(b, ctx.input[1]);
            let sc = ctx.sidechain.map(|s| {
                fix(c, s[0]);
                fix(d, s[1]);
            });
            let ctx2 = ProcessCtx {
                frames: n,
                input: [&a[..n], &b[..n]],
                output: ctx.output,
                sidechain: sc.map(|_| [&c[..n], &d[..n]]),
                events: ctx.events,
                automation: ctx.automation,
                transport: ctx.transport,
            };
            self.core.process(ctx2, &mut self.bank);
        } else {
            self.core.process(ctx, &mut self.bank);
        }
        // the last line of defence: a NaN or an infinity never leaves the effect. The block is
        // silence instead and the core starts from a clear state, so it does not stay stuck
        let n = n.min(out_l.len()).min(out_r.len());
        if has_non_finite(&out_l[..n]) || has_non_finite(&out_r[..n]) {
            out_l[..n].fill(0.0);
            out_r[..n].fill(0.0);
            self.core.reset();
        }
    }
    fn reset(&mut self) {
        self.core.reset();
        // parameters at their set values, not part way through a glide, as after `prepare`
        self.bank.snap_all();
    }
    fn param(&self, id: u32) -> f64 {
        if (id as usize) < self.bank.defs().len() {
            self.bank.target(id as usize)
        } else {
            0.0
        }
    }
    fn set_param(&mut self, id: u32, value: f64) {
        self.bank.set_now(id as usize, value);
    }
    fn save_state(&self) -> Vec<u8> {
        save_params(&C::TAG, self)
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        load_params(&C::TAG, self, data)
    }
    fn tap(&self) -> Option<std::sync::Arc<[std::sync::atomic::AtomicU32]>> {
        self.core.tap()
    }
}

// ---------------------------------------------------------------------------------------- math

/// True when any sample is a NaN or an infinity.
#[inline]
pub fn has_non_finite(x: &[f32]) -> bool {
    // all exponent bits set; an OR over the block, which the compiler turns into vector code
    let mut any = 0u32;
    for v in x {
        any |= ((v.to_bits() & 0x7f80_0000) == 0x7f80_0000) as u32;
    }
    any != 0
}

/// A cross-fade for a switch that would click: `step()` gives the weight of the new side, from
/// 0 to 1 over the length, then stays at 1.
#[derive(Clone, Copy, Default)]
pub struct Fade {
    left: u32,
    len: u32,
}

impl Fade {
    pub fn start(&mut self, len: u32) {
        self.len = len.max(1);
        self.left = self.len;
    }
    pub fn stop(&mut self) {
        self.left = 0;
    }
    #[inline(always)]
    pub fn active(&self) -> bool {
        self.left > 0
    }
    /// The weight of the new side for this frame (a raised cosine), and one frame on.
    #[inline(always)]
    pub fn step(&mut self) -> f32 {
        if self.left == 0 {
            return 1.0;
        }
        self.left -= 1;
        let t = 1.0 - self.left as f32 / self.len as f32;
        t * t * (3.0 - 2.0 * t)
    }
}

#[inline(always)]
pub fn db2a(db: f32) -> f32 {
    (db * 0.115_129_25).exp()
}

#[inline(always)]
pub fn a2db(a: f32) -> f32 {
    20.0 * a.max(1e-12).log10()
}

/// Flush tiny values to zero (denormals) in recursive state.
#[inline(always)]
pub fn flush(x: f32) -> f32 {
    if x.abs() < 1e-20 {
        0.0
    } else {
        x
    }
}

#[inline(always)]
pub fn flush64(x: f64) -> f64 {
    if x.abs() < 1e-200 {
        0.0
    } else {
        x
    }
}

/// One-pole smoothing coefficient for a time constant in ms: y += (x - y) * (1 - e^(-1/(tau sr))).
pub fn one_pole_coef(ms: f32, sr: f64) -> f32 {
    (1.0 - (-1.0 / (sr * ms.max(0.001) as f64 * 0.001)).exp()) as f32
}

/// Beats to seconds at a tempo.
pub fn beats_to_s(beats: f64, bpm: f64) -> f64 {
    beats * 60.0 / bpm.clamp(20.0, 999.0)
}

/// A crossfade between two read positions of a delay line, for a delay that jumps (a look-ahead
/// that changes): `step` gives the position to read the old side from and the weight of the new
/// side.
#[derive(Clone, Copy, Default)]
pub struct TapFade {
    pub cur: usize,
    pub old: usize,
    fade: Fade,
}

impl TapFade {
    /// Start at `d` with no fade.
    pub fn snap(&mut self, d: usize) {
        self.cur = d;
        self.old = d;
        self.fade.stop();
    }
    /// Move to `d` over `len` frames (a change while a fade runs waits for it to end).
    #[inline(always)]
    pub fn want(&mut self, d: usize, len: u32) {
        if d != self.cur && !self.fade.active() {
            self.old = self.cur;
            self.cur = d;
            self.fade.start(len);
        }
    }
    /// The weight of `cur` for this frame (1 when no fade runs), and one frame on.
    #[inline(always)]
    pub fn step(&mut self) -> f32 {
        let t = self.fade.step();
        if !self.fade.active() {
            self.old = self.cur;
        }
        t
    }
    /// Read a delay line through the fade.
    #[inline(always)]
    pub fn read(&self, r: &Ring, t: f32) -> f32 {
        let a = r.tap(self.cur);
        if t >= 1.0 {
            a
        } else {
            let b = r.tap(self.old);
            b + (a - b) * t
        }
    }
}

/// A power-of-two ring buffer with fractional reads, for delay lines.
pub struct Ring {
    buf: Vec<f32>,
    mask: usize,
    w: usize,
}

impl Ring {
    pub fn new(min_len: usize) -> Ring {
        let n = (min_len + 8).next_power_of_two();
        Ring { buf: vec![0.0; n], mask: n - 1, w: 0 }
    }
    pub fn len(&self) -> usize {
        self.buf.len()
    }
    pub fn clear(&mut self) {
        self.buf.iter_mut().for_each(|v| *v = 0.0);
    }
    #[inline(always)]
    pub fn push(&mut self, x: f32) {
        self.w = (self.w + 1) & self.mask;
        self.buf[self.w] = x;
    }
    /// The sample pushed `d` pushes ago (0 = the latest).
    #[inline(always)]
    pub fn tap(&self, d: usize) -> f32 {
        self.buf[(self.w.wrapping_sub(d)) & self.mask]
    }
    /// Linear interpolation, d >= 0 frames back.
    #[inline(always)]
    pub fn read_lin(&self, d: f32) -> f32 {
        let i = d as usize;
        let f = d - i as f32;
        let a = self.tap(i);
        let b = self.tap(i + 1);
        a + (b - a) * f
    }
    /// Cubic (Catmull-Rom) interpolation; d >= 1 frames back.
    #[inline(always)]
    pub fn read_cubic(&self, d: f32) -> f32 {
        let i = d as usize;
        let f = d - i as f32;
        let y0 = self.tap(i.saturating_sub(1));
        let y1 = self.tap(i);
        let y2 = self.tap(i + 1);
        let y3 = self.tap(i + 2);
        let c1 = 0.5 * (y2 - y0);
        let c2 = y0 - 2.5 * y1 + 2.0 * y2 - 0.5 * y3;
        let c3 = 0.5 * (y3 - y0) + 1.5 * (y1 - y2);
        ((c3 * f + c2) * f + c1) * f + y1
    }
    /// Six-point Lagrange interpolation (fifth order) between the two middle points; d >= 2
    /// frames back (less is read as 2). At half a sample between two samples it loses 0.16 dB at
    /// 10 kHz and 1.4 dB at 15 kHz at 48 kHz (linear: 2.0 and 5.1 dB, Catmull-Rom: 0.5 and 2.5 dB).
    /// A whole `d` reads the sample itself, exactly.
    #[inline(always)]
    pub fn read_lag6(&self, d: f32) -> f32 {
        let d = d.max(2.0);
        let i = d as usize;
        self.read_lag6_at(i, d - i as f32)
    }
    /// `read_lag6` at `i + f` frames back (`i` >= 2, 0 <= `f` < 1), for delays too long for an
    /// f32 to hold the fraction finely.
    #[inline(always)]
    pub fn read_lag6_at(&self, i: usize, f: f32) -> f32 {
        // the points at -2..3 frames from `i`: the factors (f - x) for each
        let (a, b, c, e, g, h) = (f + 2.0, f + 1.0, f, f - 1.0, f - 2.0, f - 3.0);
        let ab = a * b;
        let eg = e * g;
        let gh = g * h;
        let w0 = -(b * c * e * gh) * (1.0 / 120.0);
        let w1 = (a * c * e * gh) * (1.0 / 24.0);
        let w2 = -(ab * e * gh) * (1.0 / 12.0);
        let w3 = (ab * c * gh) * (1.0 / 12.0);
        let w4 = -(ab * c * e * h) * (1.0 / 24.0);
        let w5 = (ab * c * eg) * (1.0 / 120.0);
        w0 * self.tap(i - 2) + w1 * self.tap(i - 1) + w2 * self.tap(i) + w3 * self.tap(i + 1) + w4 * self.tap(i + 2) + w5 * self.tap(i + 3)
    }
}

/// An attack/release follower on a positive signal: `attack` when the input rises, `release` when
/// it falls (one-pole, time constants in ms).
#[derive(Clone, Copy, Default)]
pub struct Follower {
    pub y: f32,
    pub a: f32,
    pub r: f32,
}

impl Follower {
    pub fn set(&mut self, attack_ms: f32, release_ms: f32, sr: f64) {
        self.a = one_pole_coef(attack_ms, sr);
        self.r = one_pole_coef(release_ms, sr);
    }
    #[inline(always)]
    pub fn up(&mut self, x: f32) -> f32 {
        let c = if x > self.y { self.a } else { self.r };
        self.y += (x - self.y) * c;
        self.y = flush(self.y);
        self.y
    }
}

/// Deterministic noise (xorshift), for dither-free effects that need random numbers.
pub struct Rng(u32);
impl Rng {
    pub fn new(seed: u32) -> Rng {
        Rng(seed.max(1))
    }
    #[inline(always)]
    pub fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f32 * (1.0 / 8_388_608.0) - 1.0
    }
}
