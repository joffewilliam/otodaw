//! Tape: a drifting tape speed, soft saturation, the low bump of the playback head and the roll-off
//! of the high end. Each stage is computed from the input; nothing is added when the input is
//! silent (no hiss).
//!
//! Signal path, per channel: wow and flutter (a delay that moves) -> drive (tanh at 16 times 48 kHz)
//! -> head bump (a peak at 70 Hz) -> high roll-off (a 2nd-order low-pass) -> `mix` with the dry
//! signal.
//!
//! - Wow and flutter: the delay is `D0` plus a slow wobble (`wow`, about 0.5 Hz, up to 2 ms at depth
//!   1) and a fast one (`flutter`, about 6.5 and 11 Hz, up to 0.12 ms). `D0` is 2.8 ms rounded to
//!   whole frames, so at depth 0 the delay is exact and no sound is smeared. The two wobbles are
//!   sums of two sines, the same left and right, from the start of the sound. They move the pitch
//!   by at most about 0.8 % (wow) and 0.5 % (flutter) at depth 1. The moving delay is read with
//!   six-point Lagrange interpolation (-0.2 dB at 10 kHz, -1.4 dB at 15 kHz at a half-frame
//!   position, against -0.5 and -2.5 dB for the Catmull-Rom read it replaced).
//! - Drive: `tanh(g x) / g`, `g = 10^(drive / 20)`. Quiet sounds keep their level; loud peaks are held
//!   to `1 / g`. The harmonics are odd ones (3rd, 5th, ...), and rise with the drive.
//! - Head bump: a +`bump` dB peak at 70 Hz, Q 0.8.
//! - Roll-off: a Butterworth low-pass at `rolloff`.
//!
//! Latency: `D0` plus the oversampler's, fixed (it does not change with the settings); the dry
//! signal in the mix is delayed by the same amount.

use crate::biquad::{rbj, Coef, Kind, State};
use crate::common::{flush, Bank, Core, Fx, PDef, Ring};
use crate::oversample::Oversampler;
use engine::device::{ProcessCtx, Tail};
use std::f64::consts::PI;

pub const DRIVE: usize = 0;
pub const WOW: usize = 1;
pub const FLUTTER: usize = 2;
pub const BUMP: usize = 3;
pub const ROLLOFF: usize = 4;
pub const MIX: usize = 5;

static DEFS: [PDef; 6] = [
    PDef::new("drive", "dB", 0.0, 24.0, 6.0),
    PDef::new("wow", "frac", 0.0, 1.0, 0.2),
    PDef::new("flutter", "frac", 0.0, 1.0, 0.2),
    PDef::new("bump", "dB", 0.0, 6.0, 2.0),
    PDef::new("rolloff", "Hz", 1000.0, 20000.0, 14000.0).log(),
    PDef::new("mix", "frac", 0.0, 1.0, 1.0),
];

const D0_S: f64 = 2.8e-3;
const WOW_S: f64 = 2.0e-3;
const FLUTTER_S: f64 = 0.12e-3;
const BUMP_HZ: f64 = 70.0;
const BUMP_Q: f64 = 0.8;

pub struct TapeCore {
    sr: f64,
    max_block: usize,
    factor: usize,
    os: Option<Oversampler>,
    d0: usize,
    lat: usize,
    ring: [Ring; 2],
    dry: [Ring; 2],
    g: Vec<f32>,
    mixv: Vec<f32>,
    dry_l: Vec<f32>,
    dry_r: Vec<f32>,
    bump_c: Vec<Coef>,
    roll_c: Vec<Coef>,
    t: f64,
    bump: Coef,
    roll: Coef,
    bump_s: [State; 2],
    roll_s: [State; 2],
}

impl Core for TapeCore {
    const NAME: &'static str = "Tape";
    const TAG: [u8; 4] = *b"DTPE";
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        TapeCore {
            sr: 48000.0,
            max_block: 0,
            factor: 1,
            os: None,
            d0: 0,
            lat: 0,
            ring: [Ring::new(8), Ring::new(8)],
            dry: [Ring::new(8), Ring::new(8)],
            g: vec![],
            mixv: vec![],
            dry_l: vec![],
            dry_r: vec![],
            bump_c: vec![],
            roll_c: vec![],
            t: 0.0,
            bump: Coef::THRU,
            roll: Coef::THRU,
            bump_s: [State::default(); 2],
            roll_s: [State::default(); 2],
        }
    }
    fn prepare(&mut self, sr: f64, max_block: usize, _bank: &Bank) {
        self.sr = sr;
        self.max_block = max_block;
        self.factor = Oversampler::factor_for(16, sr);
        let os = Oversampler::new(self.factor, sr, max_block);
        self.d0 = (D0_S * sr).round() as usize;
        self.lat = self.d0 + os.latency().round() as usize;
        self.os = Some(os);
        let reach = ((WOW_S + FLUTTER_S) * sr).ceil() as usize + 8;
        self.ring = [Ring::new(self.d0 + reach), Ring::new(self.d0 + reach)];
        self.dry = [Ring::new(self.lat + 4), Ring::new(self.lat + 4)];
        self.g = vec![1.0; max_block];
        self.mixv = vec![1.0; max_block];
        self.dry_l = vec![0.0; max_block];
        self.dry_r = vec![0.0; max_block];
        self.bump_c = vec![Coef::THRU; max_block];
        self.roll_c = vec![Coef::THRU; max_block];
    }
    fn latency(&self, _bank: &Bank) -> u32 {
        self.lat as u32
    }
    fn tail(&self, _bank: &Bank) -> Tail {
        Tail::Frames(self.lat as u64 + (self.sr * 0.05) as u64)
    }
    fn reset(&mut self) {
        if let Some(o) = &mut self.os {
            o.reset();
        }
        for r in self.ring.iter_mut().chain(self.dry.iter_mut()) {
            r.clear();
        }
        self.t = 0.0;
        self.bump_s = [State::default(); 2];
        self.roll_s = [State::default(); 2];
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let Some(os) = self.os.as_mut() else { return };
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let mut start = 0;
        while start < ctx.frames {
            let n = (ctx.frames - start).min(self.max_block);
            // 1. wow and flutter, and the drive gain for each frame
            for k in 0..n {
                let i = start + k;
                bank.frame(i, &mut blk);
                if bank.is_dirty(BUMP) {
                    self.bump = rbj(Kind::Bell, BUMP_HZ, bank.get(BUMP) as f64, BUMP_Q, self.sr);
                }
                if bank.is_dirty(ROLLOFF) {
                    self.roll = rbj(Kind::LowPass, bank.get(ROLLOFF) as f64, 0.0, std::f64::consts::FRAC_1_SQRT_2, self.sr);
                }
                bank.clean();
                self.bump_c[k] = self.bump;
                self.roll_c[k] = self.roll;
                self.mixv[k] = bank.get(MIX);
                self.g[k] = (bank.get(DRIVE) * 0.115_129_25).exp();
                let t = self.t;
                let wow = 0.7 * (2.0 * PI * 0.55 * t).sin() + 0.3 * (2.0 * PI * 0.83 * t + 1.0).sin();
                let flutter = 0.6 * (2.0 * PI * 6.5 * t).sin() + 0.4 * (2.0 * PI * 11.3 * t + 2.0).sin();
                self.t += 1.0 / self.sr;
                if self.t > 1.0e4 {
                    self.t = 0.0;
                }
                let dev = (bank.get(WOW) as f64 * WOW_S * wow + bank.get(FLUTTER) as f64 * FLUTTER_S * flutter) * self.sr;
                let d = (self.d0 as f64 + dev) as f32;
                self.dry[0].push(il[i]);
                self.dry[1].push(ir[i]);
                self.dry_l[k] = self.dry[0].tap(self.lat);
                self.dry_r[k] = self.dry[1].tap(self.lat);
                self.ring[0].push(il[i]);
                self.ring[1].push(ir[i]);
                ol[i] = self.ring[0].read_lag6(d);
                or[i] = self.ring[1].read_lag6(d);
            }
            // 2. drive, oversampled
            let g = &self.g;
            let f = self.factor;
            os.process(&mut ol[start..start + n], &mut or[start..start + n], |a, b| {
                for (j, (x, y)) in a.iter_mut().zip(b.iter_mut()).enumerate() {
                    let gk = g[j / f];
                    *x = (*x * gk).tanh() / gk;
                    *y = (*y * gk).tanh() / gk;
                }
            });
            // 3. head bump, roll-off and mix
            for k in 0..n {
                let i = start + k;
                let (mut l, mut r) = (ol[i] as f64, or[i] as f64);
                l = self.roll_s[0].run(&self.roll_c[k], self.bump_s[0].run(&self.bump_c[k], l));
                r = self.roll_s[1].run(&self.roll_c[k], self.bump_s[1].run(&self.bump_c[k], r));
                let (dl, dr) = (self.dry_l[k], self.dry_r[k]);
                let m = self.mixv[k];
                ol[i] = flush(dl + (l as f32 - dl) * m);
                or[i] = flush(dr + (r as f32 - dr) * m);
            }
            start += n;
        }
    }
}

pub type TapeFx = Fx<TapeCore>;
