use super::db2a;
use super::synth::Env;
use super::Cursor;
use crate::clip::AudioData;
use crate::device::{load_params, save_params, Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};
use std::sync::Arc;

const ROOT: u32 = 0;
const ATTACK: u32 = 1;
const RELEASE: u32 = 2;
const GAIN: u32 = 3;
const ONE_SHOT: u32 = 4;
const VOICES: usize = 32;

#[derive(Clone, Copy, Debug, Default)]
struct Voice {
    key: u8,
    channel: u8,
    id: u32,
    vel: f32,
    pos: f64,
    rate: f64,
    env: Env,
    age: u64,
}

/// Plays one sample per note, pitched from its root key (linear interpolation), 32 voices.
/// One-shot mode plays to the sample end and ignores note offs (drums).
pub struct Sampler {
    data: Arc<AudioData>,
    root: f32,
    attack_ms: f32,
    release_ms: f32,
    gain_db: f32,
    one_shot: bool,
    sr: f64,
    voices: [Voice; VOICES],
    age: u64,
}

impl Sampler {
    /// `data` at the engine's rate. root: the MIDI key the sample sounds at.
    pub fn new(data: Arc<AudioData>, root: f32) -> Sampler {
        Sampler { data, root: root.clamp(0.0, 127.0), attack_ms: 1.0, release_ms: 60.0, gain_db: 0.0, one_shot: false, sr: 48000.0, voices: [Voice::default(); VOICES], age: 0 }
    }
    pub fn one_shot(mut self, on: bool) -> Sampler {
        self.one_shot = on;
        self
    }

    fn note_on(&mut self, key: u8, vel: f32, channel: u8, id: u32) {
        let slot = match self.voices.iter().position(|v| v.env.stage == 0) {
            Some(i) => i,
            None => (0..VOICES).min_by_key(|&i| self.voices[i].age).unwrap(),
        };
        self.age += 1;
        let rate = 2f64.powf((key as f64 - self.root as f64) / 12.0);
        self.voices[slot] = Voice { key, channel, id, vel, pos: 0.0, rate, env: Env { level: 0.0, stage: 1, rel_step: 0.0 }, age: self.age };
    }
}

impl Device for Sampler {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Sampler".into(), kind: DeviceKind::Instrument, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![
            ParamInfo::new(ROOT, "Root key", "", 0.0, 127.0, 60.0),
            ParamInfo::new(ATTACK, "Attack", "ms", 0.0, 2000.0, 1.0),
            ParamInfo::new(RELEASE, "Release", "ms", 1.0, 5000.0, 60.0),
            ParamInfo::new(GAIN, "Gain", "dB", -60.0, 12.0, 0.0),
            ParamInfo::new(ONE_SHOT, "One shot", "", 0.0, 1.0, 0.0).stepped(2),
        ]
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
    }
    fn tail(&self) -> Tail {
        if self.one_shot {
            Tail::Frames(self.data.frames() as u64 * 4)
        } else {
            Tail::Frames((self.release_ms as f64 / 1000.0 * self.sr).ceil() as u64)
        }
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let [ol, or] = c.output;
        let att = (self.attack_ms as f64 / 1000.0 * self.sr).max(1.0);
        let att_step = (1.0 / att) as f32;
        let rel = (self.release_ms as f64 / 1000.0 * self.sr) as f32;
        let g = db2a(self.gain_db);
        // a second handle to the sample (no allocation), so voices can change while reading it
        let data = self.data.clone();
        let (dl, dr) = (data.left(), data.right());
        let m = dl.len();
        let mut cur = Cursor::default();
        for i in 0..c.frames {
            while let Some(e) = cur.due(c.events, i) {
                match *e {
                    Event::NoteOn { key, velocity, channel, id, .. } => self.note_on(key, velocity, channel, id),
                    Event::NoteOff { key, channel, id, .. } => {
                        if !self.one_shot {
                            for v in self.voices.iter_mut().filter(|v| v.env.stage != 0 && v.id == id && v.key == key && v.channel == channel) {
                                v.env.release();
                            }
                        }
                    }
                    Event::AllNotesOff { .. } => self.voices.iter_mut().for_each(|v| v.env.release()),
                    Event::Param { id, value, .. } => self.set_param(id, value),
                    // a test device: no expression (the instruments crate has the real ones)
                    _ => {}
                }
            }
            let (mut sl, mut sr) = (0f32, 0f32);
            for v in self.voices.iter_mut() {
                if v.env.stage == 0 {
                    continue;
                }
                let k = v.pos as usize;
                if k + 1 >= m {
                    v.env.stage = 0;
                    continue;
                }
                let f = (v.pos - k as f64) as f32;
                let a = v.env.next(att_step, rel) * v.vel;
                sl += (dl[k] + (dl[k + 1] - dl[k]) * f) * a;
                sr += (dr[k] + (dr[k + 1] - dr[k]) * f) * a;
                v.pos += v.rate;
            }
            ol[i] = sl * g;
            or[i] = sr * g;
        }
    }
    fn reset(&mut self) {
        self.voices = [Voice::default(); VOICES];
    }
    fn param(&self, id: u32) -> f64 {
        match id {
            ROOT => self.root as f64,
            ATTACK => self.attack_ms as f64,
            RELEASE => self.release_ms as f64,
            GAIN => self.gain_db as f64,
            ONE_SHOT => self.one_shot as u32 as f64,
            _ => 0.0,
        }
    }
    fn set_param(&mut self, id: u32, value: f64) {
        let v = value as f32;
        match id {
            ROOT => self.root = v.clamp(0.0, 127.0),
            ATTACK => self.attack_ms = v.clamp(0.0, 2000.0),
            RELEASE => self.release_ms = v.clamp(1.0, 5000.0),
            GAIN => self.gain_db = v.clamp(-60.0, 12.0),
            ONE_SHOT => self.one_shot = value >= 0.5,
            _ => {}
        }
    }
    /// Parameters only: the sample comes from the song (the model gives it when it builds the
    /// device).
    fn save_state(&self) -> Vec<u8> {
        save_params(b"SMPL", self)
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        load_params(b"SMPL", self, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::Transport;

    #[test]
    fn an_octave_up_plays_twice_as_fast() {
        let data = Arc::new(AudioData::mono((0..100).map(|i| i as f32).collect()));
        let mut s = Sampler::new(data, 60.0);
        s.set_param(ATTACK, 0.0);
        s.prepare(48000.0, 64);
        let ev = [Event::NoteOn { offset: 0, key: 72, velocity: 1.0, channel: 0, id: 1 }];
        let (mut l, mut r) = (vec![0f32; 8], vec![0f32; 8]);
        let z = vec![0f32; 8];
        let t = Transport::default();
        s.process(ProcessCtx { frames: 8, input: [&z, &z], output: [&mut l, &mut r], sidechain: None, events: &ev, automation: &[], transport: &t });
        assert_eq!(&l[1..5], &[2.0, 4.0, 6.0, 8.0]);
    }
}
