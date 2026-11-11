//! An acoustic drum kit and a cowbell.
//!
//! Drums (kick, snare, tom): the head's modes as tuned decaying sines whose pitch starts sharp
//! on a hard hit and settles (the head tightens while it is stretched), a short burst for the
//! beater or stick, and for the snare the wires: noise that follows the head and dies with it.
//! Cymbals (hi-hat, crash): many inharmonic modes spread the way a plate's are, with higher
//! modes dying sooner, plus bands of noise for the thousands of modes too dense to tell apart;
//! on a loud hit the high bands swell in after the stroke, as a real cymbal's energy climbs.
//! The hi-hat is one pair of cymbals: closing it shortens every mode, so a closed hit or the
//! pedal chokes an open one. The cowbell is sixteen modes of a folded steel shell: a close group
//! of low ones that gives it its beat, and short high ones for the clank.
//!
//! Mode frequencies, levels, decay times and noise balance are fitted to recordings (see
//! `examples/measure_percussion_keys.rs`). General MIDI keys: 35/36 kick, 38/40 snare, 42 closed hi-hat, 44 pedal
//! hi-hat, 46 open hi-hat, 45 tom, 49/57 crash, 56 cowbell.

use super::common::{db, decay_per_frame, one_pole, Bank, Generated, Model, Svf};
use crate::params::Params;
use crate::util::{pan_gains, Rng};

/// Parameter ids of the drum kit.
pub mod p {
    pub const LEVEL: u32 = 0;
    pub const STICK: u32 = 1;
    pub const KICK_LEVEL: u32 = 2;
    pub const KICK_TUNE: u32 = 3;
    pub const KICK_DECAY: u32 = 4;
    pub const KICK_BEATER: u32 = 5;
    pub const SNARE_LEVEL: u32 = 6;
    pub const SNARE_TUNE: u32 = 7;
    pub const SNARE_DECAY: u32 = 8;
    pub const SNARE_WIRES: u32 = 9;
    pub const SNARE_TENSION: u32 = 10;
    pub const HAT_LEVEL: u32 = 11;
    pub const HAT_SIZE: u32 = 12;
    pub const HAT_TIGHTNESS: u32 = 13;
    pub const HAT_OPEN_DECAY: u32 = 14;
    pub const TOM_LEVEL: u32 = 15;
    pub const TOM_TUNE: u32 = 16;
    pub const TOM_DECAY: u32 = 17;
    pub const CRASH_LEVEL: u32 = 18;
    pub const CRASH_SIZE: u32 = 19;
    pub const CRASH_THICKNESS: u32 = 20;
    pub const COWBELL_LEVEL: u32 = 21;
    pub const COWBELL_TUNE: u32 = 22;
    pub const COWBELL_DECAY: u32 = 23;
    pub const WIDTH: u32 = 24;
}

/// One head mode: frequency (Hz), level (dB), decay time (s), and how much of the pitch drop
/// it follows (1 the whole of it).
type HeadMode = (f32, f32, f32, f32);

/// A drum: head modes with a pitch that settles after the hit, and a burst for the stick.
#[derive(Clone)]
struct Drum<const N: usize> {
    bank: Bank<N>,
    hz: [f32; N],
    t60: [f32; N],
    follow: [f32; N],
    /// How far above its resting pitch the head is now (a ratio minus 1), and its fall a
    /// control step.
    sharp: f32,
    sharp_decay: f32,
    /// Energy a soft beater is still giving each mode, and the frames of contact left and in all.
    pending: [f32; N],
    contact_left: u32,
    contact: u32,
    click: f32,
    click_decay: f32,
    click_filter: Svf,
    active: bool,
}

impl<const N: usize> Drum<N> {
    fn new() -> Drum<N> {
        Drum { bank: Bank::default(), hz: [0.0; N], t60: [0.1; N], follow: [0.0; N], sharp: 0.0, sharp_decay: 0.9, pending: [0.0; N], contact_left: 0, contact: 1, click: 0.0, click_decay: 0.9, click_filter: Svf::default(), active: false }
    }

    /// `tilt`: dB added to a mode for each octave it lies above the first (loud, hard hits
    /// are brighter). `sharp`: how sharp the head starts; `settle`: seconds for that to fall
    /// to a thousandth. `contact`: seconds the beater stays on the head (0 for a stick); modes
    /// too fast for it get their energy at once, as the slap of the beater.
    #[allow(clippy::too_many_arguments)]
    fn hit(&mut self, modes: &[HeadMode], tune: f32, decay: f32, amp: f32, tilt: f32, sharp: f32, settle: f32, contact: f32, sr: f32) {
        if self.contact_left > 0 {
            for k in 0..N {
                self.bank.strike(k, self.pending[k] * self.contact_left as f32 / self.contact as f32);
            }
        }
        self.contact = ((contact * sr) as u32).max(1);
        self.contact_left = if contact > 0.0 { self.contact } else { 0 };
        self.pending = [0.0; N];
        self.sharp = self.sharp.max(sharp);
        self.sharp_decay = decay_per_frame(settle, sr / crate::params::CONTROL as f32);
        let f0 = modes[0].0;
        let sign = 1.0;
        for (k, m) in modes.iter().enumerate().take(N) {
            self.hz[k] = m.0 * tune;
            self.t60[k] = m.2 * decay;
            self.follow[k] = m.3;
            self.bank.tune(k, self.hz[k] * (1.0 + self.sharp * m.3), self.t60[k], sr);
            let a = sign * amp * db(m.1 + tilt * (m.0 / f0).log2());
            if contact > 0.0 && self.hz[k] * contact < 0.8 {
                self.pending[k] = a;
            } else {
                self.bank.strike(k, a);
            }
        }
        self.active = true;
    }

    fn burst(&mut self, amp: f32, hz: f32, q: f32, seconds: f32, sr: f32) {
        if self.click < 1e-6 {
            self.click_filter.clear();
        }
        self.click_filter.set(hz, q, sr);
        self.click += amp;
        self.click_decay = decay_per_frame(seconds, sr);
    }

    /// A control step: let the pitch settle; false once the drum is silent.
    fn control(&mut self, sr: f32) -> f32 {
        if self.sharp > 1e-4 {
            self.sharp *= self.sharp_decay;
            for k in 0..N {
                if self.follow[k] > 0.0 {
                    self.bank.tune(k, self.hz[k] * (1.0 + self.sharp * self.follow[k]), self.t60[k], sr);
                }
            }
        }
        let level = self.bank.settle();
        if level < 2e-6 && self.click < 2e-6 && self.contact_left == 0 {
            self.active = false;
            self.click = 0.0;
        }
        level
    }

    #[inline]
    fn tick(&mut self, rng: &mut Rng) -> f32 {
        if self.contact_left > 0 {
            let t = (self.contact - self.contact_left) as f32 + 0.5;
            let w = (1.0 - (std::f32::consts::TAU * t / self.contact as f32).cos()) / self.contact as f32;
            for k in 0..N {
                self.bank.re[k] += self.pending[k] * w;
            }
            self.contact_left -= 1;
        }
        let mut s = self.bank.tick();
        if self.click > 1e-7 {
            let (_, band, _) = self.click_filter.tick(rng.bipolar() * self.click);
            s += band;
            self.click *= self.click_decay;
        }
        s
    }

    fn clear(&mut self) {
        self.bank.clear();
        self.click = 0.0;
        self.contact_left = 0;
        self.sharp = 0.0;
        self.click_filter.clear();
        self.active = false;
    }
}

/// A band of noise with its own swell and decay.
#[derive(Clone, Copy, Default)]
struct NoiseBand {
    filter: Svf,
    /// What the level is heading for (falls at `decay`), and the level now (follows at `rise`).
    target: f32,
    level: f32,
    decay: f32,
    rise: f32,
}

impl NoiseBand {
    #[inline]
    fn tick(&mut self, white: f32) -> f32 {
        self.level += (self.target - self.level) * self.rise;
        self.target *= self.decay;
        let (_, band, _) = self.filter.tick(white * self.level);
        band
    }
}

/// What makes a cymbal: where its modes lie, how loud and how long by frequency, and its noise.
struct CymbalSpec {
    /// Modes spread from `lo` to `hi` Hz, the first `low_share` of them (by count) under `split`.
    lo: f32,
    split: f32,
    hi: f32,
    low_share: f32,
    /// (Hz, dB): level of a mode by frequency for a loud hit.
    levels: &'static [(f32, f32)],
    /// (Hz, s): decay time by frequency when ringing free.
    decays: &'static [(f32, f32)],
    /// Noise bands: centre Hz, Q, level dB, decay s (ringing free), swell s.
    noise: [(f32, f32, f32, f32, f32); 3],
    seed: u32,
}

#[derive(Clone)]
struct Cymbal<const N: usize> {
    bank: Bank<N>,
    hz: [f32; N],
    gain: [f32; N],
    t60: [f32; N],
    noise: [NoiseBand; 3],
    /// The tick of the stick on the metal: a few milliseconds of noise.
    stick: f32,
    stick_decay: f32,
    active: bool,
}

impl<const N: usize> Cymbal<N> {
    fn new() -> Cymbal<N> {
        Cymbal { bank: Bank::default(), hz: [0.0; N], gain: [0.0; N], t60: [1.0; N], noise: [NoiseBand::default(); 3], stick: 0.0, stick_decay: 0.9, active: false }
    }

    /// Lay out the modes for this size (`pitch` scales every frequency) and brightness (dB an
    /// octave above 1 kHz added to the levels).
    fn build(&mut self, spec: &CymbalSpec, pitch: f32, sr: f32) {
        let mut rng = Rng::new(spec.seed);
        let low = ((N as f32 * spec.low_share) as usize).min(N);
        for k in 0..N {
            let jitter = rng.unit();
            let f = if k < low {
                // even steps of pitch through the low part
                spec.lo * (spec.split / spec.lo).powf((k as f32 + jitter) / low as f32)
            } else {
                // even steps of frequency above it, as a plate's modes lie
                spec.split + (spec.hi - spec.split) * ((k - low) as f32 + jitter) / (N - low) as f32
            };
            self.hz[k] = f * pitch;
            self.gain[k] = db(super::common::lerp_table(spec.levels, f)) * (0.6 + 0.8 * rng.unit());
            self.t60[k] = super::common::lerp_table(spec.decays, f) * (0.7 + 0.6 * rng.unit());
        }
        for (b, n) in self.noise.iter_mut().zip(spec.noise.iter()) {
            b.filter.set((n.0 * pitch).min(0.45 * sr), n.1, sr);
        }
    }

    /// Set every decay: `ring` scales the free decay times; `stop` is the decay time a closed
    /// hi-hat leaves a mode at 6 kHz (higher modes less, lower ones more; infinite when open).
    fn damp(&mut self, spec: &CymbalSpec, ring: f32, stop: f32, sr: f32) {
        let held = |f: f32, free: f32| {
            if stop.is_finite() {
                1.0 / (1.0 / (free * ring) + 1.0 / (stop * (6000.0 / f.max(200.0)).powf(0.15)))
            } else {
                free * ring
            }
        };
        for k in 0..N {
            self.bank.tune(k, self.hz[k], held(self.hz[k], self.t60[k]), sr);
        }
        for (b, n) in self.noise.iter_mut().zip(spec.noise.iter()) {
            b.decay = decay_per_frame(held(n.0, n.3), sr);
        }
    }

    /// `bright`: dB an octave (above 1 kHz) on top of the table; `noise`: gain on the noise;
    /// `low`: gain on the modes under 2 kHz (pressed-together hi-hats lose them); `swell`: how
    /// long the noise takes to come in, against the table.
    #[allow(clippy::too_many_arguments)]
    fn hit(&mut self, spec: &CymbalSpec, amp: f32, bright: f32, noise: f32, low: f32, swell: f32, sr: f32, rng: &mut Rng) {
        for k in 0..N {
            let oct = (self.hz[k] / 1000.0).max(0.25).log2();
            let sign = if rng.next_u32() & 1 == 0 { 1.0 } else { -1.0 };
            if self.hz[k] < 0.45 * sr {
                let g = if self.hz[k] < 2000.0 { low } else { 1.0 };
                self.bank.strike(k, sign * amp * g * self.gain[k] * db(bright * oct));
            }
        }
        for (i, (b, n)) in self.noise.iter_mut().zip(spec.noise.iter()).enumerate() {
            let oct = (n.0 / 1000.0).log2();
            let a = amp * noise * db(n.2 + bright * oct);
            b.target += a;
            // the tick of the stick is there at once
            b.level += 0.6 * a;
            // the highest band swells in last
            b.rise = one_pole(1.0 / (std::f32::consts::TAU * (n.4 * swell * (1.0 + i as f32 * 0.5)).max(0.0002)), sr);
        }
        self.stick += 8.0 * amp * db(bright * 3.0);
        self.stick_decay = decay_per_frame(0.004, sr);
        self.active = true;
    }

    fn control(&mut self) -> f32 {
        let level = self.bank.settle();
        let noise = self.noise.iter().fold(0f32, |m, b| m.max(b.target).max(b.level));
        if level < 2e-6 && noise < 2e-6 && self.stick < 2e-6 {
            self.active = false;
            self.stick = 0.0;
            for b in &mut self.noise {
                b.target = 0.0;
                b.level = 0.0;
                b.filter.clear();
            }
        }
        level.max(noise)
    }

    #[inline]
    fn tick(&mut self, rng: &mut Rng) -> f32 {
        let mut s = self.bank.tick();
        let white = rng.bipolar();
        for b in &mut self.noise {
            s += b.tick(white);
        }
        if self.stick > 1e-7 {
            s += rng.bipolar() * self.stick;
            self.stick *= self.stick_decay;
        }
        s
    }

    fn clear(&mut self) {
        self.bank.clear();
        for b in &mut self.noise {
            b.target = 0.0;
            b.level = 0.0;
            b.filter.clear();
        }
        self.stick = 0.0;
        self.active = false;
    }
}

// The fitted tables. Kick, snare and tom: head modes of a 24 inch kick, a 14 inch snare and a
// 14 inch tom. The first kick mode is the thump of the stroke (short, the full pitch drop).
const KICK: [HeadMode; 6] = [(100.0, 0.0, 0.1, 1.0), (108.0, -19.0, 0.36, 0.3), (145.0, -26.0, 0.7, 0.2), (176.0, -28.0, 0.4, 0.2), (281.0, -28.0, 0.18, 0.0), (522.0, -32.0, 0.11, 0.0)];
const SNARE: [HeadMode; 7] = [(191.0, -8.0, 0.36, 1.0), (270.0, -2.0, 0.21, 1.0), (320.0, 0.0, 0.22, 0.7), (369.0, -1.0, 0.28, 0.5), (475.0, -9.0, 0.18, 0.3), (565.0, -3.0, 0.06, 0.2), (119.0, -8.0, 0.55, 0.0)];
const TOM: [HeadMode; 7] = [(95.5, 0.0, 1.8, 1.0), (178.0, 0.0, 0.58, 0.8), (204.0, -1.0, 0.21, 0.6), (320.0, -6.0, 0.2, 0.4), (405.0, -14.0, 1.6, 0.0), (490.0, -10.0, 0.12, 0.2), (610.0, -8.0, 0.2, 0.2)];
/// (ratio to the main mode, dB, decay s): a cowbell with its main mode at 696 Hz.
const COWBELL: [(f32, f32, f32); COWBELL_MODES] = [
    (0.914, -7.5, 0.5),
    (1.0, 0.0, 0.52),
    (1.075, -4.1, 0.54),
    (1.117, -9.9, 0.54),
    (1.963, -10.0, 0.24),
    (2.45, -11.0, 0.21),
    (2.65, -8.0, 0.27),
    (2.709, 2.5, 0.08),
    (3.167, 1.5, 0.06),
    (3.29, -9.0, 0.37),
    (4.07, -11.0, 0.27),
    (4.95, -2.0, 0.13),
    (6.59, -11.0, 0.11),
    (6.727, -0.4, 0.08),
    (6.88, 3.0, 0.07),
    (8.61, -5.0, 0.07),
];
const COWBELL_MODES: usize = 16;
pub const COWBELL_HZ: f32 = 696.0;

const HAT: CymbalSpec = CymbalSpec {
    lo: 300.0,
    split: 3000.0,
    hi: 13000.0,
    low_share: 0.25,
    levels: &[(300.0, -14.0), (560.0, -2.0), (700.0, -8.0), (1000.0, -16.0), (2400.0, -8.0), (3000.0, -8.0), (4800.0, -4.0), (5500.0, -3.0), (7000.0, -2.0), (10000.0, -5.0), (13000.0, -14.0)],
    decays: &[(300.0, 1.5), (700.0, 1.5), (1200.0, 5.0), (3000.0, 9.0), (4500.0, 8.0), (6000.0, 2.0), (10000.0, 0.7), (13000.0, 0.4)],
    noise: [(4500.0, 0.9, -10.0, 1.5, 0.002), (7500.0, 0.9, -6.0, 0.8, 0.003), (11000.0, 0.9, -6.0, 0.5, 0.004)],
    seed: 14,
};

const CRASH: CymbalSpec = CymbalSpec {
    lo: 250.0,
    split: 2500.0,
    hi: 14000.0,
    low_share: 0.3,
    levels: &[(250.0, -12.0), (470.0, 0.0), (700.0, -8.0), (1500.0, -11.0), (3300.0, -8.0), (6000.0, -5.0), (9000.0, -6.0), (14000.0, -12.0)],
    decays: &[(250.0, 0.8), (700.0, 0.6), (1000.0, 4.0), (1500.0, 15.0), (3000.0, 11.0), (6000.0, 2.6), (10000.0, 0.8), (14000.0, 0.5)],
    noise: [(3500.0, 0.8, -6.0, 2.0, 0.004), (6500.0, 0.8, -3.0, 0.9, 0.008), (10500.0, 0.8, -2.0, 0.5, 0.012)],
    seed: 17,
};

const HAT_MODES: usize = 48;
const CRASH_MODES: usize = 80;

/// The cowbell's sound: used by the kit and by the cowbell instrument.
#[derive(Clone)]
pub struct CowbellVoice {
    bank: Bank<COWBELL_MODES>,
    click: f32,
    click_decay: f32,
    click_filter: Svf,
    /// Decay time of each mode as last set.
    t60: [f32; COWBELL_MODES],
    pub active: bool,
    pub level: f32,
}

impl CowbellVoice {
    pub fn new() -> CowbellVoice {
        CowbellVoice { bank: Bank::default(), click: 0.0, click_decay: 0.9, click_filter: Svf::default(), t60: [1.0; COWBELL_MODES], active: false, level: 0.0 }
    }

    /// `hz`: the main mode. `decay` scales the ring (a hand on the bell shortens it). `stick`:
    /// 0 a soft beater, 1 a hard stick.
    pub fn hit(&mut self, hz: f32, decay: f32, velocity: f32, stick: f32, sr: f32) {
        let amp = 0.06 * velocity.powf(1.5);
        // a soft beater leaves the upper modes out
        let reach = 9000.0 * (6.0f32).powf(stick * 2.0 - 1.2);
        for (k, m) in COWBELL.iter().enumerate() {
            let f = hz * m.0;
            // upper modes shorten faster than the low pair when the bell is damped
            let t = m.2 * decay.powf(if k < 2 { 1.0 } else { 0.6 });
            self.t60[k] = t;
            self.bank.tune(k, f, t, sr);
            if f < 0.45 * sr {
                let reach_gain = 1.0 / (1.0 + (f / reach) * (f / reach));
                let top = 1.0 / (1.0 + (hz / reach) * (hz / reach));
                // the four close low modes start against each other in turn, so the ring swells
                // in over a few milliseconds as they drift apart (the recordings show that
                // slow start); the modes above start together
                let sign = if k < 4 && k % 2 == 0 { -1.0 } else { 1.0 };
                self.bank.strike(k, sign * amp * db(m.1) * (reach_gain / top).clamp(0.0, 1.0));
            }
        }
        // the stick on the steel: a loud hit starts with a hard clack
        if self.click < 1e-6 {
            self.click_filter.clear();
        }
        self.click_filter.set((hz * 5.0).min(0.4 * sr), 0.6, sr);
        self.click += amp * (0.2 + 1.8 * stick) * velocity * velocity * 1.5;
        self.click_decay = decay_per_frame(0.03, sr);
        self.active = true;
        self.level = self.level.max(amp);
    }

    pub fn control(&mut self) {
        self.level = self.bank.settle();
        if self.level < 2e-6 && self.click < 2e-6 {
            self.active = false;
            self.click = 0.0;
        }
    }

    #[inline]
    pub fn tick(&mut self, rng: &mut Rng) -> f32 {
        let mut s = self.bank.tick();
        if self.click > 1e-7 {
            let (_, band, high) = self.click_filter.tick(rng.bipolar() * self.click);
            let _ = high;
            s += band;
            self.click *= self.click_decay;
        }
        s
    }

    pub fn clear(&mut self) {
        self.bank.clear();
        self.click = 0.0;
        self.click_filter.clear();
        self.active = false;
        self.level = 0.0;
    }

    /// Stop within `seconds`.
    pub fn stop(&mut self, hz: f32, seconds: f32, sr: f32) {
        for (k, m) in COWBELL.iter().enumerate() {
            self.t60[k] = m.2.min(seconds);
            self.bank.tune(k, hz * m.0, self.t60[k], sr);
        }
    }

    /// Move the ringing bell to a main mode at `hz` (pitch bend); it goes on dying away as it was.
    pub fn retune(&mut self, hz: f32, sr: f32) {
        for (k, m) in COWBELL.iter().enumerate() {
            // a mode that has energy stays under the top frequency when a bend raises it
            let f = if hz * m.0 < 0.45 * sr { hz * m.0 } else { (hz * m.0).min(0.449 * sr) };
            self.bank.tune(k, f, self.t60[k], sr);
        }
    }
}

impl Default for CowbellVoice {
    fn default() -> Self {
        CowbellVoice::new()
    }
}

pub struct Kit {
    sr: f32,
    /// Noise for each piece (kick, snare, hi-hat, tom, crash, cowbell): its own, so a piece
    /// sounds the same whatever the others are doing.
    rng: [Rng; 6],
    kick: Drum<6>,
    snare: Drum<7>,
    tom: Drum<7>,
    hat: Cymbal<HAT_MODES>,
    crash: Cymbal<CRASH_MODES>,
    cowbell: CowbellVoice,
    /// Snare wires: noise that follows the head.
    wires: f32,
    wires_decay: f32,
    wires_high: Svf,
    wires_low: Svf,
    hat_open: bool,
    hat_pitch: f32,
    crash_pitch: f32,
    crash_thickness: f32,
    /// Left and right gain of each piece (kick, snare, hat, tom, crash, cowbell), level included.
    gains: [(f32, f32); 6],
}

fn kit_noise() -> [Rng; 6] {
    [Rng::new(99), Rng::new(100), Rng::new(101), Rng::new(102), Rng::new(103), Rng::new(104)]
}

impl Kit {
    pub fn new() -> Kit {
        Kit {
            sr: 48000.0,
            rng: kit_noise(),
            kick: Drum::new(),
            snare: Drum::new(),
            tom: Drum::new(),
            hat: Cymbal::new(),
            crash: Cymbal::new(),
            cowbell: CowbellVoice::new(),
            wires: 0.0,
            wires_decay: 0.999,
            wires_high: Svf::default(),
            wires_low: Svf::default(),
            hat_open: false,
            hat_pitch: 0.0,
            crash_pitch: 0.0,
            crash_thickness: -1.0,
            gains: [(1.0, 1.0); 6],
        }
    }

    fn hat_ring(&self, p: &Params, open: bool) -> (f32, f32) {
        if open {
            (p.cur(p::HAT_OPEN_DECAY).max(0.05), f32::INFINITY)
        } else {
            // tighter: shorter
            (1.0, 2.2 * (0.12f32).powf(p.cur(p::HAT_TIGHTNESS).clamp(0.0, 1.0)))
        }
    }

    fn build_cymbals(&mut self, p: &Params) {
        // a larger cymbal is lower; a thicker one higher
        let hat_pitch = (14.0 / p.cur(p::HAT_SIZE).max(6.0)).powf(1.2);
        if hat_pitch != self.hat_pitch {
            self.hat_pitch = hat_pitch;
            self.hat.build(&HAT, hat_pitch, self.sr);
            let (ring, stop) = self.hat_ring(p, self.hat_open);
            self.hat.damp(&HAT, ring, stop, self.sr);
        }
        let thick = p.cur(p::CRASH_THICKNESS).clamp(0.0, 1.0);
        let crash_pitch = (17.0 / p.cur(p::CRASH_SIZE).max(6.0)).powf(1.2) * (2.0f32).powf((thick - 0.4) * 0.5);
        if crash_pitch != self.crash_pitch || thick != self.crash_thickness {
            self.crash_pitch = crash_pitch;
            self.crash_thickness = thick;
            self.crash.build(&CRASH, crash_pitch, self.sr);
            // heavier metal rings longer
            self.crash.damp(&CRASH, 0.6 + thick, f32::INFINITY, self.sr);
        }
    }
}

impl Default for Kit {
    fn default() -> Self {
        Kit::new()
    }
}

impl Model for Kit {
    const NAME: &'static str = "Drum kit";
    const TAG: [u8; 4] = *b"GKit";
    const TAIL: f64 = 12.0;

    fn define(p: &mut Params) {
        p.add("Level", "dB", -24.0, 12.0, 0.0);
        p.add("Stick hardness", "", 0.0, 1.0, 0.6);
        p.add("Kick level", "dB", -24.0, 12.0, 0.0);
        p.add("Kick tune", "st", -12.0, 12.0, 0.0);
        p.add("Kick decay", "x", 0.3, 3.0, 1.0);
        p.add("Kick beater", "", 0.0, 1.0, 0.5);
        p.add("Snare level", "dB", -24.0, 12.0, 0.0);
        p.add("Snare tune", "st", -12.0, 12.0, 0.0);
        p.add("Snare decay", "x", 0.3, 3.0, 1.0);
        p.add("Snare wires", "", 0.0, 1.0, 0.7);
        p.add("Snare tension", "", 0.0, 1.0, 0.5);
        p.add("Hi-hat level", "dB", -24.0, 12.0, 0.0);
        p.add("Hi-hat size", "in", 12.0, 16.0, 14.0);
        p.add("Hi-hat tightness", "", 0.0, 1.0, 0.5);
        p.add("Hi-hat open decay", "x", 0.3, 2.0, 1.0);
        p.add("Tom level", "dB", -24.0, 12.0, 0.0);
        p.add("Tom tune", "st", -12.0, 12.0, 0.0);
        p.add("Tom decay", "x", 0.3, 3.0, 1.0);
        p.add("Crash level", "dB", -24.0, 12.0, 0.0);
        p.add("Crash size", "in", 14.0, 20.0, 17.0);
        p.add("Crash thickness", "", 0.0, 1.0, 0.4);
        p.add("Cowbell level", "dB", -24.0, 12.0, 0.0);
        p.add("Cowbell tune", "st", -12.0, 12.0, 0.0);
        p.add("Cowbell decay", "x", 0.2, 2.0, 1.0);
        p.add("Stereo width", "", 0.0, 1.0, 0.5);
    }

    fn prepare(&mut self, sr: f32, p: &Params) {
        self.sr = sr;
        self.hat_pitch = 0.0;
        self.crash_pitch = 0.0;
        self.build_cymbals(p);
    }

    fn reset(&mut self) {
        self.rng = kit_noise();
        self.kick.clear();
        self.snare.clear();
        self.tom.clear();
        self.hat.clear();
        self.crash.clear();
        self.cowbell.clear();
        self.wires = 0.0;
        self.wires_high.clear();
        self.wires_low.clear();
    }

    fn note_on(&mut self, key: u8, velocity: f32, _channel: u8, _id: u32, p: &Params) {
        let sr = self.sr;
        let stick = p.cur(p::STICK).clamp(0.0, 1.0);
        let power = velocity * velocity;
        // harder sticks and harder hits are brighter: dB an octave
        let tilt = 6.0 * (stick - 0.6) + 5.0 * (velocity - 1.0);
        let semis = |id: u32| (2.0f32).powf(p.cur(id) / 12.0);
        match key {
            35 | 36 => {
                let beater = p.cur(p::KICK_BEATER).clamp(0.0, 1.0);
                let tune = semis(p::KICK_TUNE);
                // a felt beater stays on the head longer than a wooden one
                let contact = 0.008 - 0.005 * beater;
                self.kick.hit(&KICK, tune, p.cur(p::KICK_DECAY), 0.8 * power, 4.0 * (beater - 0.5) + 3.0 * (velocity - 1.0), 0.35 + 0.35 * velocity, 0.12, contact, sr);
                // the beater on the head: felt is a dull knock, wood or plastic a click
                self.kick.burst(0.08 * power * (0.25 + 1.5 * beater) * (0.4 + 0.6 * velocity), 800.0 + 2500.0 * beater, 0.5, 0.02, sr);
            }
            38 | 40 => {
                let tune = semis(p::SNARE_TUNE);
                self.snare.hit(&SNARE, tune, p.cur(p::SNARE_DECAY), 0.12 * power, tilt, 0.02 + 0.06 * velocity, 0.08, 0.0, sr);
                self.snare.burst(0.1 * power * (0.3 + stick) * velocity, 2000.0 + 2000.0 * stick, 0.5, 0.01, sr);
                // the wires: tighter ones are shorter and brighter
                let tension = p.cur(p::SNARE_TENSION).clamp(0.0, 1.0);
                self.wires += 0.22 * power * p.cur(p::SNARE_WIRES).clamp(0.0, 1.0) / 0.7;
                self.wires_decay = decay_per_frame(1.9 * (0.25f32).powf(tension), sr);
                self.wires_high.set(400.0 * (2.0f32).powf(tension) * tune.sqrt(), 0.7, sr);
                // a harder hit throws the wires harder against the head: more of their top
                self.wires_low.set((2300.0 + 2500.0 * tension) * (0.8 + 0.3 * velocity), 0.7, sr);
            }
            45 => {
                let tune = semis(p::TOM_TUNE);
                self.tom.hit(&TOM, tune, p.cur(p::TOM_DECAY), 0.16 * power, tilt, 0.02 + 0.08 * velocity, 0.15, 0.0, sr);
                self.tom.burst(0.5 * power * (0.3 + stick) * velocity, 1500.0 + 2000.0 * stick, 0.5, 0.02, sr);
            }
            42 | 44 | 46 => {
                self.build_cymbals(p);
                let open = key == 46;
                self.hat_open = open;
                let (ring, stop) = self.hat_ring(p, open);
                self.hat.damp(&HAT, ring, stop, sr);
                // the pedal alone is a soft closed hit
                let amp = if key == 44 { 0.025 * power } else { 0.07 * power };
                let (noise, low, swell) = if open { (0.5, 1.0, velocity) } else { (5.0, 0.2, 0.1) };
                self.hat.hit(&HAT, amp, tilt * 0.6, noise, low, swell, sr, &mut self.rng[2]);
            }
            49 | 57 => {
                self.build_cymbals(p);
                self.crash.hit(&CRASH, 0.04 * power, tilt * 0.6, 2.5, 1.0, 0.3 + velocity, sr, &mut self.rng[4]);
            }
            56 => {
                self.cowbell.hit(COWBELL_HZ * semis(p::COWBELL_TUNE), p.cur(p::COWBELL_DECAY), velocity, stick, sr);
            }
            _ => {}
        }
    }

    // drums ring out: a key coming up does nothing
    fn note_off(&mut self, _id: u32, _p: &Params) {}

    fn all_notes_off(&mut self, _p: &Params) {}

    fn control(&mut self, p: &Params) {
        let sr = self.sr;
        // 3 dB of room for hits that land together
        let master = 0.7 * db(p.cur(p::LEVEL));
        let width = p.cur(p::WIDTH).clamp(0.0, 1.0);
        // from the drummer's seat: hi-hat and crash to the left, tom and cowbell to the right
        let pans = [0.0, -0.1, -0.45, 0.4, -0.55, 0.3];
        let levels = [p::KICK_LEVEL, p::SNARE_LEVEL, p::HAT_LEVEL, p::TOM_LEVEL, p::CRASH_LEVEL, p::COWBELL_LEVEL];
        for i in 0..6 {
            let (l, r) = pan_gains(pans[i] * width);
            let g = master * db(p.cur(levels[i]));
            self.gains[i] = (l * g, r * g);
        }
        if self.kick.active {
            self.kick.control(sr);
        }
        if self.snare.active {
            self.snare.control(sr);
        }
        if self.tom.active {
            self.tom.control(sr);
        }
        if self.hat.active {
            self.hat.control();
        }
        if self.crash.active {
            self.crash.control();
        }
        if self.cowbell.active {
            self.cowbell.control();
        }
        if self.wires < 2e-6 {
            self.wires = 0.0;
        }
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32], _p: &Params) {
        let n = l.len();
        let g = self.gains;
        if self.kick.active {
            for i in 0..n {
                let s = self.kick.tick(&mut self.rng[0]);
                l[i] += s * g[0].0;
                r[i] += s * g[0].1;
            }
        }
        if self.snare.active || self.wires > 0.0 {
            for i in 0..n {
                let mut s = self.snare.tick(&mut self.rng[1]);
                if self.wires > 0.0 {
                    let (_, _, high) = self.wires_high.tick(self.rng[1].bipolar() * self.wires);
                    let (low, _, _) = self.wires_low.tick(high);
                    s += low;
                    self.wires *= self.wires_decay;
                }
                l[i] += s * g[1].0;
                r[i] += s * g[1].1;
            }
        }
        if self.hat.active {
            for i in 0..n {
                let s = self.hat.tick(&mut self.rng[2]);
                l[i] += s * g[2].0;
                r[i] += s * g[2].1;
            }
        }
        if self.tom.active {
            for i in 0..n {
                let s = self.tom.tick(&mut self.rng[3]);
                l[i] += s * g[3].0;
                r[i] += s * g[3].1;
            }
        }
        if self.crash.active {
            for i in 0..n {
                let s = self.crash.tick(&mut self.rng[4]);
                l[i] += s * g[4].0;
                r[i] += s * g[4].1;
            }
        }
        if self.cowbell.active {
            for i in 0..n {
                let s = self.cowbell.tick(&mut self.rng[5]);
                l[i] += s * g[5].0;
                r[i] += s * g[5].1;
            }
        }
    }
}

/// The drum kit as a device.
pub fn drum_kit() -> Generated<Kit> {
    Generated::wrap(Kit::new())
}

/// Parameter ids of the cowbell instrument.
pub mod cowbell_p {
    pub const LEVEL: u32 = 0;
    pub const TUNE: u32 = 1;
    pub const DECAY: u32 = 2;
    pub const STICK: u32 = 3;
    pub const MUTE: u32 = 4;
}

const COWBELL_VOICES: usize = 16;

/// The cowbell on its own: key 60 is the standard bell, other keys are bells a semitone apart
/// (a row of tuned bells). One voice a key.
pub struct Cowbell {
    sr: f32,
    /// Noise for each voice.
    rng: Vec<Rng>,
    voices: Vec<(CowbellVoice, u8, u32, f32)>,
    /// The channel of each voice's note, and the pitch offset of each channel in semitones.
    channels: [u8; COWBELL_VOICES],
    bend: [f32; 16],
    level: f32,
}

fn cowbell_noise() -> Vec<Rng> {
    (0..COWBELL_VOICES).map(|i| Rng::new(56 + i as u32)).collect()
}

impl Cowbell {
    pub fn new() -> Cowbell {
        Cowbell { sr: 48000.0, rng: cowbell_noise(), voices: (0..COWBELL_VOICES).map(|_| (CowbellVoice::new(), 0, 0, COWBELL_HZ)).collect(), channels: [0; COWBELL_VOICES], bend: [0.0; 16], level: 1.0 }
    }
}

impl Default for Cowbell {
    fn default() -> Self {
        Cowbell::new()
    }
}

impl Model for Cowbell {
    const NAME: &'static str = "Cowbell";
    const TAG: [u8; 4] = *b"GCow";
    const TAIL: f64 = 1.5;

    fn define(p: &mut Params) {
        p.add("Level", "dB", -24.0, 12.0, 0.0);
        p.add("Tune", "st", -12.0, 12.0, 0.0);
        p.add("Decay", "x", 0.2, 2.0, 1.0);
        p.add("Stick hardness", "", 0.0, 1.0, 0.6);
        p.add_switch("Mute on release", false);
    }

    fn prepare(&mut self, sr: f32, _p: &Params) {
        self.sr = sr;
    }

    fn reset(&mut self) {
        for (i, r) in self.rng.iter_mut().enumerate() {
            *r = Rng::new(56 + i as u32);
        }
        for v in &mut self.voices {
            v.0.clear();
        }
    }

    fn bend(&mut self, semis: &[f32; 16], _p: &Params) {
        let sr = self.sr;
        for (v, c) in self.voices.iter_mut().zip(self.channels) {
            if v.0.active && semis[c as usize] != self.bend[c as usize] {
                v.0.retune(v.3 * (semis[c as usize] / 12.0).exp2(), sr);
            }
        }
        self.bend = *semis;
    }

    fn note_on(&mut self, key: u8, velocity: f32, channel: u8, id: u32, p: &Params) {
        let sr = self.sr;
        let i = match self.voices.iter().position(|v| v.0.active && v.1 == key) {
            Some(i) => i,
            None => match self.voices.iter().position(|v| !v.0.active) {
                Some(i) => i,
                None => {
                    // the quietest bell makes room
                    let mut best = 0;
                    for (i, v) in self.voices.iter().enumerate() {
                        if v.0.level < self.voices[best].0.level {
                            best = i;
                        }
                    }
                    self.voices[best].0.clear();
                    best
                }
            },
        };
        let hz = COWBELL_HZ * (2.0f32).powf((key as f32 - 60.0 + p.cur(cowbell_p::TUNE)) / 12.0);
        let v = &mut self.voices[i];
        v.1 = key;
        v.2 = id;
        v.3 = hz;
        self.channels[i] = channel & 15;
        v.0.hit(hz * (self.bend[channel as usize & 15] / 12.0).exp2(), p.cur(cowbell_p::DECAY), velocity, p.cur(cowbell_p::STICK).clamp(0.0, 1.0), sr);
    }

    fn note_off(&mut self, id: u32, p: &Params) {
        if p.on(cowbell_p::MUTE) {
            let sr = self.sr;
            for (v, c) in self.voices.iter_mut().zip(self.channels) {
                if v.0.active && v.2 == id {
                    v.0.stop(v.3 * (self.bend[c as usize] / 12.0).exp2(), 0.06, sr);
                }
            }
        }
    }

    fn all_notes_off(&mut self, _p: &Params) {}

    fn control(&mut self, p: &Params) {
        self.level = db(p.cur(cowbell_p::LEVEL));
        for v in &mut self.voices {
            if v.0.active {
                v.0.control();
            }
        }
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32], _p: &Params) {
        for (v, rng) in self.voices.iter_mut().zip(self.rng.iter_mut()) {
            if v.0.active {
                for i in 0..l.len() {
                    l[i] += v.0.tick(rng);
                }
            }
        }
        for i in 0..l.len() {
            l[i] *= self.level;
            r[i] = l[i];
        }
    }
}

/// The cowbell as a device.
pub fn cowbell() -> Generated<Cowbell> {
    Generated::wrap(Cowbell::new())
}
