use super::{db2a, Cursor};
use crate::device::{load_params, save_params, Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};

const WAVE: u32 = 0;
const ATTACK: u32 = 1;
const RELEASE: u32 = 2;
const GAIN: u32 = 3;
pub(crate) const VOICES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wave {
    Sine,
    Saw,
}

/// Linear attack, sustain at 1, exponential-like linear release; per frame.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Env {
    pub level: f32,
    pub stage: u8, // 0 off, 1 attack, 2 sustain, 3 release
    pub rel_step: f32,
}

impl Env {
    #[inline]
    pub fn next(&mut self, att_step: f32, rel_frames: f32) -> f32 {
        match self.stage {
            1 => {
                self.level += att_step;
                if self.level >= 1.0 {
                    self.level = 1.0;
                    self.stage = 2;
                }
            }
            3 => {
                if self.rel_step == 0.0 {
                    self.rel_step = self.level / rel_frames.max(1.0);
                }
                self.level -= self.rel_step;
                if self.level <= 0.0 {
                    self.level = 0.0;
                    self.stage = 0;
                }
            }
            _ => {}
        }
        self.level
    }
    pub fn release(&mut self) {
        if self.stage == 1 || self.stage == 2 {
            self.stage = 3;
            self.rel_step = 0.0;
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Voice {
    key: u8,
    channel: u8,
    id: u32,
    vel: f32,
    phase: f64,
    inc: f64,
    env: Env,
    age: u64,
}

/// A test instrument: sine or band-limited saw (polyBLEP), 16 voices, attack and release.
pub struct TestSynth {
    wave: Wave,
    attack_ms: f32,
    release_ms: f32,
    gain_db: f32,
    sr: f64,
    voices: [Voice; VOICES],
    age: u64,
}

impl TestSynth {
    pub fn new(wave: Wave) -> TestSynth {
        TestSynth { wave, attack_ms: 2.0, release_ms: 80.0, gain_db: -12.0, sr: 48000.0, voices: [Voice::default(); VOICES], age: 0 }
    }

    fn note_on(&mut self, key: u8, vel: f32, channel: u8, id: u32) {
        let slot = match self.voices.iter().position(|v| v.env.stage == 0) {
            Some(i) => i,
            None => (0..VOICES).min_by_key(|&i| self.voices[i].age).unwrap(),
        };
        self.age += 1;
        let hz = 440.0 * 2f64.powf((key as f64 - 69.0) / 12.0);
        self.voices[slot] = Voice { key, channel, id, vel, phase: 0.0, inc: hz / self.sr, env: Env { level: 0.0, stage: 1, rel_step: 0.0 }, age: self.age };
    }
}

#[inline]
fn poly_blep(t: f64, dt: f64) -> f64 {
    if t < dt {
        let x = t / dt;
        x + x - x * x - 1.0
    } else if t > 1.0 - dt {
        let x = (t - 1.0) / dt;
        x * x + x + x + 1.0
    } else {
        0.0
    }
}

impl Device for TestSynth {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Test synth".into(), kind: DeviceKind::Instrument, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![
            ParamInfo::new(WAVE, "Wave", "", 0.0, 1.0, 0.0).stepped(2),
            ParamInfo::new(ATTACK, "Attack", "ms", 0.0, 2000.0, 2.0),
            ParamInfo::new(RELEASE, "Release", "ms", 1.0, 5000.0, 80.0),
            ParamInfo::new(GAIN, "Gain", "dB", -60.0, 0.0, -12.0),
        ]
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
    }
    fn tail(&self) -> Tail {
        Tail::Frames((self.release_ms as f64 / 1000.0 * self.sr).ceil() as u64)
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let [ol, or] = c.output;
        let att = (self.attack_ms as f64 / 1000.0 * self.sr).max(1.0);
        let att_step = (1.0 / att) as f32;
        let rel = (self.release_ms as f64 / 1000.0 * self.sr) as f32;
        let g = db2a(self.gain_db);
        let mut cur = Cursor::default();
        for i in 0..c.frames {
            while let Some(e) = cur.due(c.events, i) {
                match *e {
                    Event::NoteOn { key, velocity, channel, id, .. } => self.note_on(key, velocity, channel, id),
                    Event::NoteOff { key, channel, id, .. } => {
                        for v in self.voices.iter_mut().filter(|v| v.env.stage != 0 && v.id == id && v.key == key && v.channel == channel) {
                            v.env.release();
                        }
                    }
                    Event::AllNotesOff { .. } => self.voices.iter_mut().for_each(|v| v.env.release()),
                    Event::Param { id, value, .. } => self.set_param(id, value),
                    // a test device: no expression (the instruments crate has the real ones)
                    _ => {}
                }
            }
            let mut s = 0f64;
            for v in self.voices.iter_mut() {
                if v.env.stage == 0 {
                    continue;
                }
                let a = v.env.next(att_step, rel) as f64 * v.vel as f64;
                let x = match self.wave {
                    Wave::Sine => (2.0 * std::f64::consts::PI * v.phase).sin(),
                    Wave::Saw => 2.0 * v.phase - 1.0 - poly_blep(v.phase, v.inc),
                };
                s += x * a;
                v.phase += v.inc;
                if v.phase >= 1.0 {
                    v.phase -= 1.0;
                }
            }
            let y = s as f32 * g;
            ol[i] = y;
            or[i] = y;
        }
    }
    fn reset(&mut self) {
        self.voices = [Voice::default(); VOICES];
    }
    fn param(&self, id: u32) -> f64 {
        match id {
            WAVE => (self.wave == Wave::Saw) as u32 as f64,
            ATTACK => self.attack_ms as f64,
            RELEASE => self.release_ms as f64,
            GAIN => self.gain_db as f64,
            _ => 0.0,
        }
    }
    fn set_param(&mut self, id: u32, value: f64) {
        let v = value as f32;
        match id {
            WAVE => self.wave = if value >= 0.5 { Wave::Saw } else { Wave::Sine },
            ATTACK => self.attack_ms = v.clamp(0.0, 2000.0),
            RELEASE => self.release_ms = v.clamp(1.0, 5000.0),
            GAIN => self.gain_db = v.clamp(-60.0, 0.0),
            _ => {}
        }
    }
    fn save_state(&self) -> Vec<u8> {
        save_params(b"TSYN", self)
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        load_params(b"TSYN", self, data)
    }
}
