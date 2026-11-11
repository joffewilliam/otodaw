//! Marimba, xylophone and vibraphone: a struck bar as a few tuned decaying modes.
//!
//! Each bar has four bending modes. Their frequency ratios, their levels for a loud stroke and
//! the way decay time falls with frequency are tables fitted to recordings (see `examples/measure_percussion_keys.rs`).
//! The mallet sets how much each mode gets: a softer or slower mallet stays on the bar longer
//! and leaves the high modes out; where it lands sets each mode by the bar's bending shape. The
//! tube under the bar builds the fundamental up over a few periods and makes it louder and
//! shorter. On the vibraphone a motor turns discs in the tubes (tremolo on the fundamental) and
//! a damper stops the bars when neither the key nor the pedal holds them.
//!
//! One voice per bar: a second stroke on a ringing bar adds to its motion.

use super::common::{db, decay_per_frame, Bank, Generated, Model, Svf};
use crate::params::Params;
use crate::util::{key_hz, Rng};

/// Parameter ids (the same for the three instruments; the vibraphone adds the motor).
pub mod p {
    pub const LEVEL: u32 = 0;
    pub const HARDNESS: u32 = 1;
    pub const POSITION: u32 = 2;
    pub const DAMPING: u32 = 3;
    pub const RESONATORS: u32 = 4;
    pub const TUNE: u32 = 5;
    pub const WIDTH: u32 = 6;
    /// Vibraphone only.
    pub const MOTOR_SPEED: u32 = 7;
    pub const MOTOR_DEPTH: u32 = 8;
}

const VOICES: usize = 24;
/// Above this many sounding bars the quietest is damped.
const LIMIT: usize = 20;
/// Modes in a voice: 0 the fundamental, 1 the tube's build-up (same frequency, opposite sign,
/// short), 2..5 the upper bending modes.
const MODES: usize = 6;

/// What makes one of the three instruments.
pub struct Spec {
    pub name: &'static str,
    pub tag: [u8; 4],
    /// Lowest and highest key of the instrument (notes outside play with the end bars' tables).
    pub range: (u8, u8),
    /// By key: frequency ratios of modes 2, 3 and 4 to the fundamental.
    pub ratios: &'static [(f32, [f32; 3])],
    /// By key: level (dB against the fundamental) of modes 2, 3 and 4 for a loud stroke with the
    /// default mallet at the default place.
    pub levels: &'static [(f32, [f32; 3])],
    /// Decay of a mode at f Hz: 1 / t60 = 1 / longest + f / a + (f / b)^2.
    pub longest: f32,
    pub a: f32,
    pub b: f32,
    /// Decay time of modes 2.. against that law (the fundamental is 1).
    pub upper_decay: [f32; 3],
    /// Mallet: corner frequency (Hz) of what a loud stroke with the default mallet puts into a
    /// bar at 523 Hz; it scales with velocity^`vel_power` and (bar Hz / 523)^`key_power`.
    pub mallet_hz: f32,
    pub vel_power: f32,
    pub key_power: f32,
    /// Sharpness of that corner (the exponent of f / corner).
    pub mallet_slope: f32,
    /// Quality of the tube resonance (sets how fast the fundamental builds up).
    pub tube_q: f32,
    pub default_hardness: f64,
    pub default_resonators: f64,
    /// Level of the mallet's knock on the bar, dB against the fundamental.
    pub knock_db: f32,
    /// A short partial just under the fundamental that upper bars show (frequency ratio, level
    /// in dB against the fundamental, decay time): part of the woody start of a note.
    pub thump: (f32, f32, f32),
    /// The lowest key that has it in full; it fades out over the octave below.
    pub thump_from: f32,
    pub motor: bool,
    /// Bars stop when released (vibraphone); wooden bars ring out.
    pub damper: bool,
    pub tail: f64,
}

pub const MARIMBA: Spec = Spec {
    name: "Marimba",
    tag: *b"GMar",
    range: (36, 96),
    ratios: &[(41.0, [4.0, 10.07, 19.4]), (48.0, [4.02, 10.1, 18.75]), (55.0, [4.0, 10.1, 17.5]), (65.0, [4.01, 9.11, 16.0]), (72.0, [4.02, 8.0, 14.0]), (79.0, [3.67, 7.2, 12.0]), (89.0, [3.03, 6.0, 10.0]), (96.0, [2.8, 5.5, 9.0])],
    levels: &[(41.0, [-8.0, 14.0, 8.0]), (48.0, [-10.0, 16.0, 8.0]), (55.0, [-11.0, 9.7, -11.4]), (65.0, [-1.8, -3.2, -20.0]), (72.0, [3.4, -11.0, -25.0]), (79.0, [-13.4, -25.0, -40.0]), (89.0, [-20.6, -40.0, -60.0]), (96.0, [-35.0, -60.0, -60.0])],
    longest: 40.0,
    a: 1300.0,
    b: 2300.0,
    upper_decay: [1.0, 0.8, 1.0],
    mallet_hz: 3000.0,
    vel_power: 1.3,
    key_power: -0.2,
    mallet_slope: 3.0,
    tube_q: 30.0,
    default_hardness: 0.5,
    default_resonators: 0.7,
    knock_db: -22.0,
    thump: (0.83, -12.0, 0.1),
    thump_from: 72.0,
    motor: false,
    damper: false,
    tail: 12.0,
};

pub const XYLOPHONE: Spec = Spec {
    name: "Xylophone",
    tag: *b"GXyl",
    range: (65, 108),
    ratios: &[(67.0, [3.0, 6.93, 12.8]), (79.0, [3.21, 6.16, 9.2]), (84.0, [3.02, 5.62, 8.4]), (91.0, [2.79, 5.04, 7.37]), (108.0, [2.5, 4.5, 6.5])],
    levels: &[(67.0, [-7.4, 16.0, 6.0]), (79.0, [-12.0, 8.0, -6.0]), (84.0, [-6.1, -15.9, -25.0]), (91.0, [-5.0, -16.0, -25.0]), (108.0, [-30.0, -60.0, -60.0])],
    longest: 6.0,
    a: 1700.0,
    b: 5000.0,
    upper_decay: [0.9, 0.8, 1.6],
    mallet_hz: 4000.0,
    vel_power: 0.2,
    key_power: 0.3,
    mallet_slope: 5.0,
    tube_q: 20.0,
    default_hardness: 0.5,
    default_resonators: 0.5,
    knock_db: -10.0,
    thump: (0.86, -22.0, 0.07),
    thump_from: 79.0,
    motor: false,
    damper: false,
    tail: 5.0,
};

pub const VIBRAPHONE: Spec = Spec {
    name: "Vibraphone",
    tag: *b"GVib",
    range: (53, 89),
    ratios: &[(53.0, [4.02, 10.98, 20.1]), (60.0, [4.0, 10.4, 21.8]), (64.0, [4.0, 9.89, 16.0]), (67.0, [4.0, 9.54, 15.1]), (71.0, [4.0, 8.82, 15.0]), (84.0, [3.9, 9.03, 15.0]), (88.0, [3.69, 6.84, 12.0])],
    levels: &[(53.0, [-15.0, 3.0, -15.0]), (60.0, [-20.1, -3.3, -30.0]), (64.0, [-11.6, -20.6, -40.0]), (67.0, [-23.9, -20.5, -40.0]), (71.0, [-11.6, -30.0, -45.0]), (77.0, [-32.0, -45.0, -60.0]), (84.0, [-32.3, -50.0, -60.0]), (88.0, [-40.0, -55.0, -60.0])],
    longest: 22.0,
    a: 16000.0,
    b: 4000.0,
    upper_decay: [0.65, 0.3, 0.3],
    mallet_hz: 2500.0,
    vel_power: 1.7,
    key_power: 0.3,
    mallet_slope: 3.0,
    tube_q: 40.0,
    default_hardness: 0.5,
    default_resonators: 0.7,
    knock_db: -22.0,
    thump: (0.86, -14.0, 0.06),
    thump_from: 84.0,
    motor: true,
    damper: true,
    tail: 20.0,
};

fn table3(t: &[(f32, [f32; 3])], key: f32, k: usize) -> f32 {
    if key <= t[0].0 {
        return t[0].1[k];
    }
    for w in t.windows(2) {
        if key <= w[1].0 {
            let x = (key - w[0].0) / (w[1].0 - w[0].0);
            return w[0].1[k] + x * (w[1].1[k] - w[0].1[k]);
        }
    }
    t[t.len() - 1].1[k]
}

/// Bending shape of mode `n` (0..3) of a bar with free ends at `x` (0 an end, 0.5 the middle),
/// 1 at the end.
fn shape(n: usize, x: f32) -> f32 {
    const BETA: [f32; 4] = [4.730_041, 7.853_205, 10.995_608, 14.137_166];
    const SIGMA: [f32; 4] = [0.982_502, 1.000_777, 0.999_966, 1.000_001];
    let b = BETA[n] * x;
    0.5 * (b.cosh() + b.cos() - SIGMA[n] * (b.sinh() + b.sin()))
}

/// Strike place for a position value: 0 the middle of the bar, 1 its end.
fn place(position: f32) -> f32 {
    0.5 - 0.5 * position.clamp(0.0, 1.0)
}

const DEFAULT_POSITION: f64 = 0.15;

#[derive(Clone)]
struct Voice {
    active: bool,
    /// Key down (or held by the pedal).
    held: bool,
    /// Being faded out to make room.
    dying: bool,
    ringing: bool,
    key: u8,
    id: u32,
    channel: u8,
    /// Frequency ratio of its channel's pitch bend.
    ratio: f32,
    /// The time it is being stopped within, when it is.
    stop: Option<f32>,
    bank: Bank<MODES>,
    hz: [f32; MODES],
    t60: [f32; MODES],
    /// Energy the mallet is still giving each mode, and the frames of contact left and in all.
    pending: [f32; MODES],
    contact_left: u32,
    contact: u32,
    knock: f32,
    knock_filter: Svf,
    /// Its own noise, so the output never depends on which other bars are sounding.
    rng: Rng,
    gain_l: f32,
    gain_r: f32,
    level: f32,
}

impl Voice {
    fn new(index: usize) -> Voice {
        Voice { rng: Rng::new(7 + index as u32), active: false, held: false, dying: false, ringing: true, key: 0, id: 0, channel: 0, ratio: 1.0, stop: None, bank: Bank::default(), hz: [0.0; MODES], t60: [1.0; MODES], pending: [0.0; MODES], contact_left: 0, contact: 1, knock: 0.0, knock_filter: Svf::default(), gain_l: 1.0, gain_r: 1.0, level: 0.0 }
    }
    /// Ring freely, or stop within `stop` seconds.
    fn retune(&mut self, sr: f32, stop: Option<f32>) {
        for k in 0..MODES {
            let t = match stop {
                Some(s) => self.t60[k].min(s),
                None => self.t60[k],
            };
            // a mode that has energy stays under the top frequency when a bend raises it
            let hz = if self.hz[k] < 0.45 * sr { (self.hz[k] * self.ratio).min(0.449 * sr) } else { self.hz[k] };
            self.bank.tune(k, hz, t, sr);
        }
        self.stop = stop;
        self.ringing = stop.is_none();
    }
}

pub struct Bars {
    spec: &'static Spec,
    sr: f32,
    voices: Vec<Voice>,
    pedal: bool,
    motor_phase: f32,
    motor_step: f32,
    motor_depth: f32,
    knock_decay: f32,
    level: f32,
    /// Share of the fundamental that comes through the tube, and the gain that keeps the level
    /// of the default setting.
    tube: f32,
    fund_gain: f32,
    /// Pitch offset of each channel in semitones.
    bend: [f32; 16],
}

/// Bar gain without a tube, against the tube's.
const DIRECT: f32 = 0.3;

impl Bars {
    pub fn new(spec: &'static Spec) -> Bars {
        Bars { spec, sr: 48000.0, voices: (0..VOICES).map(Voice::new).collect(), pedal: false, motor_phase: 0.0, motor_step: 0.0, motor_depth: 0.0, knock_decay: 0.99, level: 1.0, tube: 0.7, fund_gain: 1.0, bend: [0.0; 16] }
    }

    fn damp_time(key: u8) -> f32 {
        // the felt stops high bars faster than low ones
        (0.28 - 0.0025 * (key as f32 - 53.0)).clamp(0.12, 0.3)
    }

    fn pick(&mut self, key: u8) -> usize {
        if let Some(i) = self.voices.iter().position(|v| v.active && v.key == key) {
            return i;
        }
        // make room: past the limit the quietest ringing bar is stopped
        let sounding = self.voices.iter().filter(|v| v.active && !v.dying).count();
        if sounding >= LIMIT {
            let mut quiet = usize::MAX;
            for (i, v) in self.voices.iter().enumerate() {
                if v.active && !v.dying && (quiet == usize::MAX || v.level < self.voices[quiet].level) {
                    quiet = i;
                }
            }
            if quiet != usize::MAX {
                let sr = self.sr;
                let v = &mut self.voices[quiet];
                v.dying = true;
                v.held = false;
                v.retune(sr, Some(0.03));
            }
        }
        if let Some(i) = self.voices.iter().position(|v| !v.active) {
            return i;
        }
        // nothing free: take the quietest of those already fading (or of all)
        let mut best = 0;
        let mut best_level = f32::INFINITY;
        for (i, v) in self.voices.iter().enumerate() {
            let l = if v.dying { v.level } else { v.level + 10.0 };
            if l < best_level {
                best_level = l;
                best = i;
            }
        }
        self.voices[best].bank.clear();
        self.voices[best].contact_left = 0;
        self.voices[best].knock = 0.0;
        best
    }
}

/// How much of a mode at `f` a mallet with corner `fc` excites.
#[inline]
fn mallet(f: f32, fc: f32, slope: f32) -> f32 {
    1.0 / (1.0 + (f / fc).powf(slope))
}

impl Bars {
    fn prepare(&mut self, sr: f32, _p: &Params) {
        self.sr = sr;
        self.knock_decay = decay_per_frame(0.03, sr);
    }

    fn reset(&mut self) {
        for (i, v) in self.voices.iter_mut().enumerate() {
            *v = Voice::new(i);
        }
        self.pedal = false;
        self.motor_phase = 0.0;
        self.bend = [0.0; 16];
    }

    fn bend(&mut self, semis: &[f32; 16]) {
        self.bend = *semis;
        let sr = self.sr;
        for v in &mut self.voices {
            let ratio = (semis[v.channel as usize & 15] / 12.0).exp2();
            if v.active && ratio != v.ratio {
                v.ratio = ratio;
                let stop = v.stop;
                v.retune(sr, stop);
            }
        }
    }

    fn note_on(&mut self, key: u8, velocity: f32, channel: u8, id: u32, p: &Params) {
        let s = self.spec;
        let sr = self.sr;
        let i = self.pick(key);
        let table_key = (key as f32).clamp(s.range.0 as f32, s.range.1 as f32);
        let f0 = (key_hz(key as f64) * (p.cur(p::TUNE) as f64 / 1200.0).exp2()) as f32;
        let damping = p.cur(p::DAMPING).max(0.05);
        let tube = p.cur(p::RESONATORS).clamp(0.0, 1.0);
        // the mallet: harder and faster reaches higher
        let hard = p.cur(p::HARDNESS).clamp(0.0, 1.0);
        let corner = |hardness: f32, vel: f32| s.mallet_hz * (4.0f32).powf(2.0 * hardness - 1.0) * vel.max(0.02).powf(s.vel_power) * (f0 / 523.25).powf(s.key_power);
        let fc = corner(hard, velocity);
        let fc_ref = corner(s.default_hardness as f32, 1.0);
        let x = place(p.cur(p::POSITION));
        let x_ref = place(DEFAULT_POSITION as f32);
        let amp = 0.2 * velocity * velocity;
        let v = &mut self.voices[i];
        let fresh = !v.active;
        v.active = true;
        v.held = true;
        v.dying = false;
        v.key = key;
        v.id = id;
        v.channel = channel;
        v.ratio = (self.bend[channel as usize & 15] / 12.0).exp2();
        // a stroke that lands while the mallet of the last one is still on the bar
        if v.contact_left > 0 {
            for k in 0..MODES {
                v.bank.strike(k, v.pending[k] * v.contact_left as f32 / v.contact as f32);
            }
            v.contact_left = 0;
        }
        // frequencies and decay times
        let law = |f: f32| 1.0 / (1.0 / s.longest + f / s.a + (f / s.b) * (f / s.b));
        v.hz[0] = f0;
        // the tube takes energy from the bar: with more of it the fundamental is shorter
        v.t60[0] = law(f0) / damping * (1.0 - 0.3 * tube) / (1.0 - 0.3 * s.default_resonators as f32);
        v.hz[1] = f0;
        let build = s.tube_q / (std::f32::consts::PI * f0) * 6.9;
        v.t60[1] = 1.0 / (1.0 / v.t60[0] + 1.0 / build.max(0.004));
        for m in 0..3 {
            let f = f0 * table3(s.ratios, table_key, m);
            v.hz[2 + m] = f;
            v.t60[2 + m] = law(f) * s.upper_decay[m] / damping;
        }
        v.hz[5] = f0 * s.thump.0;
        v.t60[5] = s.thump.2;
        v.retune(sr, None);
        // energy for each mode: the table's levels for a loud stroke, tilted by this mallet and
        // velocity, and by where the mallet lands (the bending shapes, with their signs)
        let base = mallet(f0, fc, s.mallet_slope);
        let base_ref = mallet(f0, fc_ref, s.mallet_slope);
        let shape_gain = |n: usize| {
            let r = shape(n, x_ref);
            let r = if r.abs() < 0.2 { 0.2f32.copysign(r) } else { r };
            (shape(n, x) / r).clamp(-4.0, 4.0)
        };
        // loud strokes of every bar come out about as loud: the table's levels add up to this
        let mut sum = 1.0;
        for m in 0..3 {
            sum += db(table3(s.levels, table_key, m));
        }
        let amp = amp / sum.powf(0.75).max(1.0);
        let a0 = amp * shape_gain(0).clamp(-1.6, 1.6);
        v.pending = [0.0; MODES];
        v.pending[0] = a0;
        v.pending[1] = -a0;
        // upper modes swing against the fundamental in turn, as they do across a real bar
        let sign = [-1.0, 1.0, -1.0];
        for m in 0..3 {
            let f = v.hz[2 + m];
            if f < 0.45 * sr {
                let tilt = (mallet(f, fc, s.mallet_slope) / base) / (mallet(f, fc_ref, s.mallet_slope) / base_ref);
                v.pending[2 + m] = sign[m] * amp * db(table3(s.levels, table_key, m)) * tilt * shape_gain(m + 1);
            }
        }
        let fade = ((table_key - (s.thump_from - 12.0)) / 12.0).clamp(0.0, 1.0);
        v.pending[5] = -amp * db(s.thump.1) * fade * (0.4 + 0.6 * velocity);
        // the mallet stays on the bar for a moment: softer and slower, longer
        v.contact = ((0.25 / fc).min(0.5 / f0).min(0.002) * sr).max(2.0) as u32;
        v.contact_left = v.contact;
        // the knock of the mallet on the bar
        if fresh {
            v.knock_filter.clear();
        }
        v.knock_filter.set((fc * 1.5).clamp(300.0, 6000.0), 0.8, sr);
        v.knock += amp * db(s.knock_db) * (0.5 + hard);
        let width = p.cur(p::WIDTH).clamp(0.0, 1.0);
        let centre = 0.5 * (s.range.0 as f32 + s.range.1 as f32);
        let pan = width * 0.7 * ((key as f32 - centre) / (0.5 * (s.range.1 - s.range.0) as f32)).clamp(-1.0, 1.0);
        let (gl, gr) = crate::util::pan_gains(pan);
        v.gain_l = gl;
        v.gain_r = gr;
        v.level = v.level.max(amp);
    }

    fn note_off(&mut self, id: u32, _p: &Params) {
        let sr = self.sr;
        let (damper, pedal) = (self.spec.damper, self.pedal);
        for v in &mut self.voices {
            if v.active && v.held && v.id == id {
                v.held = false;
                if damper && !pedal && !v.dying {
                    v.retune(sr, Some(Bars::damp_time(v.key)));
                }
            }
        }
    }

    fn all_notes_off(&mut self, _p: &Params) {
        let sr = self.sr;
        self.pedal = false;
        let damper = self.spec.damper;
        for v in &mut self.voices {
            if v.active {
                v.held = false;
                if damper && !v.dying {
                    v.retune(sr, Some(Bars::damp_time(v.key)));
                }
            }
        }
    }

    fn sustain(&mut self, down: bool, _p: &Params) {
        self.pedal = down;
        if !down && self.spec.damper {
            let sr = self.sr;
            for v in &mut self.voices {
                if v.active && !v.held && v.ringing && !v.dying {
                    v.retune(sr, Some(Bars::damp_time(v.key)));
                }
            }
        }
    }

    fn control(&mut self, p: &Params) {
        self.level = db(p.cur(p::LEVEL));
        let tube = p.cur(p::RESONATORS).clamp(0.0, 1.0);
        let t0 = self.spec.default_resonators as f32;
        self.tube = tube;
        self.fund_gain = 1.0 / ((1.0 - t0) * DIRECT + t0);
        if self.spec.motor {
            self.motor_step = p.cur(p::MOTOR_SPEED).max(0.0) / self.sr;
            self.motor_depth = if p.cur(p::MOTOR_SPEED) > 0.01 { p.cur(p::MOTOR_DEPTH).clamp(0.0, 1.0) } else { 0.0 };
        }
        for v in &mut self.voices {
            if v.active {
                v.level = v.bank.settle();
                if v.level < 2e-6 && v.knock < 2e-6 && v.contact_left == 0 {
                    v.active = false;
                    v.bank.clear();
                    v.knock = 0.0;
                    v.level = 0.0;
                }
            }
        }
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32], _p: &Params) {
        let n = l.len();
        // the motor's discs: the tube's share of the fundamental opens and closes
        let mut open = [1f32; crate::params::CONTROL];
        if self.motor_depth > 0.0 {
            for o in open.iter_mut().take(n) {
                *o = 1.0 - self.motor_depth * 0.9 * (0.5 - 0.5 * (std::f32::consts::TAU * self.motor_phase).cos());
                self.motor_phase += self.motor_step;
                if self.motor_phase >= 1.0 {
                    self.motor_phase -= 1.0;
                }
            }
        } else {
            self.motor_phase = 0.0;
        }
        let direct = (1.0 - self.tube) * DIRECT * self.fund_gain;
        let tube = self.tube * self.fund_gain;
        let knock_decay = self.knock_decay;
        for v in &mut self.voices {
            if !v.active {
                continue;
            }
            for i in 0..n {
                if v.contact_left > 0 {
                    // a smooth push: a raised cosine over the contact time
                    let t = (v.contact - v.contact_left) as f32 + 0.5;
                    let w = (1.0 - (std::f32::consts::TAU * t / v.contact as f32).cos()) / v.contact as f32;
                    for k in 0..MODES {
                        v.bank.re[k] += v.pending[k] * w;
                    }
                    v.contact_left -= 1;
                }
                let sum = v.bank.tick();
                let f = v.bank.im[0];
                let both = f + v.bank.im[1];
                let upper = sum - both;
                let mut s = upper + f * direct + both * tube * open[i];
                if v.knock > 1e-7 {
                    let (_, band, _) = v.knock_filter.tick(v.rng.bipolar() * v.knock);
                    s += band;
                    v.knock *= knock_decay;
                }
                l[i] += s * v.gain_l;
                r[i] += s * v.gain_r;
            }
        }
        for i in 0..n {
            l[i] *= self.level;
            r[i] *= self.level;
        }
    }
}

/// The three instruments as devices. The model's name, tag and parameter list depend on which
/// one it is, so each has its own thin type.
macro_rules! bars_device {
    ($ty:ident, $spec:ident, $ctor:ident, $doc:literal) => {
        #[doc = $doc]
        pub struct $ty(Bars);
        impl Model for $ty {
            const NAME: &'static str = $spec.name;
            const TAG: [u8; 4] = $spec.tag;
            const TAIL: f64 = $spec.tail;
            fn define(p: &mut Params) {
                define(p, &$spec)
            }
            fn prepare(&mut self, sr: f32, p: &Params) {
                self.0.prepare(sr, p)
            }
            fn reset(&mut self) {
                self.0.reset()
            }
            fn note_on(&mut self, key: u8, velocity: f32, channel: u8, id: u32, p: &Params) {
                self.0.note_on(key, velocity, channel, id, p)
            }
            fn bend(&mut self, semis: &[f32; 16], _p: &Params) {
                self.0.bend(semis)
            }
            fn note_off(&mut self, id: u32, p: &Params) {
                self.0.note_off(id, p)
            }
            fn all_notes_off(&mut self, p: &Params) {
                self.0.all_notes_off(p)
            }
            fn sustain(&mut self, down: bool, p: &Params) {
                self.0.sustain(down, p)
            }
            fn control(&mut self, p: &Params) {
                self.0.control(p)
            }
            fn render(&mut self, l: &mut [f32], r: &mut [f32], p: &Params) {
                self.0.render(l, r, p)
            }
        }
        #[doc = $doc]
        pub fn $ctor() -> Generated<$ty> {
            Generated::wrap($ty(Bars::new(&$spec)))
        }
    };
}

fn define(p: &mut Params, s: &Spec) {
    p.add("Level", "dB", -24.0, 12.0, 0.0);
    p.add("Mallet hardness", "", 0.0, 1.0, s.default_hardness);
    p.add("Strike position", "", 0.0, 1.0, DEFAULT_POSITION);
    p.add("Bar damping", "x", 0.5, 3.0, 1.0);
    p.add("Resonators", "", 0.0, 1.0, s.default_resonators);
    p.add("Tune", "cents", -100.0, 100.0, 0.0);
    p.add("Stereo width", "", 0.0, 1.0, 0.5);
    if s.motor {
        p.add("Motor speed", "Hz", 0.0, 12.0, 4.5);
        p.add("Motor depth", "", 0.0, 1.0, 0.4);
    }
}

bars_device!(Marimba, MARIMBA, marimba, "Marimba: rosewood bars over tubes, C2 to C7.");
bars_device!(Xylophone, XYLOPHONE, xylophone, "Xylophone: short hard bars, F4 to C8.");
bars_device!(Vibraphone, VIBRAPHONE, vibraphone, "Vibraphone: metal bars over tubes with motor discs and a damper pedal, F3 to F6.");
