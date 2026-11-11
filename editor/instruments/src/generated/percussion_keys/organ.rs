//! A drawbar organ.
//!
//! Ninety-one tonewheels turn all the time, each a sine at the pitch its gears give it (close
//! to equal temperament but not exact, as on the real instrument). A key connects nine of them
//! to the output, one for each drawbar: the octave below, the fifth, the note, and six
//! harmonics above; the drawbars set how much of each. Wheels are shared: two keys that want
//! the same wheel get the same sine, so chords fuse the way they do on the real organ, and the
//! highest and lowest wheels fold back by an octave where the set runs out. A key's nine
//! contacts close within a millisecond or two of each other and each catches its wheel at
//! whatever point it has turned to: that is the key click, at the start of a note and at its
//! end. Percussion adds a short decaying second or third harmonic to a note played from a
//! clear keyboard. The sound then goes through a little amplifier drive and a rotary speaker:
//! a horn for the treble and a drum for the bass, each turning, slow or fast, with the pitch
//! and loudness swing that turning gives.
//!
//! The organ does not respond to key velocity, and has no sustain pedal. Its wheels are shared by
//! every key, so pitch bend moves all of it: of the channels' bends the largest counts.

use super::common::{db, one_pole, Generated, Model};
use crate::params::{Params, CONTROL};
use crate::util::fast_tanh;

/// Parameter ids. The nine drawbars are 1 to 9, lowest pitch first.
pub mod p {
    pub const LEVEL: u32 = 0;
    pub const DRAWBAR: u32 = 1;
    pub const PERCUSSION: u32 = 10;
    pub const PERCUSSION_SLOW: u32 = 11;
    pub const CLICK: u32 = 12;
    pub const ROTARY: u32 = 13;
    pub const DRIVE: u32 = 14;
    pub const TUNE: u32 = 15;
}

pub const DRAWBAR_NAMES: [&str; 9] = ["Drawbar 16", "Drawbar 5 1/3", "Drawbar 8", "Drawbar 4", "Drawbar 2 2/3", "Drawbar 2", "Drawbar 1 3/5", "Drawbar 1 1/3", "Drawbar 1"];

const WHEELS: usize = 91;
/// Semitones from the key to each drawbar's wheel.
const OFFSETS: [i32; 9] = [-12, 7, 0, 12, 19, 24, 28, 31, 36];
/// Gear ratios of the twelve notes, C first: a wheel's pitch is 20 turns a second times its
/// ratio times its number of teeth (2, 4, 8 ... 128, and 192 for the top seven wheels).
const GEARS: [(f64, f64); 12] = [(85.0, 104.0), (71.0, 82.0), (67.0, 73.0), (105.0, 108.0), (103.0, 100.0), (84.0, 77.0), (74.0, 64.0), (98.0, 80.0), (96.0, 74.0), (88.0, 64.0), (67.0, 46.0), (108.0, 70.0)];
/// Level of one drawbar pulled right out, for one key.
const BAR_LEVEL: f32 = 0.035;

/// Pitch of wheel `k` (0 the lowest, the C at 32.7 Hz).
pub fn wheel_hz(k: usize) -> f64 {
    if k < 84 {
        let (a, b) = GEARS[k % 12];
        20.0 * a / b * (1u32 << (k / 12 + 1)) as f64
    } else {
        // the top seven wheels have 192 teeth and sit on the gears of F to B
        let (a, b) = GEARS[k - 84 + 5];
        20.0 * a / b * 192.0
    }
}

/// The wheel a key's drawbar sounds: the lowest octave of the low drawbar and everything past
/// the top wheel fold back by octaves.
fn wheel_of(key: u8, semitones: i32) -> usize {
    let mut k = key as i32 - 36 + 12 + semitones;
    while k < 12 {
        k += 12;
    }
    while k >= WHEELS as i32 {
        k -= 12;
    }
    k as usize
}

/// How long after the key moves each of its nine contacts follows, in fifths of the spread.
fn lag(key: u8, bar: usize) -> u32 {
    ((key as u32 + 1).wrapping_mul(2_654_435_761).rotate_left(bar as u32 * 3) >> 28) % 5
}

#[derive(Clone, Copy)]
struct Key {
    down: bool,
    /// Control steps since the key last moved.
    age: u16,
    id: u32,
}

impl Key {
    /// A key that has been up for a long time: none of its contacts is still opening. (A key
    /// that only just came up sounds its release for a moment.)
    const UP: Key = Key { down: false, age: u16::MAX, id: 0 };
}

/// The turning speaker: a horn above 800 Hz and a drum below, each heard from two sides.
struct Rotary {
    buf: Vec<f32>,
    pos: usize,
    split: f32,
    split_coef: f32,
    top: f32,
    top_coef: f32,
    /// Horn and drum as turning unit arrows, their turn a frame, and their speed in turns a
    /// second.
    horn: (f32, f32),
    drum: (f32, f32),
    horn_turn: (f32, f32),
    drum_turn: (f32, f32),
    horn_hz: f32,
    drum_hz: f32,
    swing: f32,
    /// 0 the dry sound, 1 the speaker.
    mix: f32,
    mix_target: f32,
    mix_coef: f32,
}

impl Rotary {
    fn new() -> Rotary {
        Rotary { buf: vec![0.0; 256], pos: 0, split: 0.0, split_coef: 0.1, top: 0.0, top_coef: 0.5, horn: (1.0, 0.0), drum: (1.0, 0.0), horn_turn: (1.0, 0.0), drum_turn: (1.0, 0.0), horn_hz: 0.8, drum_hz: 0.67, swing: 12.0, mix: 0.0, mix_target: 0.0, mix_coef: 0.001 }
    }

    fn prepare(&mut self, sr: f32) {
        // the horn's mouth moves about a quarter of a millisecond of sound nearer and further
        self.swing = 0.00025 * sr;
        self.buf = vec![0.0; (2.0 * self.swing) as usize + 16];
        self.split_coef = one_pole(800.0, sr);
        self.top_coef = one_pole(6500.0, sr);
        self.mix_coef = one_pole(8.0, sr);
    }

    fn clear(&mut self) {
        self.buf.fill(0.0);
        self.pos = 0;
        self.split = 0.0;
        self.top = 0.0;
        self.horn = (1.0, 0.0);
        self.drum = (1.0, 0.0);
    }

    fn targets(mode: i32) -> (f32, f32) {
        if mode >= 2 {
            (6.8, 5.9)
        } else {
            (0.8, 0.67)
        }
    }

    /// A control step: the motors pull the horn (light, quick) and the drum (heavy, slow)
    /// towards the chosen speed.
    fn control(&mut self, mode: i32, sr: f32) {
        self.mix_target = if mode >= 1 { 1.0 } else { 0.0 };
        let (h, d) = Rotary::targets(mode);
        let dt = CONTROL as f32 / sr;
        let pull = |now: f32, to: f32, up: f32, down: f32| now + (to - now) * (dt / if to > now { up } else { down }).min(1.0);
        self.horn_hz = pull(self.horn_hz, h, 0.7, 1.0);
        self.drum_hz = pull(self.drum_hz, d, 3.5, 4.5);
        let turn = |hz: f32| (std::f32::consts::TAU * hz / sr).sin_cos();
        let (s, c) = turn(self.horn_hz);
        self.horn_turn = (c, s);
        let (s, c) = turn(self.drum_hz);
        self.drum_turn = (c, s);
        // keep the arrows at length 1
        let fix = |a: (f32, f32)| {
            let g = 1.5 - 0.5 * (a.0 * a.0 + a.1 * a.1);
            (a.0 * g, a.1 * g)
        };
        self.horn = fix(self.horn);
        self.drum = fix(self.drum);
    }

    fn settle(&mut self, mode: i32) {
        let (h, d) = Rotary::targets(mode);
        self.horn_hz = h;
        self.drum_hz = d;
        self.mix_target = if mode >= 1 { 1.0 } else { 0.0 };
        self.mix = self.mix_target;
    }

    #[inline]
    fn read(&self, delay: f32) -> f32 {
        let n = self.buf.len();
        let whole = delay as usize;
        let frac = delay - whole as f32;
        let a = (self.pos + n - whole) % n;
        let b = (a + n - 1) % n;
        self.buf[a] + (self.buf[b] - self.buf[a]) * frac
    }

    #[inline]
    fn tick(&mut self, x: f32) -> (f32, f32) {
        self.mix += (self.mix_target - self.mix) * self.mix_coef;
        if self.mix < 1e-4 && self.mix_target == 0.0 {
            self.mix = 0.0;
            return (x, x);
        }
        self.split += (x - self.split) * self.split_coef;
        let low = self.split;
        self.top += (x - low - self.top) * self.top_coef;
        self.pos = (self.pos + 1) % self.buf.len();
        self.buf[self.pos] = self.top;
        let rot = |a: (f32, f32), t: (f32, f32)| (a.0 * t.0 - a.1 * t.1, a.0 * t.1 + a.1 * t.0);
        self.horn = rot(self.horn, self.horn_turn);
        self.drum = rot(self.drum, self.drum_turn);
        // heard from the left (the arrow's first part is 1 when the horn faces it) and from a
        // quarter turn round on the right
        let (hl, hr) = (self.horn.0, -self.horn.1);
        let (dl, dr) = (self.drum.0, -self.drum.1);
        let base = self.swing + 2.0;
        let horn_l = self.read(base - self.swing * hl) * (0.72 + 0.28 * hl);
        let horn_r = self.read(base - self.swing * hr) * (0.72 + 0.28 * hr);
        let l = low * (0.85 + 0.15 * dl) + horn_l;
        let r = low * (0.85 + 0.15 * dr) + horn_r;
        (x + (l - x) * self.mix, x + (r - x) * self.mix)
    }
}

pub struct Organ {
    sr: f32,
    frame: u64,
    keys: [Key; 128],
    down: u32,
    /// Each wheel as a turning unit arrow, and its turn a frame.
    re: [f32; WHEELS],
    im: [f32; WHEELS],
    cr: [f32; WHEELS],
    ci: [f32; WHEELS],
    hz: [f64; WHEELS],
    on: [bool; WHEELS],
    /// How much of each wheel reaches the output now, and what the closed contacts ask for.
    gain: [f32; WHEELS],
    target: [f32; WHEELS],
    /// The percussion's share, falling, and the key that set it off.
    perc: [f32; WHEELS],
    perc_key: [u8; WHEELS],
    perc_fall: f32,
    click_coef: f32,
    /// Control steps over which a key's contacts spread.
    spread: f32,
    /// Cents the wheels are tuned by now: the Tune parameter and the pitch bend.
    tune: f32,
    /// Pitch bend in semitones.
    bend: f32,
    level: f32,
    drive: f32,
    rotary: Rotary,
    rotary_mode: i32,
}

impl Organ {
    pub fn new() -> Organ {
        let mut hz = [0.0; WHEELS];
        for (k, h) in hz.iter_mut().enumerate() {
            *h = wheel_hz(k);
        }
        Organ {
            sr: 48000.0,
            frame: 0,
            keys: [Key::UP; 128],
            down: 0,
            re: [1.0; WHEELS],
            im: [0.0; WHEELS],
            cr: [1.0; WHEELS],
            ci: [0.0; WHEELS],
            hz,
            on: [false; WHEELS],
            gain: [0.0; WHEELS],
            target: [0.0; WHEELS],
            perc: [0.0; WHEELS],
            perc_key: [0; WHEELS],
            perc_fall: 1.0,
            click_coef: 0.05,
            spread: 1.0,
            tune: f32::NAN,
            bend: 0.0,
            level: 1.0,
            drive: 1.0,
            rotary: Rotary::new(),
            rotary_mode: 1,
        }
    }

    fn retune(&mut self, cents: f32) {
        self.tune = cents;
        let ratio = (cents as f64 / 1200.0).exp2();
        for k in 0..WHEELS {
            let f = self.hz[k] * ratio;
            let w = if f < 0.45 * self.sr as f64 { std::f64::consts::TAU * f / self.sr as f64 } else { 0.0 };
            self.cr[k] = w.cos() as f32;
            self.ci[k] = w.sin() as f32;
        }
    }

    fn release(&mut self, key: usize) {
        if self.keys[key].down {
            self.keys[key].down = false;
            self.keys[key].age = 0;
            self.down = self.down.saturating_sub(1);
            for k in 0..WHEELS {
                if self.perc_key[k] == key as u8 {
                    self.perc[k] = 0.0;
                }
            }
        }
    }
}

impl Default for Organ {
    fn default() -> Self {
        Organ::new()
    }
}

/// Gain of a drawbar at `n` (0 pushed in, 8 right out): 3 dB a step.
fn bar_gain(n: f32) -> f32 {
    db((n - 8.0) * 3.0) * n.clamp(0.0, 1.0)
}

impl Model for Organ {
    const NAME: &'static str = "Drawbar organ";
    const TAG: [u8; 4] = *b"GOrg";
    const TAIL: f64 = 0.3;

    fn define(p: &mut Params) {
        p.add("Level", "dB", -24.0, 12.0, 0.0);
        for (i, name) in DRAWBAR_NAMES.iter().enumerate() {
            p.add(name, "", 0.0, 8.0, if i < 3 { 8.0 } else { 0.0 });
        }
        // 0 off, 1 the second harmonic, 2 the third
        p.add_steps("Percussion", "off, second, third", 0.0, 2.0, 0.0, 3);
        p.add_switch("Percussion slow", false);
        p.add("Key click", "", 0.0, 1.0, 0.5);
        // 0 off (the plain organ), 1 slow, 2 fast
        p.add_steps("Rotary speaker", "off, slow, fast", 0.0, 2.0, 1.0, 3);
        p.add("Drive", "", 0.0, 1.0, 0.15);
        p.add("Tune", "cents", -100.0, 100.0, 0.0);
    }

    fn prepare(&mut self, sr: f32, p: &Params) {
        self.sr = sr;
        self.rotary.prepare(sr);
        self.retune(p.cur(p::TUNE));
        self.rotary_mode = p.int(p::ROTARY);
        self.rotary.settle(self.rotary_mode);
    }

    fn reset(&mut self) {
        self.frame = 0;
        self.keys = [Key::UP; 128];
        self.down = 0;
        self.on = [false; WHEELS];
        self.gain = [0.0; WHEELS];
        self.target = [0.0; WHEELS];
        self.perc = [0.0; WHEELS];
        self.rotary.clear();
        self.rotary.settle(self.rotary_mode);
    }

    fn bend(&mut self, semis: &[f32; 16], _p: &Params) {
        self.bend = semis.iter().fold(0.0, |a: f32, s| if s.abs() > a.abs() { *s } else { a });
    }

    fn note_on(&mut self, key: u8, _velocity: f32, _channel: u8, id: u32, p: &Params) {
        let k = key as usize;
        if !self.keys[k].down {
            // percussion sounds only for a note played from a clear keyboard
            let mode = p.int(p::PERCUSSION);
            if mode > 0 && self.down == 0 {
                let w = wheel_of(key, if mode == 1 { 12 } else { 19 });
                self.perc[w] = BAR_LEVEL * 2.0;
                self.perc_key[w] = key;
            }
            self.down += 1;
        }
        self.keys[k] = Key { down: true, age: 0, id };
    }

    fn note_off(&mut self, id: u32, _p: &Params) {
        for k in 0..128 {
            if self.keys[k].down && self.keys[k].id == id {
                self.release(k);
            }
        }
    }

    fn all_notes_off(&mut self, _p: &Params) {
        for k in 0..128 {
            self.release(k);
        }
    }

    fn control(&mut self, p: &Params) {
        let sr = self.sr;
        self.level = db(p.cur(p::LEVEL));
        let cents = p.cur(p::TUNE) + 100.0 * self.bend;
        if cents != self.tune {
            self.retune(cents);
        }
        // more click: the contacts make and break faster
        let seconds = 0.004 * (0.04f32).powf(p.cur(p::CLICK).clamp(0.0, 1.0));
        self.click_coef = one_pole(1.0 / (std::f32::consts::TAU * seconds), sr);
        self.spread = 0.0004 * sr / CONTROL as f32;
        self.drive = db(18.0 * p.cur(p::DRIVE).clamp(0.0, 1.0));
        // percussion: about a fifth of a second, or a second
        let fall = if p.on(p::PERCUSSION_SLOW) { 2.5 } else { 0.6 };
        self.perc_fall = (-6.907_755 / (fall * sr / CONTROL as f32)).exp();
        self.rotary_mode = p.int(p::ROTARY);
        self.rotary.control(self.rotary_mode, sr);
        // what the closed contacts ask of each wheel
        let mut bars = [0f32; 9];
        for (j, b) in bars.iter_mut().enumerate() {
            *b = BAR_LEVEL * bar_gain(p.cur(p::DRAWBAR + j as u32));
        }
        self.target = [0.0; WHEELS];
        let window = (5.0 * self.spread) as u16 + 2;
        for key in 0..128usize {
            let k = self.keys[key];
            if !k.down && k.age > window {
                continue;
            }
            for (j, bar) in bars.iter().enumerate() {
                let at = (lag(key as u8, j) as f32 * self.spread) as u16;
                let closed = if k.down { k.age >= at } else { k.age < at };
                if closed && *bar > 0.0 {
                    self.target[wheel_of(key as u8, OFFSETS[j])] += *bar;
                }
            }
            self.keys[key].age = k.age.saturating_add(1);
        }
        for k in 0..WHEELS {
            if self.perc[k] > 0.0 {
                self.perc[k] *= self.perc_fall;
                if self.perc[k] < 1e-6 {
                    self.perc[k] = 0.0;
                }
            }
            let want = self.target[k] + self.perc[k] > 0.0;
            if want && !self.on[k] {
                // the wheel never stopped turning: pick it up where it is now
                let turns = self.hz[k] * (self.tune as f64 / 1200.0).exp2() * self.frame as f64 / sr as f64;
                let (s, c) = (std::f64::consts::TAU * turns.fract()).sin_cos();
                self.re[k] = c as f32;
                self.im[k] = s as f32;
                self.on[k] = true;
            } else if self.on[k] {
                if !want && self.gain[k].abs() < 1e-6 {
                    self.on[k] = false;
                    self.gain[k] = 0.0;
                } else {
                    let g = 1.5 - 0.5 * (self.re[k] * self.re[k] + self.im[k] * self.im[k]);
                    self.re[k] *= g;
                    self.im[k] *= g;
                }
            }
        }
    }

    fn render(&mut self, l: &mut [f32], r: &mut [f32], _p: &Params) {
        let n = l.len();
        let coef = self.click_coef;
        for k in 0..WHEELS {
            if !self.on[k] {
                continue;
            }
            let (cr, ci) = (self.cr[k], self.ci[k]);
            let (mut a, mut b, mut g) = (self.re[k], self.im[k], self.gain[k]);
            let want = self.target[k] + self.perc[k];
            for o in l.iter_mut().take(n) {
                let t = a * cr - b * ci;
                b = a * ci + b * cr;
                a = t;
                g += (want - g) * coef;
                *o += b * g;
            }
            self.re[k] = a;
            self.im[k] = b;
            self.gain[k] = g;
        }
        // the amplifier, then the speaker
        let drive = self.drive;
        let back = self.level / drive.powf(0.7);
        for i in 0..n {
            let x = fast_tanh(l[i] * drive) * back;
            let (a, b) = self.rotary.tick(x);
            l[i] = a;
            r[i] = b;
        }
        self.frame += n as u64;
    }
}

/// The drawbar organ as a device.
pub fn drawbar_organ() -> Generated<Organ> {
    Generated::wrap(Organ::new())
}
