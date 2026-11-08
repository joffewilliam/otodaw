//! Expression input shared by the sampler and the synth: per-channel pitch bend, mod wheel,
//! sustain pedal, channel pressure and brightness (CC 74), per-note expressions (tuning, volume,
//! pan, brightness, pressure), and MPE.
//!
//! Values arrive as steps (`Event::PitchBend`, `Event::Cc`, ...) at their exact frame. Each voice
//! glides its values toward the step's target at control rate (`VoiceExpr::control`), with a
//! time constant of `SMOOTH_MS`, so 7-bit controller steps don't zipper. The glide follows the
//! device's own frame count, so the output doesn't depend on the block size.
//!
//! MPE (lower zone): channel 0 is the master channel. Its pitch bend (at `Bend range`), mod wheel
//! and sustain pedal apply to every note. Every other channel carries one note, and its pitch
//! bend (at `MPE bend range`), pressure and CC 74 belong to that note. Without MPE every channel
//! is its own: a note follows its channel's controllers.

use engine::{cc, Event, Expression};

/// Glide time constant for controller steps.
pub const SMOOTH_MS: f64 = 3.0;
/// Note offs a held sustain pedal can keep waiting.
pub const MAX_HELD: usize = 128;

/// Controller state of the 16 channels.
#[derive(Clone, Copy, Debug)]
pub struct Channels {
    pub bend: [f32; 16],
    /// A note clip's bend in semitones, whatever `Bend range` is.
    pub clip_bend: [f32; 16],
    pub wheel: [f32; 16],
    pub pressure: [f32; 16],
    pub bright: [f32; 16],
    pub sustain: [bool; 16],
    /// Note offs waiting for the pedal: (note id, channel).
    held: [(u32, u8); MAX_HELD],
    n_held: usize,
}

impl Default for Channels {
    fn default() -> Self {
        Channels { bend: [0.0; 16], clip_bend: [0.0; 16], wheel: [0.0; 16], pressure: [0.0; 16], bright: [0.0; 16], sustain: [false; 16], held: [(0, 0); MAX_HELD], n_held: 0 }
    }
}

/// What a channel event asks the instrument to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChannelAction {
    None,
    /// The pedal came up on this channel (or the master channel in MPE): release the notes it
    /// held. Call `Channels::take_released` with the channel.
    PedalUp(u8),
    /// CC 120 or 123: every note off.
    AllOff,
}

impl Channels {
    /// Back to rest, with a bend and mod wheel start value (an older state's stand-in values).
    pub fn reset(&mut self, bend: f32, wheel: f32) {
        *self = Channels::default();
        self.bend = [bend; 16];
        self.wheel = [wheel; 16];
    }

    /// Apply a channel event. Per-note events are not handled here.
    pub fn apply(&mut self, e: &Event) -> ChannelAction {
        match *e {
            Event::PitchBend { channel, value, .. } => self.bend[channel as usize & 15] = value,
            Event::ClipBend { channel, semis, .. } => self.clip_bend[channel as usize & 15] = semis,
            Event::ChannelPressure { channel, value, .. } => self.pressure[channel as usize & 15] = value,
            Event::Cc { channel, cc: c, value, .. } => {
                let ch = channel as usize & 15;
                match c {
                    cc::MOD_WHEEL => self.wheel[ch] = value,
                    cc::BRIGHTNESS => self.bright[ch] = value,
                    cc::SUSTAIN => {
                        let down = value >= 0.5;
                        let was = self.sustain[ch];
                        self.sustain[ch] = down;
                        if was && !down {
                            return ChannelAction::PedalUp(ch as u8);
                        }
                    }
                    cc::ALL_SOUND_OFF | cc::ALL_NOTES_OFF => return ChannelAction::AllOff,
                    _ => {}
                }
            }
            _ => {}
        }
        ChannelAction::None
    }

    /// Whether the pedal holds a note on `channel`.
    pub fn pedal_holds(&self, channel: u8, mpe: bool) -> bool {
        self.sustain[channel as usize & 15] || (mpe && self.sustain[0])
    }

    /// Keep a note off until the pedal comes up. False when the list is full (release now).
    pub fn hold(&mut self, id: u32, channel: u8) -> bool {
        if self.held[..self.n_held].iter().any(|h| h.0 == id) {
            return true;
        }
        if self.n_held == MAX_HELD {
            return false;
        }
        self.held[self.n_held] = (id, channel);
        self.n_held += 1;
        true
    }

    /// A held note was played again or ended another way: forget its waiting note off.
    pub fn forget(&mut self, id: u32) {
        if let Some(i) = self.held[..self.n_held].iter().position(|h| h.0 == id) {
            self.held.copy_within(i + 1..self.n_held, i);
            self.n_held -= 1;
        }
    }

    /// The next note off the pedal on `channel` let go of (the master channel in MPE lets go of
    /// every channel whose own pedal is up).
    pub fn take_released(&mut self, channel: u8, mpe: bool) -> Option<u32> {
        let i = self.held[..self.n_held].iter().position(|&(_, c)| !self.pedal_holds(c, mpe) && (c == channel || (mpe && channel == 0)))?;
        let id = self.held[i].0;
        self.held.copy_within(i + 1..self.n_held, i);
        self.n_held -= 1;
        Some(id)
    }

    /// Drop every waiting note off (all notes off).
    pub fn clear_held(&mut self) {
        self.n_held = 0;
        self.sustain = [false; 16];
    }
}

/// Per-note expression values set by events (targets), with a flag for the ones the note got.
#[derive(Clone, Copy, Debug)]
pub struct NoteValues {
    pub tuning: f32,
    pub volume: f32,
    pub pan: f32,
    pub bright: Option<f32>,
    pub pressure: Option<f32>,
}

impl Default for NoteValues {
    fn default() -> Self {
        NoteValues { tuning: 0.0, volume: 1.0, pan: 0.0, bright: None, pressure: None }
    }
}

impl NoteValues {
    /// Apply a per-note event (the caller checked it names this note).
    pub fn apply(&mut self, e: &Event) {
        match *e {
            Event::PolyPressure { value, .. } => self.pressure = Some(value),
            Event::NoteExpression { kind, value, .. } => match kind {
                Expression::Tuning => self.tuning = value,
                Expression::Volume => self.volume = value,
                Expression::Pan => self.pan = value,
                Expression::Brightness => self.bright = Some(value),
                Expression::Vibrato | Expression::Expression => {}
            },
            _ => {}
        }
    }
}

/// The note an event names: (id, key, channel).
pub fn note_of(e: &Event) -> Option<(u32, u8, u8)> {
    match *e {
        Event::PolyPressure { id, key, channel, .. } | Event::NoteExpression { id, key, channel, .. } => Some((id, key, channel)),
        _ => None,
    }
}

/// One voice's smoothed expression, read by the voice's control step.
#[derive(Clone, Copy, Debug, Default)]
pub struct VoiceExpr {
    pub notes: NoteValues,
    /// Smoothed: pitch offset in semitones, gain, pan offset, mod wheel, pressure, brightness.
    pub semis: f32,
    pub gain: f32,
    pub pan: f32,
    pub wheel: f32,
    pub pressure: f32,
    pub bright: f32,
    /// Bend in -1..1 as the "pitch bend" mod source (the note's channel, plus the master in MPE).
    pub bend: f32,
}

/// Bend ranges and the MPE switch.
#[derive(Clone, Copy, Debug)]
pub struct Ranges {
    pub bend: f32,
    pub mpe: bool,
    pub mpe_bend: f32,
}

impl VoiceExpr {
    /// A new note on `channel`: start at the channel's current values, no glide.
    pub fn start(ch: &Channels, channel: u8, r: Ranges) -> VoiceExpr {
        let mut v = VoiceExpr { notes: NoteValues::default(), gain: 1.0, ..Default::default() };
        let t = v.targets(ch, channel, r);
        v.set(t);
        v
    }

    fn set(&mut self, t: [f32; 7]) {
        [self.semis, self.gain, self.pan, self.wheel, self.pressure, self.bright, self.bend] = t;
    }

    fn targets(&self, ch: &Channels, channel: u8, r: Ranges) -> [f32; 7] {
        let c = channel as usize & 15;
        let n = &self.notes;
        // the clip's bend is semitones as written; on an MPE track the master channel's adds to every note
        let clip = if r.mpe && c != 0 { ch.clip_bend[c] + ch.clip_bend[0] } else { ch.clip_bend[c] };
        let (semis, bend, wheel) = if r.mpe && c != 0 {
            (ch.bend[c] * r.mpe_bend + ch.bend[0] * r.bend, (ch.bend[c] + ch.bend[0]).clamp(-1.0, 1.0), ch.wheel[c].max(ch.wheel[0]))
        } else {
            (ch.bend[c] * r.bend, ch.bend[c], ch.wheel[c])
        };
        let pressure = n.pressure.unwrap_or(ch.pressure[c]);
        let bright = n.bright.unwrap_or(ch.bright[c]);
        [semis + clip + n.tuning, n.volume, n.pan, wheel, pressure, bright, bend]
    }

    /// One control step: glide toward the targets by `k` (from `coef`).
    pub fn control(&mut self, ch: &Channels, channel: u8, r: Ranges, k: f32) {
        let t = self.targets(ch, channel, r);
        let mut cur = [self.semis, self.gain, self.pan, self.wheel, self.pressure, self.bright, self.bend];
        for (c, t) in cur.iter_mut().zip(t) {
            let d = t - *c;
            // snap the last bit so a held value is exact (pitch accuracy)
            *c = if d.abs() < 1e-6 { t } else { *c + d * k };
        }
        self.set(cur);
    }
}

/// The glide coefficient per control step of `control` frames at `sr`.
pub fn coef(control: usize, sr: f64) -> f32 {
    (1.0 - (-(control as f64) / (SMOOTH_MS / 1000.0 * sr)).exp()) as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pedal_holds_note_offs_until_it_comes_up() {
        let mut c = Channels::default();
        let down = Event::Cc { offset: 0, channel: 2, cc: cc::SUSTAIN, value: 1.0 };
        let up = Event::Cc { offset: 0, channel: 2, cc: cc::SUSTAIN, value: 0.0 };
        assert_eq!(c.apply(&down), ChannelAction::None);
        assert!(c.pedal_holds(2, false) && !c.pedal_holds(3, false));
        assert!(c.hold(7, 2) && c.hold(8, 2) && c.hold(7, 2));
        assert_eq!(c.apply(&up), ChannelAction::PedalUp(2));
        assert_eq!(c.take_released(2, false), Some(7));
        assert_eq!(c.take_released(2, false), Some(8));
        assert_eq!(c.take_released(2, false), None);
    }

    #[test]
    fn mpe_master_bend_adds_to_the_member_bend() {
        let mut c = Channels::default();
        c.apply(&Event::PitchBend { offset: 0, channel: 0, value: 0.5 });
        c.apply(&Event::PitchBend { offset: 0, channel: 3, value: -0.25 });
        let r = Ranges { bend: 2.0, mpe: true, mpe_bend: 48.0 };
        let v = VoiceExpr::start(&c, 3, r);
        assert_eq!(v.semis, 0.5 * 2.0 - 0.25 * 48.0);
        let v = VoiceExpr::start(&c, 4, r);
        assert_eq!(v.semis, 1.0);
        let v = VoiceExpr::start(&c, 3, Ranges { mpe: false, ..r });
        assert_eq!(v.semis, -0.5);
    }

    #[test]
    fn values_glide_and_settle_exactly() {
        let mut c = Channels::default();
        let r = Ranges { bend: 2.0, mpe: false, mpe_bend: 48.0 };
        let mut v = VoiceExpr::start(&c, 0, r);
        c.apply(&Event::PitchBend { offset: 0, channel: 0, value: 1.0 });
        let k = coef(16, 48000.0);
        v.control(&c, 0, r, k);
        assert!(v.semis > 0.0 && v.semis < 2.0);
        for _ in 0..2000 {
            v.control(&c, 0, r, k);
        }
        assert_eq!(v.semis, 2.0);
    }
}
