//! A tine electric piano.
//!
//! Each note is a steel tine struck by a hammer: its fundamental (a slowly decaying sine, tuned
//! by the tonebar it is fixed to) and its second bending mode, a short high "ping" well above
//! the note. The tine swings in front of a magnetic pickup, and the pickup is what gives the
//! instrument its sound: its output follows how fast the magnetic flux changes, and the flux
//! falls off with distance in a curve, so a wide swing bends the sine into harmonics. Low notes
//! and hard strokes swing wide and growl ("bark"); soft and high notes stay close to a sine
//! with a bell on top. Where the tine rests against the pickup sets the mix of even and odd
//! harmonics. A felt damper stops the tine when the key comes up, unless the pedal is down.
//!
//! Harmonic levels by key, the ping's pitch, level and length, and the decay times are fitted
//! to recordings (see `examples/measure_percussion_keys.rs`).

use super::common::{db, decay_per_frame, lerp_table, Bank, Generated, Model, Svf};
use crate::params::Params;
use crate::util::{key_hz, Rng};

/// Parameter ids.
pub mod p {
    pub const LEVEL: u32 = 0;
    pub const POSITION: u32 = 1;
    pub const DISTANCE: u32 = 2;
    pub const HARDNESS: u32 = 3;
    pub const DECAY: u32 = 4;
    pub const TREMOLO_SPEED: u32 = 5;
    pub const TREMOLO_DEPTH: u32 = 6;
    pub const TUNE: u32 = 7;
}

const VOICES: usize = 32;
/// Past this many sounding notes the quietest is faded to make room.
const LIMIT: usize = 28;

const DEFAULT_POSITION: f64 = 0.35;
const DEFAULT_DISTANCE: f64 = 0.5;
const DEFAULT_HARDNESS: f64 = 0.5;

// Fitted tables, by key.
/// How far a loud stroke swings the tine, in pickup distances (at the default distance).
const SWING: [(f32, f32); 7] = [(28.0, 2.8), (40.0, 2.3), (50.0, 1.4), (62.0, 0.75), (74.0, 0.25), (86.0, 0.06), (100.0, 0.03)];
/// Seconds for a held note to fall 60 dB.
const DECAY: [(f32, f32); 6] = [(28.0, 14.0), (40.0, 12.0), (62.0, 10.0), (86.0, 6.0), (96.0, 2.5), (108.0, 1.2)];
/// The tine's second mode: ratio to the note, level (dB against the fundamental's swing), seconds.
const PING_RATIO: [(f32, f32); 4] = [(40.0, 7.3), (71.0, 7.16), (86.0, 6.52), (100.0, 6.0)];
const PING_DB: [(f32, f32); 4] = [(40.0, -50.0), (62.0, -46.0), (71.0, -28.0), (86.0, -26.5)];
const PING_DECAY: [(f32, f32); 4] = [(40.0, 1.0), (71.0, 0.59), (86.0, 0.15), (100.0, 0.08)];

/// Seconds the damper takes to stop a tine.
fn damp_time(key: u8) -> f32 {
    (0.3 - 0.0028 * (key as f32 - 28.0)).clamp(0.1, 0.3)
}

/// How fast the pickup's flux changes with the tine's place `z` (in pickup distances).
#[inline]
fn pickup(z: f32) -> f32 {
    let q = 1.0 + z * z;
    -2.0 * z / (q * q)
}

#[derive(Clone)]
struct Voice {
    active: bool,
    held: bool,
    dying: bool,
    ringing: bool,
    key: u8,
    id: u32,
    /// The fundamental and the ping.
    bank: Bank<2>,
    hz: [f32; 2],
    t60: [f32; 2],
    pending: [f32; 2],
    contact_left: u32,
    contact: u32,
    /// The same for the ping, which the first touch of the hammer starts.
    ping_left: u32,
    ping_contact: u32,
    /// Swing of a full stroke in pickup distances, and the gain that evens out loudness by key.
    swing: f32,
    gain: f32,
    thunk: f32,
    thunk_filter: Svf,
    /// Its own noise, so the output never depends on which other notes are sounding.
    rng: Rng,
    level: f32,
}

impl Voice {
    fn new(index: usize) -> Voice {
        Voice { rng: Rng::new(73 + index as u32), active: false, held: false, dying: false, ringing: true, key: 0, id: 0, bank: Bank::default(), hz: [0.0; 2], t60: [1.0; 2], pending: [0.0; 2], contact_left: 0, contact: 1, ping_left: 0, ping_contact: 1, swing: 1.0, gain: 0.0, thunk: 0.0, thunk_filter: Svf::default(), level: 0.0 }
    }

    fn retune(&mut self, sr: f32, stop: Option<f32>) {
        for k in 0..2 {
            let t = match stop {
                Some(s) => self.t60[k].min(s),
                None => self.t60[k],
            };
            self.bank.tune(k, self.hz[k], t, sr);
        }
        self.ringing = stop.is_none();
    }
}

pub struct Tine {
    sr: f32,
    voices: Vec<Voice>,
    pedal: bool,
    level: f32,
    /// Where the tine rests against the pickup, in pickup distances.
    rest: f32,
    tremolo_phase: f32,
    tremolo_step: f32,
    tremolo_depth: f32,
    thunk_decay: f32,
}

impl Tine {
    pub fn new() -> Tine {
        Tine { sr: 48000.0, voices: (0..VOICES).map(Voice::new).collect(), pedal: false, level: 1.0, rest: 0.35, tremolo_phase: 0.0, tremolo_step: 0.0, tremolo_depth: 0.0, thunk_decay: 0.99 }
    }

    fn pick(&mut self, key: u8) -> usize {
        if let Some(i) = self.voices.iter().position(|v| v.active && v.key == key && !v.dying) {
            return i;
        }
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
        self.voices[best].ping_left = 0;
        self.voices[best].thunk = 0.0;
        best
    }

    fn rest_of(position: f32) -> f32 {
        // 0: the tine points straight at the pickup (the octave above sounds); 1: well off it
        0.05 + 0.9 * position.clamp(0.0, 1.0)
    }

    /// The largest output of a tine swinging `swing` pickup distances about `rest`.
    fn peak(rest: f32, swing: f32) -> f32 {
        let mut top = 0f32;
        for k in 0..48 {
            let (s, c) = (std::f32::consts::TAU * k as f32 / 48.0).sin_cos();
            top = top.max((pickup(rest + swing * s) * swing * c).abs());
        }
        top
    }
}

impl Default for Tine {
    fn default() -> Self {
        Tine::new()
    }
}

impl Model for Tine {
    const NAME: &'static str = "Tine electric piano";
    const TAG: [u8; 4] = *b"GTin";
    const TAIL: f64 = 16.0;

    fn define(p: &mut Params) {
        p.add("Level", "dB", -24.0, 12.0, 0.0);
        p.add("Tine position", "", 0.0, 1.0, DEFAULT_POSITION);
        p.add("Pickup distance", "", 0.0, 1.0, DEFAULT_DISTANCE);
        p.add("Hammer hardness", "", 0.0, 1.0, DEFAULT_HARDNESS);
        p.add("Decay", "x", 0.3, 2.0, 1.0);
        p.add("Tremolo speed", "Hz", 0.5, 10.0, 5.0);
        p.add("Tremolo depth", "", 0.0, 1.0, 0.0);
        p.add("Tune", "cents", -100.0, 100.0, 0.0);
    }

    fn prepare(&mut self, sr: f32, _p: &Params) {
        self.sr = sr;
        self.thunk_decay = decay_per_frame(0.025, sr);
    }

    fn reset(&mut self) {
        for (i, v) in self.voices.iter_mut().enumerate() {
            *v = Voice::new(i);
        }
        self.pedal = false;
        self.tremolo_phase = 0.0;
    }

    fn note_on(&mut self, key: u8, velocity: f32, _channel: u8, id: u32, p: &Params) {
        let sr = self.sr;
        let i = self.pick(key);
        let k = key as f32;
        let f0 = (key_hz(key as f64) * (p.cur(p::TUNE) as f64 / 1200.0).exp2()) as f32;
        let hard = p.cur(p::HARDNESS).clamp(0.0, 1.0);
        // a nearer pickup: the same swing covers more of its field
        let near = (4.0f32).powf(DEFAULT_DISTANCE as f32 - p.cur(p::DISTANCE).clamp(0.0, 1.0));
        let swing = lerp_table(&SWING, k) * near;
        let rest = self.rest;
        let rest_ref = Tine::rest_of(DEFAULT_POSITION as f32);
        let decay = p.cur(p::DECAY).max(0.05);
        let v = &mut self.voices[i];
        let fresh = !v.active;
        v.active = true;
        v.held = true;
        v.dying = false;
        v.key = key;
        v.id = id;
        if v.contact_left > 0 {
            v.bank.strike(0, v.pending[0] * v.contact_left as f32 / v.contact as f32);
            v.contact_left = 0;
        }
        if v.ping_left > 0 {
            v.bank.strike(1, v.pending[1] * v.ping_left as f32 / v.ping_contact as f32);
            v.ping_left = 0;
        }
        v.hz = [f0, f0 * lerp_table(&PING_RATIO, k)];
        v.t60 = [lerp_table(&DECAY, k) * decay, lerp_table(&PING_DECAY, k) * decay.sqrt()];
        v.retune(sr, None);
        v.swing = swing;
        // loud notes of every key come out about as loud, whatever the tine position
        v.gain = 0.25 / Tine::peak(rest_ref, lerp_table(&SWING, k)).max(1e-4) * (Tine::peak(rest_ref, 0.05) / Tine::peak(rest, 0.05).max(1e-4)).clamp(0.5, 2.0);
        // the hammer: a harder tip and a faster stroke reach the ping
        let stroke = velocity.powf(1.3);
        let corner = |h: f32, vel: f32| 2500.0 * (4.0f32).powf(2.0 * h - 1.0) * vel.max(0.02).powf(0.7);
        let reach = |fc: f32| 1.0 / (1.0 + (v.hz[1] / fc) * (v.hz[1] / fc));
        let ping = db(lerp_table(&PING_DB, k)) * reach(corner(hard, velocity)) / reach(corner(DEFAULT_HARDNESS as f32, 0.7));
        v.pending = [stroke, if v.hz[1] < 0.45 * sr { -stroke * ping } else { 0.0 }];
        // the hammer pushes the tine for about half a swing (bass hammers are big and soft)
        let contact = (0.5 / f0).min(0.006) * (1.4 - 0.8 * hard);
        v.contact = ((contact * sr) as u32).max(2);
        v.contact_left = v.contact;
        v.ping_contact = ((contact.min(0.6 / v.hz[1]) * sr) as u32).max(2);
        v.ping_left = v.ping_contact;
        // the knock of the hammer through the tonebar
        if fresh {
            v.thunk_filter.clear();
        }
        v.thunk_filter.set((f0 * 2.0).clamp(250.0, 1500.0), 0.7, sr);
        v.thunk += 0.25 * stroke * db(-30.0) * (0.4 + 1.2 * hard);
        v.level = v.level.max(stroke);
    }

    fn note_off(&mut self, id: u32, _p: &Params) {
        let sr = self.sr;
        let pedal = self.pedal;
        for v in &mut self.voices {
            if v.active && v.held && v.id == id {
                v.held = false;
                if !pedal && !v.dying {
                    v.retune(sr, Some(damp_time(v.key)));
                }
            }
        }
    }

    fn all_notes_off(&mut self, _p: &Params) {
        let sr = self.sr;
        self.pedal = false;
        for v in &mut self.voices {
            if v.active {
                v.held = false;
                if !v.dying {
                    v.retune(sr, Some(damp_time(v.key)));
                }
            }
        }
    }

    fn sustain(&mut self, down: bool, _p: &Params) {
        self.pedal = down;
        if !down {
            let sr = self.sr;
            for v in &mut self.voices {
                if v.active && !v.held && v.ringing && !v.dying {
                    v.retune(sr, Some(damp_time(v.key)));
                }
            }
        }
    }

    fn control(&mut self, p: &Params) {
        self.level = db(p.cur(p::LEVEL));
        self.rest = Tine::rest_of(p.cur(p::POSITION));
        self.tremolo_step = p.cur(p::TREMOLO_SPEED).max(0.0) / self.sr;
        self.tremolo_depth = p.cur(p::TREMOLO_DEPTH).clamp(0.0, 1.0);
        for v in &mut self.voices {
            if v.active {
                v.level = v.bank.settle();
                if v.level < 2e-6 && v.thunk < 2e-6 && v.contact_left == 0 && v.ping_left == 0 {
                    v.active = false;
                    v.bank.clear();
                    v.thunk = 0.0;
                    v.level = 0.0;
                }
            }
        }
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32], _p: &Params) {
        let n = l.len();
        let rest = self.rest;
        let thunk_decay = self.thunk_decay;
        for v in &mut self.voices {
            if !v.active {
                continue;
            }
            let (swing, gain) = (v.swing, v.gain);
            for o in l.iter_mut().take(n) {
                if v.contact_left > 0 {
                    let t = (v.contact - v.contact_left) as f32 + 0.5;
                    let w = (1.0 - (std::f32::consts::TAU * t / v.contact as f32).cos()) / v.contact as f32;
                    v.bank.re[0] += v.pending[0] * w;
                    v.contact_left -= 1;
                }
                if v.ping_left > 0 {
                    let t = (v.ping_contact - v.ping_left) as f32 + 0.5;
                    let w = (1.0 - (std::f32::consts::TAU * t / v.ping_contact as f32).cos()) / v.ping_contact as f32;
                    v.bank.re[1] += v.pending[1] * w;
                    v.ping_left -= 1;
                }
                v.bank.tick();
                // where the tine is and how fast it moves; the ping moves faster for its size
                let place = v.bank.im[0] + v.bank.im[1];
                let speed = v.bank.re[0] + 3.0 * v.bank.re[1];
                let mut s = pickup(rest + swing * place) * swing * speed * gain;
                if v.thunk > 1e-7 {
                    let (low, _, _) = v.thunk_filter.tick(v.rng.bipolar() * v.thunk);
                    s += low;
                    v.thunk *= thunk_decay;
                }
                *o += s;
            }
        }
        // the tremolo moves the sound from side to side
        let depth = self.tremolo_depth;
        for i in 0..n {
            let s = l[i] * self.level;
            if depth > 0.0 {
                let w = 0.5 * (std::f32::consts::TAU * self.tremolo_phase).sin();
                l[i] = s * (1.0 - depth * (0.5 + w));
                r[i] = s * (1.0 - depth * (0.5 - w));
                self.tremolo_phase += self.tremolo_step;
                if self.tremolo_phase >= 1.0 {
                    self.tremolo_phase -= 1.0;
                }
            } else {
                l[i] = s;
                r[i] = s;
                self.tremolo_phase = 0.0;
            }
        }
    }
}

/// The tine electric piano as a device.
pub fn tine_piano() -> Generated<Tine> {
    Generated::wrap(Tine::new())
}
