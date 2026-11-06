//! The metronome: an instrument for the engine graph that clicks on every beat of the time
//! signature, louder and higher on the first beat of a bar, at the exact frames the tempo map
//! gives.
//!
//! The click is synthesized (no sample): a sine burst with a fast decay, 1.6 kHz and full level
//! on the first beat of a bar, 1 kHz at 60% on the other beats. Its first frame is the beat's
//! frame, rounded as `TempoMap::frame_of_beat(..).round()` rounds it, so clicks land on the same
//! frames as clips placed on the grid. A click that is still ringing at the end of a block
//! continues in the next, so the output does not depend on the block size.
//!
//! Put the device on its own track (an instrument). It clicks only while the transport plays.
//! The device holds a copy of the tempo map; when the song's tempo or time signature changes,
//! build a new `Metronome` for the same slot, with `state()` of the old one.
//!
//! Parameters: `PARAM_LEVEL`, `PARAM_ON`, `PARAM_COUNT_IN_ONLY`, `PARAM_COUNT_IN_END`. With
//! "count-in only" on, the metronome clicks only before the count-in end frame, which the
//! recorder sets to the recording start.

use engine::device::{load_params, save_params, DeviceInfo, DeviceKind, Event, ParamInfo, ProcessCtx, Tail};
use engine::{Device, TempoMap};
use std::f64::consts::TAU;

pub const PARAM_LEVEL: u32 = 0;
pub const PARAM_ON: u32 = 1;
pub const PARAM_COUNT_IN_ONLY: u32 = 2;
pub const PARAM_COUNT_IN_END: u32 = 3;

/// "No count-in end set": counts as before any frame.
pub const NO_END: f64 = -1.0e15;

const CLICK_S: f64 = 0.030;
const ATTACK_S: f64 = 0.0003;
const DECAY_S: f64 = 0.004;
const MAX_CLICKS: usize = 16;

#[derive(Clone, Copy, Default)]
struct Click {
    offset: u32,
    accent: bool,
}

#[derive(Clone, Copy)]
struct Voice {
    live: bool,
    /// Frames since the click began.
    n: u32,
    omega: f64,
    amp: f32,
}

pub struct Metronome {
    tempo: TempoMap,
    level_db: f64,
    on: bool,
    count_in_only: bool,
    count_in_end: f64,
    sr: f64,
    len: u32,
    attack: f64,
    decay: f64,
    voice: Voice,
    next_frame: i64,
}

impl Metronome {
    pub fn new(tempo: TempoMap) -> Metronome {
        let sr = tempo.sample_rate();
        let mut m = Metronome {
            tempo,
            level_db: -12.0,
            on: true,
            count_in_only: false,
            count_in_end: NO_END,
            sr,
            len: 0,
            attack: 0.0,
            decay: 0.0,
            voice: Voice { live: false, n: 0, omega: 0.0, amp: 0.0 },
            next_frame: i64::MIN,
        };
        m.set_rate(sr);
        m
    }

    fn set_rate(&mut self, sr: f64) {
        self.sr = sr;
        self.len = (CLICK_S * sr).round() as u32;
        self.attack = (ATTACK_S * sr).max(2.0);
        self.decay = DECAY_S * sr;
    }

    /// The settings, for a replacement device.
    pub fn state(&self) -> Vec<u8> {
        self.save_state()
    }

    /// Click frames in [f0, f0 + n): (offset in the block, first beat of a bar).
    fn clicks(&self, f0: i64, n: usize, out: &mut [Click; MAX_CLICKS]) -> usize {
        let t = &self.tempo;
        let end = f0 + n as i64;
        let beat0 = t.beat_of_frame(f0 as f64);
        let (mut bar, _) = t.bar_of_beat(beat0);
        let mut count = 0;
        loop {
            let bar_beat = t.beat_of_bar(bar);
            if t.frame_of_beat(bar_beat).round() as i64 >= end {
                break;
            }
            let (num, den) = t.sig_at_beat(bar_beat);
            let step = 4.0 / den as f64;
            for j in 0..num {
                let b = bar_beat + j as f64 * step;
                let c = t.frame_of_beat(b).round() as i64;
                if c >= end {
                    break;
                }
                if c >= f0 && count < MAX_CLICKS {
                    out[count] = Click { offset: (c - f0) as u32, accent: j == 0 };
                    count += 1;
                }
            }
            bar += 1;
        }
        count
    }

    /// Add the ringing click to frames [from, to) of the block.
    fn render(&mut self, ol: &mut [f32], or: &mut [f32], from: usize, to: usize) {
        let v = &mut self.voice;
        if !v.live {
            return;
        }
        let end = to.min(from + (self.len - v.n) as usize);
        for j in from..end {
            let x = v.n as f64;
            let env = (-x / self.decay).exp() * ((x + 1.0) / self.attack).min(1.0);
            let s = (v.amp as f64 * env * (v.omega * (x + 1.0)).sin()) as f32;
            ol[j] = s;
            or[j] = s;
            v.n += 1;
        }
        if v.n >= self.len {
            v.live = false;
        }
    }

    fn apply(&mut self, id: u32, v: f64) {
        match id {
            PARAM_LEVEL => self.level_db = v.clamp(-60.0, 0.0),
            PARAM_ON => self.on = v >= 0.5,
            PARAM_COUNT_IN_ONLY => self.count_in_only = v >= 0.5,
            PARAM_COUNT_IN_END => self.count_in_end = v.clamp(NO_END, 1.0e15),
            _ => {}
        }
    }
}

impl Device for Metronome {
    fn info(&self) -> DeviceInfo {
        DeviceInfo { name: "Metronome".into(), kind: DeviceKind::Instrument, sidechain: false }
    }

    fn params(&self) -> Vec<ParamInfo> {
        vec![
            ParamInfo::new(PARAM_LEVEL, "Level", "dB", -60.0, 0.0, -12.0),
            ParamInfo::new(PARAM_ON, "On", "", 0.0, 1.0, 1.0).stepped(2),
            ParamInfo::new(PARAM_COUNT_IN_ONLY, "Count-in only", "", 0.0, 1.0, 0.0).stepped(2),
            ParamInfo::new(PARAM_COUNT_IN_END, "Count-in end", "frames", NO_END, 1.0e15, NO_END),
        ]
    }

    fn prepare(&mut self, sample_rate: f64, _max_block: usize) {
        self.set_rate(sample_rate);
    }

    fn tail(&self) -> Tail {
        Tail::Frames(self.len as u64)
    }

    fn process(&mut self, ctx: ProcessCtx<'_>) {
        let n = ctx.frames;
        let [ol, or] = ctx.output;
        ol[..n].fill(0.0);
        or[..n].fill(0.0);
        let tr = ctx.transport;
        if tr.frame != self.next_frame {
            self.voice.live = false;
        }
        self.next_frame = tr.frame + n as i64;
        let mut clicks = [Click::default(); MAX_CLICKS];
        let count = if tr.playing { self.clicks(tr.frame, n, &mut clicks) } else { 0 };
        let mut ev = 0usize;
        let mut pos = 0usize;
        for c in &clicks[..count] {
            let at = c.offset as usize;
            // a click that began earlier keeps ringing up to this one
            self.render(ol, or, pos, at);
            pos = at;
            // parameter changes up to and including this frame apply to this click
            while ev < ctx.events.len() && ctx.events[ev].offset() as usize <= at {
                if let Event::Param { id, value, .. } = ctx.events[ev] {
                    self.apply(id, value);
                }
                ev += 1;
            }
            let frame = tr.frame + at as i64;
            let audible = self.on && (!self.count_in_only || (frame as f64) < self.count_in_end);
            if audible {
                let level = 10f64.powf(self.level_db / 20.0);
                let (hz, g) = if c.accent { (1600.0, 1.0) } else { (1000.0, 0.6) };
                self.voice = Voice { live: true, n: 0, omega: TAU * hz / self.sr, amp: (level * g) as f32 };
            } else {
                self.voice.live = false;
            }
        }
        self.render(ol, or, pos, n);
        // parameter events after the last click
        while ev < ctx.events.len() {
            if let Event::Param { id, value, .. } = ctx.events[ev] {
                self.apply(id, value);
            }
            ev += 1;
        }
    }

    fn reset(&mut self) {
        self.voice.live = false;
        self.next_frame = i64::MIN;
    }

    fn param(&self, id: u32) -> f64 {
        match id {
            PARAM_LEVEL => self.level_db,
            PARAM_ON => self.on as u8 as f64,
            PARAM_COUNT_IN_ONLY => self.count_in_only as u8 as f64,
            PARAM_COUNT_IN_END => self.count_in_end,
            _ => 0.0,
        }
    }

    fn set_param(&mut self, id: u32, value: f64) {
        self.apply(id, value);
    }

    fn save_state(&self) -> Vec<u8> {
        save_params(b"METR", self)
    }

    fn load_state(&mut self, data: &[u8]) -> Result<(), String> {
        load_params(b"METR", self, data)
    }
}
