//! The note-clip instrument: `edit.play_notes` of the Python renderer as an engine device, so a
//! song's note clips sound the same as they did in `render.py`.
//!
//! One sample plays as a mono instrument per channel. Each note re-pitches the sample from its
//! measured root by reading it at a rate (linear interpolation, like a simple sampler). With glide
//! on, a note that starts at or before the end of the note before it slides the pitch over the
//! glide time without restarting the sample. Otherwise the new note restarts the sample and chokes
//! the old one (3 ms). A note off fades the voice over the release time. Every voice fades in over
//! 0.5 ms.
//!
//! Slides: a CC 65 (portamento) point of 1 on a channel makes its next note slide from the note
//! before it, as a slide note (`~` in note text) does in `play_notes`: over the glide time, or
//! `SLIDE_MS` when glide is off. The mapping lengthens the note before a slide note to reach it,
//! so the sound holds across a gap.
//!
//! Pan and fine pitch: a note's `Pan` note expression is a balance like a track's pan (the far
//! side keeps its level, the near side drops to 1 - |pan|), and its `Tuning` expression adds
//! semitones to its pitch (the `p` and `c` marks of note text; the mapping sends them at the note
//! on). A legato note starts centred and in tune unless its own expressions follow, as each note
//! of a slide chain in `play_notes` has its own pan and pitch.
//!
//! Channels: the mapping gives each note clip a channel (`Program`: its sample, root, glide,
//! release and gain), so clips on one track play apart from each other, as `render.py` renders
//! each clip on its own.
//!
//! One difference from `play_notes`, which knows the whole clip ahead: when a note restarts the
//! sample during the release of the note before it, `play_notes` shortens that release so it ends
//! with the choke. A real-time instrument can't know the next note at the note off, so here the
//! release keeps its length and the choke cuts it. This differs only when the gap between the two
//! notes is shorter than the release minus 3 ms; notes that touch or overlap match exactly.

use engine::clip::AudioData;
use engine::device::{Device, DeviceInfo, DeviceKind, Event, Expression, ParamInfo, ProcessCtx, Tail};
use std::sync::Arc;

pub const CHOKE_S: f64 = 0.003;
pub const ATTACK_S: f64 = 0.0005;
/// The slide time of a slide note in a clip without glide (edit.SLIDE_MS).
pub const SLIDE_MS: f64 = 60.0;
/// The controller that makes a channel's next note slide (MIDI portamento on/off).
pub const SLIDE_CC: u8 = 65;
/// Semitones at full pitch bend for song note clips played from a sample: a bend control value
/// is semitones / BEND_SCALE (the bend range of a clip is for instruments).
pub const BEND_SCALE: f64 = 48.0;
const VOICES: usize = 64;

/// What one channel plays.
#[derive(Clone, Debug)]
pub struct Program {
    pub data: Arc<AudioData>,
    /// Measured root of the sample, MIDI with cents.
    pub root: f64,
    /// Glide time in ms (0: off).
    pub glide_ms: f64,
    pub release_ms: f64,
    /// Linear gain of the clip.
    pub gain: f32,
}

#[derive(Clone, Copy, Debug, Default)]
struct Voice {
    live: bool,
    chan: u8,
    prog: usize,
    pos: f64,
    /// Pitch of the note playing (the glide target).
    pitch: f64,
    glide_from: f64,
    /// Frames since the glide started; >= glide_m: no glide.
    glide_k: u32,
    /// Length of the glide in frames.
    glide_m: u32,
    note_id: u32,
    vel: f32,
    /// Balance, -1 (left) to 1 (right).
    pan: f32,
    age: u32,
    /// The voice's note is off: release (k frames into m).
    released: bool,
    rel_k: u32,
    rel_m: u32,
    /// The note off came this frame; the release starts unless a legato note follows.
    off_pending: bool,
    choking: bool,
    choke_k: u32,
    choke_m: u32,
}

/// The note-clip instrument (see the module text).
pub struct NotePlayer {
    progs: Vec<Program>,
    /// Per program, in frames: glide (0 = off), release, at the prepared rate.
    glide: Vec<u32>,
    /// Per program: the glide of a slide note, in frames (glide, else SLIDE_MS).
    slide: Vec<u32>,
    release: Vec<u32>,
    choke: u32,
    attack: u32,
    sr: f64,
    voices: [Voice; VOICES],
    /// Per channel: index of its current voice + 1 (0 = none).
    cur: [u16; 256],
    /// Channel -> program.
    chan_prog: [u16; 256],
    /// Per channel: its next note slides (SLIDE_CC).
    slide_next: [bool; 256],
    /// Per channel (the first 16): the clip's pitch bend in semitones.
    bend: [f64; 16],
    tail: u64,
}

impl NotePlayer {
    /// `chan_prog[c]` is the program channel c plays (programs.len() > that index).
    pub fn new(progs: Vec<Program>, chan_prog: &[usize]) -> NotePlayer {
        let mut cp = [0u16; 256];
        for (c, p) in chan_prog.iter().enumerate().take(256) {
            cp[c] = *p as u16;
        }
        let mut np = NotePlayer {
            progs,
            glide: vec![],
            slide: vec![],
            release: vec![],
            choke: 0,
            attack: 0,
            sr: 0.0,
            voices: [Voice::default(); VOICES],
            cur: [0; 256],
            chan_prog: cp,
            slide_next: [false; 256],
            bend: [0.0; 16],
            tail: 0,
        };
        np.prepare(48000.0, 512);
        np
    }

    fn start_release(v: &mut Voice, rel: u32) {
        if v.released {
            return;
        }
        v.released = true;
        v.rel_k = 0;
        // a note off during a choke: the release ends with the choke (play_notes: m = b - off)
        v.rel_m = if v.choking { v.choke_m.saturating_sub(v.choke_k).min(rel) } else { rel };
        if v.rel_m == 0 {
            v.live = false;
        }
    }

    fn note_on(&mut self, chan: u8, key: u8, vel: f32, id: u32) {
        let pi = self.chan_prog[chan as usize] as usize;
        let slide = std::mem::take(&mut self.slide_next[chan as usize]);
        let gl = if slide { self.slide[pi] } else { self.glide[pi] };
        let cur = self.cur[chan as usize];
        if cur > 0 {
            let v = &mut self.voices[cur as usize - 1];
            if v.live && gl > 0 && (!v.released || v.off_pending) && !v.choking {
                // legato: slide from the last note's pitch, keep the sample going
                v.glide_from = v.pitch;
                v.pitch = key as f64;
                v.glide_k = 0;
                v.glide_m = gl;
                v.note_id = id;
                v.pan = 0.0;
                v.off_pending = false;
                return;
            }
            if v.live {
                // restart: the old voice ends at min(its release end, now + choke)
                let choke = self.choke;
                if v.off_pending {
                    // its note ends this frame: release and choke start together (m = min(rel, choke))
                    let rel = self.release[v.prog];
                    v.off_pending = false;
                    v.released = true;
                    v.rel_k = 0;
                    v.rel_m = rel.min(choke);
                    if v.rel_m == 0 {
                        v.live = false;
                    }
                    v.choking = v.live;
                    v.choke_k = 0;
                    v.choke_m = v.rel_m;
                } else if !v.choking {
                    let left = if v.released { v.rel_m.saturating_sub(v.rel_k) } else { u32::MAX };
                    v.choking = true;
                    v.choke_k = 0;
                    v.choke_m = choke.min(left);
                    if v.choke_m == 0 {
                        v.live = false;
                    }
                }
            }
        }
        // a free voice, else the one nearest its end
        let slot = match self.voices.iter().position(|v| !v.live) {
            Some(s) => s,
            None => (0..VOICES).max_by_key(|&k| self.voices[k].age).unwrap_or(0),
        };
        self.voices[slot] = Voice {
            live: true,
            chan,
            prog: pi,
            pos: 0.0,
            pitch: key as f64,
            glide_from: key as f64,
            glide_k: u32::MAX,
            note_id: id,
            vel,
            ..Voice::default()
        };
        self.cur[chan as usize] = slot as u16 + 1;
    }

    fn event(&mut self, e: &Event) {
        match *e {
            Event::NoteOff { channel, id, .. } => {
                // the channel's voice, or one a restart is choking (its note can end during the choke)
                for v in self.voices.iter_mut() {
                    if v.live && v.chan == channel && v.note_id == id && !v.released {
                        v.off_pending = true;
                    }
                }
            }
            Event::NoteOn { channel, key, velocity, id, .. } => self.note_on(channel, key, velocity, id),
            Event::AllNotesOff { .. } => {
                for v in self.voices.iter_mut().filter(|v| v.live) {
                    v.off_pending = true;
                }
                self.slide_next = [false; 256];
            }
            Event::Cc { channel, cc: SLIDE_CC, value, .. } => self.slide_next[channel as usize] = value >= 0.5,
            Event::NoteExpression { channel, key, id, kind, value, .. } if matches!(kind, Expression::Pan | Expression::Tuning) => {
                let value = if value.is_finite() { value } else { 0.0 };
                for v in self.voices.iter_mut() {
                    if v.live && v.chan == channel && v.note_id == id {
                        match kind {
                            Expression::Pan => v.pan = value.clamp(-1.0, 1.0),
                            // the note's pitch, and so the target of a glide into it
                            _ => v.pitch = key as f64 + value.clamp(-120.0, 120.0) as f64,
                        }
                    }
                }
            }
            Event::PitchBend { channel, value, .. } => {
                self.bend[channel as usize & 15] = if value.is_finite() { value.clamp(-1.0, 1.0) as f64 * BEND_SCALE } else { 0.0 }
            }
            // song note clips carry no other CCs or expressions
            _ => {}
        }
    }

    /// Start the releases whose note off came this frame and no legato note took over.
    fn settle(&mut self) {
        for k in 0..VOICES {
            if self.voices[k].live && self.voices[k].off_pending {
                let rel = self.release[self.voices[k].prog];
                let v = &mut self.voices[k];
                v.off_pending = false;
                Self::start_release(v, rel);
            }
        }
    }
}

impl Device for NotePlayer {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "note player".into(), kind: DeviceKind::Instrument, sidechain: false }
    }
    fn params(&self) -> Vec<ParamInfo> {
        vec![]
    }
    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.sr = sample_rate;
        self.glide = self.progs.iter().map(|p| if p.glide_ms > 0.0 { ((p.glide_ms / 1000.0 * sample_rate) as u32).max(1) } else { 0 }).collect();
        self.slide = self
            .progs
            .iter()
            .map(|p| (((if p.glide_ms > 0.0 { p.glide_ms } else { SLIDE_MS }) / 1000.0 * sample_rate) as u32).max(1))
            .collect();
        self.release = self.progs.iter().map(|p| (p.release_ms / 1000.0 * sample_rate) as u32).collect();
        self.choke = (CHOKE_S * sample_rate) as u32;
        self.attack = (ATTACK_S * sample_rate) as u32;
        self.tail = self.release.iter().copied().max().unwrap_or(0) as u64 + self.choke as u64;
    }
    fn tail(&self) -> Tail {
        Tail::Frames(self.tail)
    }
    fn process(&mut self, ctx: ProcessCtx<'_>) {
        let ProcessCtx { frames, output, events, .. } = ctx;
        let [ol, or] = output;
        let mut ei = 0;
        for i in 0..frames {
            if ei < events.len() && events[ei].offset() as usize <= i {
                while ei < events.len() && events[ei].offset() as usize <= i {
                    let e = events[ei];
                    self.event(&e);
                    ei += 1;
                }
                self.settle();
            }
            let (mut l, mut r) = (0f32, 0f32);
            for k in 0..VOICES {
                if !self.voices[k].live {
                    continue;
                }
                let v = self.voices[k];
                let p = &self.progs[v.prog];
                let gl = v.glide_m;
                let pitch = if v.glide_k < gl {
                    v.glide_from + (v.pitch - v.glide_from) * (v.glide_k as f64 + 1.0) / gl as f64
                } else {
                    v.pitch
                };
                let pitch = if (v.chan as usize) < 16 { pitch + self.bend[v.chan as usize] } else { pitch };
                let rate = 2f64.powf((pitch - p.root) / 12.0);
                let n = p.data.frames();
                let (sl, sr_) = (p.data.left(), p.data.right());
                let ok = n > 1 && v.pos < (n - 1) as f64;
                let (yl, yr) = if ok {
                    let i0 = v.pos.floor() as usize;
                    let f = (v.pos - i0 as f64) as f32;
                    let j = (i0 + 1).min(n - 1);
                    (sl[i0] * (1.0 - f) + sl[j] * f, sr_[i0] * (1.0 - f) + sr_[j] * f)
                } else {
                    (0.0, 0.0)
                };
                let mut env = 1f32;
                if v.released {
                    env = if v.rel_m <= 1 { 1.0 } else { (1.0 - v.rel_k as f64 / (v.rel_m - 1) as f64) as f32 };
                }
                if v.choking {
                    let c = if v.choke_m <= 1 { 1.0 } else { (1.0 - v.choke_k as f64 / (v.choke_m - 1) as f64) as f32 };
                    env *= c;
                }
                if v.age < self.attack {
                    env *= (v.age as f64 / self.attack as f64) as f32;
                }
                let g = env * v.vel;
                if v.pan == 0.0 {
                    l += yl * g * p.gain;
                    r += yr * g * p.gain;
                } else {
                    l += yl * g * p.gain * (1.0 - v.pan).min(1.0);
                    r += yr * g * p.gain * (1.0 + v.pan).min(1.0);
                }
                let w = &mut self.voices[k];
                w.pos += rate;
                w.age = w.age.saturating_add(1);
                if w.glide_k < gl {
                    w.glide_k += 1;
                }
                if w.released {
                    w.rel_k += 1;
                    if w.rel_k >= w.rel_m {
                        w.live = false;
                    }
                }
                if w.choking {
                    w.choke_k += 1;
                    if w.choke_k >= w.choke_m {
                        w.live = false;
                    }
                }
                if !ok {
                    // past the sample end nothing more sounds
                    w.live = false;
                }
            }
            ol[i] = l;
            or[i] = r;
        }
    }
    fn reset(&mut self) {
        for v in self.voices.iter_mut() {
            v.live = false;
        }
        self.cur = [0; 256];
        self.slide_next = [false; 256];
        self.bend = [0.0; 16];
    }
    fn param(&self, _id: u32) -> f64 {
        0.0
    }
    fn set_param(&mut self, _id: u32, _value: f64) {}
    fn save_state(&self) -> Vec<u8> {
        vec![]
    }
    fn load_state(&mut self, _data: &[u8]) -> Result<(), String> {
        Ok(())
    }
}
