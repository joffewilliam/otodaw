//! Channel vocoder. The carrier is the track's own sound (the effect's input); the modulator is the
//! side-chain key (a second track, set with `sidechain <track> from <key>`; with no key the input is
//! its own modulator). Both go through the same bank of `bands` band-pass filters (4th order, equal
//! width on a log scale from `low` to `high`); the level of each modulator band, followed with
//! `attack` and `release`, scales the same band of the carrier, and the bands are added. The
//! modulator is the mono sum of its two channels; the carrier keeps its stereo.
//!
//! The level of a band is the follower of the rectified band times pi/2 (the amplitude of a sine in
//! the band). `sibilance` adds noise above 6 kHz that follows the level of the modulator's own
//! highs, so consonants that no band passes still come through. `gain` is the output gain: a vocoder
//! multiplies two signals, so the output is quieter than either. `mix` cross-fades the carrier (dry)
//! and the vocoded sound.

use crate::biquad::{Coef, State};
use crate::common::{flush, Bank, Core, Fx, PDef, Follower, Rng};
use engine::device::{ProcessCtx, Tail};

pub const BANDS: usize = 0;
pub const LOW: usize = 1;
pub const HIGH: usize = 2;
pub const ATTACK: usize = 3;
pub const RELEASE: usize = 4;
pub const SIBILANCE: usize = 5;
pub const GAIN: usize = 6;
pub const MIX: usize = 7;

pub const MAX_BANDS: usize = 32;

static DEFS: [PDef; 8] = [
    PDef::new("bands", "", 4.0, 32.0, 16.0).stepped(29),
    PDef::new("low", "Hz", 50.0, 500.0, 100.0).log(),
    PDef::new("high", "Hz", 2000.0, 16000.0, 8000.0).log(),
    PDef::new("attack", "ms", 0.5, 50.0, 3.0).log(),
    PDef::new("release", "ms", 5.0, 500.0, 40.0).log(),
    PDef::new("sibilance", "frac", 0.0, 1.0, 0.25),
    PDef::new("gain", "dB", -12.0, 30.0, 18.0),
    PDef::new("mix", "frac", 0.0, 1.0, 1.0),
];

/// The corner of the sibilance high-pass.
const SIB_HZ: f64 = 6000.0;

/// A band-pass section with unit gain at the centre (RBJ, constant 0 dB peak).
fn bandpass(f: f64, q: f64, sr: f64) -> Coef {
    let w = 2.0 * std::f64::consts::PI * f.clamp(5.0, sr * 0.45) / sr;
    let al = w.sin() / (2.0 * q);
    let a0 = 1.0 + al;
    Coef { b0: al / a0, b1: 0.0, b2: -al / a0, a1: -2.0 * w.cos() / a0, a2: (1.0 - al) / a0 }
}

fn highpass(f: f64, sr: f64) -> Coef {
    let w = 2.0 * std::f64::consts::PI * f.min(sr * 0.45) / sr;
    let al = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
    let cw = w.cos();
    let a0 = 1.0 + al;
    Coef { b0: (1.0 + cw) / 2.0 / a0, b1: -(1.0 + cw) / a0, b2: (1.0 + cw) / 2.0 / a0, a1: -2.0 * cw / a0, a2: (1.0 - al) / a0 }
}

/// Centre frequencies of `n` bands from `low` to `high`, and the Q that makes neighbours meet at
/// their edges.
pub fn band_centres(n: usize, low: f64, high: f64) -> (Vec<f64>, f64) {
    let r = (high / low).powf(1.0 / n as f64);
    let centres = (0..n).map(|i| low * r.powf(i as f64 + 0.5)).collect();
    (centres, 1.0 / (r.sqrt() - 1.0 / r.sqrt()))
}

#[derive(Clone, Copy, Default)]
struct Pair {
    a: State,
    b: State,
}

impl Pair {
    #[inline(always)]
    fn run(&mut self, c: &Coef, x: f64) -> f64 {
        let y = self.a.run(c, x);
        self.b.run(c, y)
    }
}

pub struct VocoderCore {
    sr: f64,
    n: usize,
    coef: [Coef; MAX_BANDS],
    modulator: [Pair; MAX_BANDS],
    carrier: [[Pair; MAX_BANDS]; 2],
    env: [Follower; MAX_BANDS],
    hp_coef: Coef,
    sib_hp: [State; 2],
    sib_env: Follower,
    noise_hp: State,
    rng: Rng,
}

impl VocoderCore {
    fn design(&mut self, n: usize, low: f64, high: f64) {
        let high = high.max(low * 2.0);
        let n = n.clamp(1, MAX_BANDS);
        // no allocation: this runs on the audio thread when a parameter moves
        let r = (high / low).powf(1.0 / n as f64);
        let q = 1.0 / (r.sqrt() - 1.0 / r.sqrt());
        self.n = n;
        for k in 0..n {
            self.coef[k] = bandpass(low * r.powf(k as f64 + 0.5), q, self.sr);
        }
    }
}

impl Core for VocoderCore {
    const NAME: &'static str = "Vocoder";
    const TAG: [u8; 4] = *b"DVOC";
    const SIDECHAIN: bool = true;
    fn defs() -> &'static [PDef] {
        &DEFS
    }
    fn create() -> Self {
        VocoderCore {
            sr: 48000.0,
            n: 16,
            coef: [Coef::THRU; MAX_BANDS],
            modulator: [Pair::default(); MAX_BANDS],
            carrier: [[Pair::default(); MAX_BANDS]; 2],
            env: [Follower::default(); MAX_BANDS],
            hp_coef: Coef::THRU,
            sib_hp: [State::default(); 2],
            sib_env: Follower::default(),
            noise_hp: State::default(),
            rng: Rng::new(12345),
        }
    }
    fn prepare(&mut self, sr: f64, _max_block: usize, _bank: &Bank) {
        self.sr = sr;
        self.hp_coef = highpass(SIB_HZ, sr);
        self.sib_env.set(2.0, 25.0, sr);
    }
    fn tail(&self, bank: &Bank) -> Tail {
        // the carrier's bands ring a little and the level follower lets go over its release
        Tail::Frames(((bank.target(RELEASE) * 6.0 * 0.001 + 0.05) * self.sr) as u64)
    }
    fn reset(&mut self) {
        self.modulator = [Pair::default(); MAX_BANDS];
        self.carrier = [[Pair::default(); MAX_BANDS]; 2];
        for e in self.env.iter_mut() {
            e.y = 0.0;
        }
        self.sib_hp = [State::default(); 2];
        self.sib_env.y = 0.0;
        self.noise_hp = State::default();
        self.rng = Rng::new(12345);
    }
    fn process(&mut self, ctx: ProcessCtx<'_>, bank: &mut Bank) {
        let mut blk = bank.block(ctx.events, ctx.automation);
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        let key = ctx.sidechain;
        let tau = std::f64::consts::FRAC_PI_2 as f32;
        for i in 0..ctx.frames {
            bank.frame(i, &mut blk);
            if bank.dirty_any() {
                if bank.is_dirty(BANDS) || bank.is_dirty(LOW) || bank.is_dirty(HIGH) {
                    self.design(bank.get(BANDS).round() as usize, bank.get(LOW) as f64, bank.get(HIGH) as f64);
                }
                if bank.is_dirty(ATTACK) || bank.is_dirty(RELEASE) {
                    let (a, r) = (bank.get(ATTACK), bank.get(RELEASE));
                    for e in self.env.iter_mut() {
                        e.set(a, r, self.sr);
                    }
                }
                bank.clean();
            }
            let (cl, cr) = (il[i], ir[i]);
            let m = match key {
                Some(k) => 0.5 * (k[0][i] + k[1][i]),
                None => 0.5 * (cl + cr),
            } as f64;
            let mut out = [0f64; 2];
            for b in 0..self.n {
                let band = self.modulator[b].run(&self.coef[b], m) as f32;
                let e = self.env[b].up(band.abs()) * tau;
                out[0] += self.carrier[0][b].run(&self.coef[b], cl as f64) * e as f64;
                out[1] += self.carrier[1][b].run(&self.coef[b], cr as f64) * e as f64;
            }
            // sibilance: noise above 6 kHz at the level of the modulator's highs
            let hi = self.sib_hp[0].run(&self.hp_coef, m);
            let hi = self.sib_hp[1].run(&self.hp_coef, hi) as f32;
            let s = self.sib_env.up(hi.abs()) * tau;
            let hiss = self.noise_hp.run(&self.hp_coef, self.rng.next_f32() as f64) as f32;
            let sib = (hiss * s * bank.get(SIBILANCE)) as f64;
            let g = 10f64.powf(bank.get(GAIN) as f64 / 20.0);
            let mix = bank.get(MIX);
            let wl = ((out[0] + sib) * g) as f32;
            let wr = ((out[1] + sib) * g) as f32;
            ol[i] = flush(cl * (1.0 - mix) + wl * mix);
            or[i] = flush(cr * (1.0 - mix) + wr * mix);
        }
    }
}

pub type VocoderFx = Fx<VocoderCore>;
