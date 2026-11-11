//! The drum sampler: 16 pads on keys 36 to 51 (the base key is a parameter), each with one
//! sample, tune, decay, gain, pan, reverse and a choke group.
//!
//! Hits are one-shots: note offs are ignored. A hit on a pad in choke group g fades out every
//! voice of group g (the same pad included, so an open hat cuts itself and the closed hat) over
//! `alloc::STEAL_MS`. Pads without a group overlap freely. Up to 64 voices; past that the oldest
//! fades out.
//!
//! Samples belong to the host: `set_pad` swaps one (off the audio thread) and stops that pad's
//! voices. The saved state holds the parameters only.

use crate::alloc::{self, VoiceSlot};
use crate::params::{Params, CONTROL};
use crate::sample::SampleBuf;
use crate::util::{db2a, pan_gains, Cursor};
use engine::{Device, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};
use std::sync::Arc;

pub const PADS: usize = 16;
pub const MAX_VOICES: usize = 64;
/// Decay at this value or above lets the sample play out.
pub const DECAY_FULL_MS: f64 = 10000.0;
/// Fade at the end of a decay, once it is 60 dB down.
const END_FADE_MS: f32 = 2.0;

/// Parameter ids: `pad(i, KEY)` for pad i in 0..16, then the shared ones.
pub mod p {
    pub const PAD_N: u32 = 6;
    pub const TUNE: u32 = 0;
    pub const DECAY: u32 = 1;
    pub const GAIN: u32 = 2;
    pub const PAN: u32 = 3;
    pub const CHOKE: u32 = 4;
    pub const REVERSE: u32 = 5;
    pub const fn pad(i: u32, k: u32) -> u32 {
        i * PAD_N + k
    }
    pub const MASTER: u32 = 96;
    pub const VEL_AMP: u32 = 97;
    pub const BASE_KEY: u32 = 98;
    /// Retired: reading is always band-limited (linear reading aliased when pitching up and
    /// dulled the top). Kept so older states load.
    pub const INTERP: u32 = 99;
}

#[derive(Clone, Copy, Default)]
struct Voice {
    on: bool,
    fade: bool,
    pad: usize,
    group: i32,
    age: u64,
    pos: f64,
    step: f64,
    reverse: bool,
    vel: f32,
    env: f32,
    /// per-frame multiplier of the decay (1 = play out)
    mul: f32,
    /// choke or end fade: frames left and the amount taken off per frame
    fade_left: u32,
    fade_step: f32,
    gl: f32,
    gr: f32,
    gls: f32,
    grs: f32,
}

impl VoiceSlot for Voice {
    fn active(&self) -> bool {
        self.on
    }
    fn released(&self) -> bool {
        // one-shots: the decaying ones count as released for stealing
        self.mul < 1.0
    }
    fn fading(&self) -> bool {
        self.fade
    }
    fn level(&self) -> f32 {
        self.env
    }
    fn age(&self) -> u64 {
        self.age
    }
}

pub struct Drums {
    params: Params,
    pads: Vec<Option<Arc<SampleBuf>>>,
    voices: Vec<Voice>,
    age: u64,
    sr: f64,
    frame: u64,
}

impl Default for Drums {
    fn default() -> Self {
        Drums::new()
    }
}

impl Drums {
    pub fn new() -> Drums {
        let mut ps = Params::new();
        for i in 0..PADS {
            let n = format!("Pad {}", i + 1);
            ps.add(&format!("{n} tune"), "st", -24.0, 24.0, 0.0);
            ps.add(&format!("{n} decay"), "ms", 5.0, DECAY_FULL_MS, DECAY_FULL_MS);
            ps.add(&format!("{n} gain"), "dB", -60.0, 12.0, 0.0);
            ps.add(&format!("{n} pan"), "", -1.0, 1.0, 0.0);
            ps.add_steps(&format!("{n} choke group"), "none, 1, 2, 3, 4, 5, 6, 7, 8", 0.0, 8.0, 0.0, 9);
            ps.add_switch(&format!("{n} reverse"), false);
        }
        ps.add("Gain", "dB", -60.0, 12.0, 0.0);
        ps.add("Velocity to level", "", 0.0, 1.0, 0.8);
        ps.add_steps("Base key", "", 0.0, 112.0, 36.0, 113);
        ps.add_steps("Interpolation", "linear, sinc", 0.0, 1.0, 1.0, 2);
        ps.retire(p::INTERP);
        Drums { params: ps, pads: vec![None; PADS], voices: vec![Voice::default(); MAX_VOICES + alloc::SPARE], age: 0, sr: 48000.0, frame: 0 }
    }

    /// Put a sample on pad `i` (or clear it). Stops that pad's voices. Not for the audio thread.
    pub fn set_pad(&mut self, i: usize, sample: Option<Arc<SampleBuf>>) {
        for v in self.voices.iter_mut().filter(|v| v.on && v.pad == i) {
            *v = Voice::default();
        }
        self.pads[i] = sample;
    }

    pub fn pad(&self, i: usize) -> Option<&Arc<SampleBuf>> {
        self.pads[i].as_ref()
    }

    pub fn param_id(&self, name: &str) -> Option<u32> {
        self.params.id_of(name)
    }

    fn fade(v: &mut Voice, frames: f32) {
        let n = frames.max(1.0);
        v.fade = true;
        v.fade_left = n as u32;
        v.fade_step = v.env / n;
    }

    fn pad_gains(&self, i: usize, vel: f32) -> (f32, f32) {
        let ps = &self.params;
        let va = ps.cur(p::VEL_AMP);
        let g = db2a(ps.cur(p::pad(i as u32, p::GAIN)) + ps.cur(p::MASTER)) * (1.0 - va + va * vel * vel);
        let (l, r) = pan_gains(ps.cur(p::pad(i as u32, p::PAN)));
        (l * g, r * g)
    }

    fn hit(&mut self, key: u8, vel: f32) {
        let base = self.params.int(p::BASE_KEY);
        let i = key as i32 - base;
        if !(0..PADS as i32).contains(&i) {
            return;
        }
        let i = i as usize;
        let Some(smp) = &self.pads[i] else { return };
        let ps = &self.params;
        let group = ps.int(p::pad(i as u32, p::CHOKE));
        let choke = (alloc::STEAL_MS as f64 / 1000.0 * self.sr) as f32;
        if group > 0 {
            for v in self.voices.iter_mut().filter(|v| v.on && !v.fade && v.group == group) {
                Drums::fade(v, choke);
            }
        }
        let frames = smp.frames();
        let step = smp.rate / self.sr * (ps.cur(p::pad(i as u32, p::TUNE)) as f64 / 12.0).exp2();
        let decay = ps.get(p::pad(i as u32, p::DECAY));
        let mul = if decay >= DECAY_FULL_MS { 1.0 } else { 10f64.powf(-3.0 / (decay / 1000.0 * self.sr)) as f32 };
        let reverse = ps.on(p::pad(i as u32, p::REVERSE));
        let pick = alloc::pick(&self.voices, MAX_VOICES);
        if let Some(s) = pick.steal {
            Drums::fade(&mut self.voices[s], choke);
        }
        let (gl, gr) = self.pad_gains(i, vel);
        self.age += 1;
        self.voices[pick.slot] = Voice {
            on: true,
            pad: i,
            group,
            age: self.age,
            pos: if reverse { frames as f64 - 1.0 } else { 0.0 },
            step,
            reverse,
            vel,
            env: 1.0,
            mul,
            gl,
            gr,
            ..Voice::default()
        };
    }

    fn control(&mut self) {
        let k = CONTROL as f32;
        for n in 0..self.voices.len() {
            if !self.voices[n].on {
                continue;
            }
            let (gl, gr) = self.pad_gains(self.voices[n].pad, self.voices[n].vel);
            let v = &mut self.voices[n];
            v.gls = (gl - v.gl) / k;
            v.grs = (gr - v.gr) / k;
        }
    }

    fn render(&mut self, ol: &mut [f32], or: &mut [f32], from: usize, to: usize) {
        let end_fade = END_FADE_MS / 1000.0 * self.sr as f32;
        for v in self.voices.iter_mut().filter(|v| v.on) {
            let Some(smp) = &self.pads[v.pad] else {
                v.on = false;
                continue;
            };
            let frames = smp.frames() as f64;
            for k in from..to {
                if (!v.reverse && v.pos >= frames) || (v.reverse && v.pos < 0.0) {
                    v.on = false;
                    break;
                }
                let (a, b) = smp.read(v.pos, v.step);
                ol[k] += a * v.env * v.gl;
                or[k] += b * v.env * v.gr;
                v.pos += if v.reverse { -v.step } else { v.step };
                v.gl += v.gls;
                v.gr += v.grs;
                if v.fade_left > 0 {
                    v.env -= v.fade_step;
                    v.fade_left -= 1;
                    if v.fade_left == 0 {
                        v.on = false;
                        break;
                    }
                } else {
                    v.env *= v.mul;
                    if v.env < 0.001 {
                        Drums::fade(v, end_fade);
                    }
                }
            }
            if !v.on {
                *v = Voice::default();
            }
        }
    }
}

impl Device for Drums {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Drum sampler".into(), kind: DeviceKind::Instrument, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        self.params.infos()
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
        self.params.prepare(sample_rate);
    }
    fn latency(&self) -> u32 {
        0
    }
    fn tail(&self) -> Tail {
        // the longest pad sample at its slowest playback
        let mut t = 0f64;
        for (i, s) in self.pads.iter().enumerate() {
            if let Some(s) = s {
                let step = s.rate / self.sr * (self.params.get(p::pad(i as u32, p::TUNE)) / 12.0).exp2();
                t = t.max(s.frames() as f64 / step);
            }
        }
        Tail::Frames(t.ceil() as u64 + 64)
    }
    fn process(&mut self, c: ProcessCtx<'_>) {
        let ProcessCtx { frames, output, events, automation, .. } = c;
        let [ol, or] = output;
        ol[..frames].fill(0.0);
        or[..frames].fill(0.0);
        let mut cur = Cursor::default();
        let mut i = 0;
        while i < frames {
            if self.frame % CONTROL as u64 == 0 {
                self.params.control(automation, i);
                self.control();
            }
            while let Some(e) = cur.due(events, i) {
                match *e {
                    Event::NoteOn { key, velocity, .. } => self.hit(key, velocity),
                    Event::NoteOff { .. } => {}
                    Event::AllNotesOff { .. } => {
                        let f = (alloc::STEAL_MS as f64 / 1000.0 * self.sr) as f32;
                        for v in self.voices.iter_mut().filter(|v| v.on && !v.fade) {
                            Drums::fade(v, f);
                        }
                    }
                    Event::Param { id, value, .. } => self.params.set_smooth(id, value),
                    // pads are one-shots at their own tuning: bend, controllers and note
                    // expressions don't apply
                    _ => {}
                }
            }
            let to_ctrl = CONTROL - (self.frame % CONTROL as u64) as usize;
            let end = (i + to_ctrl).min(frames).min(cur.next_offset(events, frames).max(i + 1));
            self.render(ol, or, i, end);
            self.frame += (end - i) as u64;
            i = end;
        }
    }
    fn reset(&mut self) {
        for v in self.voices.iter_mut() {
            *v = Voice::default();
        }
        self.params.settle();
        self.frame = 0;
    }
    fn param(&self, id: u32) -> f64 {
        self.params.get(id)
    }
    fn set_param(&mut self, id: u32, value: f64) {
        self.params.set(id, value);
    }
    fn save_state(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.params.save(b"IDRM", &mut out);
        out
    }
    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        let rest = self.params.load(b"IDRM", data)?;
        if !rest.is_empty() {
            return Err("state has extra bytes".into());
        }
        Ok(())
    }
}
