//! Factory presets. Each starts from the default values and sets what it needs.
//!
//! `LIST` is the one list of them: the name, the group the preset lists show it in, the words a
//! search finds it by, the General MIDI programs it stands for and the key its sound is made for.
//! `tests/synth_presets.rs` plays every preset and checks what its name promises.

use super::{dst, p, src, Synth};
use crate::lfo;

/// What the lists and the search know about a preset.
#[derive(Clone, Copy, Debug)]
pub struct Info {
    pub name: &'static str,
    /// `GROUPS` has the groups in the order they are listed.
    pub group: &'static str,
    /// More words a search finds it by.
    pub words: &'static str,
    /// General MIDI programs it stands for, 0 to 127.
    pub programs: &'static [u8],
    /// The middle of the keys it is made for: its level and tone are set there.
    pub key: u8,
}

/// The groups, in the order the preset lists show them.
pub const GROUPS: [&str; 6] = ["Bass", "Lead", "Pad", "Keys", "Effects", "Drums"];

const fn i(name: &'static str, group: &'static str, words: &'static str, programs: &'static [u8], key: u8) -> Info {
    Info { name, group, words, programs, key }
}

pub const COUNT: usize = 60;

/// Every preset, group by group.
pub const LIST: [Info; COUNT] = [
    i("Sub", "Bass", "sine low", &[], 36),
    i("Reese", "Bass", "detuned saw", &[], 36),
    i("Growl", "Bass", "fm dubstep", &[], 36),
    i("Comb growl", "Bass", "dubstep riddim flanger sweep", &[], 40),
    i("Synth bass 1", "Bass", "analog round", &[38], 36),
    i("Synth bass 2", "Bass", "bright resonant", &[39], 36),
    i("Acid bass", "Bass", "303 resonant squelch", &[], 36),
    i("FM bass", "Bass", "dx", &[], 36),
    i("808 bass", "Bass", "sine boom trap", &[], 36),
    i("Lead", "Lead", "saw pulse", &[], 72),
    i("Choir lead", "Lead", "vowel voice", &[], 67),
    i("Square lead", "Lead", "pulse chiptune", &[80], 72),
    i("Saw lead", "Lead", "sawtooth", &[81], 72),
    i("Calliope lead", "Lead", "whistle flute breathy", &[82], 72),
    i("Chiff lead", "Lead", "breathy attack", &[83], 72),
    i("Charang lead", "Lead", "distorted guitar", &[84], 72),
    i("Voice lead", "Lead", "vowel vox solo", &[85], 72),
    i("Fifths lead", "Lead", "saw fifth", &[86], 72),
    i("Bass and lead", "Lead", "saw fat", &[87], 60),
    i("Sync lead", "Lead", "hard sync", &[], 72),
    i("Hoover", "Lead", "rave detuned", &[], 60),
    i("Pad", "Pad", "saw wide", &[], 60),
    i("Warm pad", "Pad", "soft mellow", &[89], 60),
    i("New age pad", "Pad", "fantasia bell", &[88], 60),
    i("Choir pad", "Pad", "vowel voice aah", &[91], 60),
    i("Bowed pad", "Pad", "glass", &[92], 60),
    i("Metallic pad", "Pad", "fm", &[93], 60),
    i("Halo pad", "Pad", "airy breathy voice", &[94], 60),
    i("Sweep pad", "Pad", "filter resonant", &[95], 60),
    i("Synth strings 1", "Pad", "string ensemble saw", &[50], 60),
    i("Synth strings 2", "Pad", "string ensemble soft pulse", &[51], 60),
    i("Synth voice", "Pad", "vox vowel ooh choir", &[54], 60),
    i("Pluck", "Keys", "saw short", &[], 60),
    i("Arp pluck", "Keys", "arpeggio short", &[], 60),
    i("Stab", "Keys", "chord short saw", &[], 60),
    i("Polysynth", "Keys", "poly chord saw", &[90], 60),
    i("Supersaw", "Keys", "trance detuned saw chord", &[], 60),
    i("Synth brass 1", "Keys", "saw horn", &[62], 60),
    i("Synth brass 2", "Keys", "soft horn", &[63], 60),
    i("Bell", "Keys", "fm chime", &[], 72),
    i("Synth electric piano", "Keys", "fm ep dx rhodes", &[5], 60),
    i("Synth organ", "Keys", "sine drawbar", &[], 60),
    i("Rain", "Effects", "ice bright", &[96], 60),
    i("Soundtrack", "Effects", "fifth pad film", &[97], 60),
    i("Crystal", "Effects", "glass bell", &[98], 72),
    i("Atmosphere", "Effects", "pad pluck warm", &[99], 60),
    i("Brightness", "Effects", "bright pad shiny", &[100], 60),
    i("Goblins", "Effects", "dark pad moving", &[101], 60),
    i("Echoes", "Effects", "pad pulse repeat", &[102], 60),
    i("Sci-fi", "Effects", "space fm pad", &[103], 60),
    i("Noise riser", "Effects", "sweep build fx", &[], 60),
    i("Noise downlifter", "Effects", "sweep fall fx", &[], 60),
    i("White noise sweep", "Effects", "wind fx", &[], 60),
    i("Laser zap", "Effects", "shot fx", &[], 60),
    i("Synth kick", "Drums", "drum bass 808", &[], 60),
    i("Synth snare", "Drums", "drum 808", &[], 60),
    i("Synth clap", "Drums", "drum hand 808", &[], 60),
    i("Synth closed hat", "Drums", "drum hihat 808", &[], 60),
    i("Synth open hat", "Drums", "drum hihat 808", &[], 60),
    i("Synth tom", "Drums", "drum", &[118], 60),
];

pub const NAMES: [&str; COUNT] = {
    let mut a = [""; COUNT];
    let mut k = 0;
    while k < COUNT {
        a[k] = LIST[k].name;
        k += 1;
    }
    a
};

/// What is known about the preset with this name.
pub fn info(name: &str) -> Option<&'static Info> {
    LIST.iter().find(|x| x.name == name)
}

struct Set<'a>(&'a mut Synth, usize);

impl Set<'_> {
    fn v(&mut self, id: u32, value: f64) -> &mut Self {
        self.0.params.set(id, value);
        self
    }
    fn osc(&mut self, o: u32, k: u32, value: f64) -> &mut Self {
        self.v(p::osc(o, k), value)
    }
    /// Oscillator `o` on with a classic shape at a level.
    fn on(&mut self, o: u32, shape: f64, level: f64) -> &mut Self {
        self.osc(o, p::ON, 1.0).osc(o, p::MODE, 0.0).osc(o, p::SHAPE, shape).osc(o, p::LEVEL, level)
    }
    /// Oscillator `o` on with a wavetable at a position and a level.
    fn wt(&mut self, o: u32, table: f64, pos: f64, level: f64) -> &mut Self {
        self.osc(o, p::ON, 1.0).osc(o, p::MODE, 1.0).osc(o, p::TABLE, table).osc(o, p::POS, pos).osc(o, p::LEVEL, level)
    }
    fn uni(&mut self, o: u32, voices: f64, detune: f64, spread: f64) -> &mut Self {
        self.osc(o, p::UNISON, voices).osc(o, p::DETUNE, detune).osc(o, p::SPREAD, spread)
    }
    /// Oscillator `o` starts every note at the same phase, so every note starts the same.
    fn fixed_phase(&mut self, o: u32) -> &mut Self {
        self.osc(o, p::RANDOM, 0.0)
    }
    fn f1(&mut self, kind: f64, cut: f64, res: f64) -> &mut Self {
        self.v(p::F1_TYPE, kind).v(p::F1_CUT, cut).v(p::F1_RES, res)
    }
    fn f2(&mut self, kind: f64, cut: f64, res: f64) -> &mut Self {
        self.v(p::F2_TYPE, kind).v(p::F2_CUT, cut).v(p::F2_RES, res)
    }
    fn shaper(&mut self, kind: f64, drive: f64, mix: f64) -> &mut Self {
        self.v(p::SHAPER, kind).v(p::SHAPER_DRIVE, drive).v(p::SHAPER_MIX, mix)
    }
    fn env(&mut self, e: u32, a: f64, d: f64, s: f64, r: f64) -> &mut Self {
        self.v(p::env(e, 0), a).v(p::env(e, 1), d).v(p::env(e, 2), s).v(p::env(e, 3), r)
    }
    fn lfo(&mut self, l: u32, shape: i32, hz: f64, sync: &str) -> &mut Self {
        let s = lfo::sync_index(sync).expect("sync name") as f64;
        self.v(p::lfo(l, 0), shape as f64).v(p::lfo(l, 1), hz).v(p::lfo(l, 2), s)
    }
    /// Next free mod matrix slot.
    fn m(&mut self, source: u32, target: usize, amount: f64) -> &mut Self {
        let s = self.1 as u32;
        assert!(s < 8, "more than 8 mod slots");
        self.1 += 1;
        self.v(p::mm(s, 0), source as f64).v(p::mm(s, 1), target as f64).v(p::mm(s, 2), amount)
    }
    /// The mod wheel moves `target`.
    fn wheel(&mut self, target: usize, amount: f64) -> &mut Self {
        self.m(src::WHEEL, target, amount)
    }
    /// The mod wheel brings in vibrato from LFO 2: `cents` each way at the top of the wheel.
    fn vibrato(&mut self, hz: f64, cents: f64) -> &mut Self {
        self.lfo(1, L_SINE, hz, "off").m(src::LFO2_WHEEL, dst::PITCH, cents / 2400.0)
    }
    /// One voice with glide between notes that overlap.
    fn mono(&mut self, glide_ms: f64) -> &mut Self {
        self.v(p::MONO, 1.0).v(p::GLIDE, glide_ms).v(p::GLIDE_LEGATO, 1.0)
    }
    /// The same pitch on every key (key 60's): the key moves the pitch by a semitone a key, and
    /// these three slots take exactly that out again.
    fn same_pitch_on_every_key(&mut self) -> &mut Self {
        self.m(src::KEY, dst::PITCH, -1.0).m(src::KEY, dst::PITCH, -1.0).m(src::KEY, dst::PITCH, -0.5)
    }
}

const SINE: f64 = 0.0;
const TRI: f64 = 1.0;
const SAW: f64 = 2.0;
const SQUARE: f64 = 3.0;
// wavetables (wavetable::FACTORY)
const T_ANALOG: f64 = 0.0;
const T_VOWEL: f64 = 1.0;
const T_TALK: f64 = 2.0;
const T_FM: f64 = 3.0;
const T_SYNC: f64 = 4.0;
// filter types (filter::Mode::from_index)
const OFF: f64 = 0.0;
const LP12: f64 = 1.0;
const BP12: f64 = 2.0;
const HP12: f64 = 3.0;
const NOTCH: f64 = 4.0;
const LP24: f64 = 5.0;
const HP24: f64 = 6.0;
const COMB: f64 = 7.0;
// shapers
const SOFT: f64 = 1.0;
const HARD: f64 = 2.0;
// LFO shapes
const L_SINE: i32 = 0;
const L_TRI: i32 = 1;
const L_SAW_DOWN: i32 = 3;
const L_SQUARE: i32 = 4;
const L_STEPS: i32 = 5;
const L_RANDOM: i32 = 6;
// FM from
const FROM_B: f64 = 2.0;

/// Set a factory preset by name; false if there is none.
pub fn apply(s: &mut Synth, name: &str) -> bool {
    if !NAMES.contains(&name) {
        return false;
    }
    s.defaults();
    let mut x = Set(s, 0);
    match name {
        // ------------------------------------------------------------------------------ bass
        "Sub" => {
            // a clean sine with a little soft drive for small speakers
            x.osc(0, p::SHAPE, SINE).osc(0, p::LEVEL, 0.9).osc(0, p::RANDOM, 0.0)
                .v(p::F1_TYPE, OFF)
                .v(p::SHAPER, 1.0).v(p::SHAPER_DRIVE, 4.0).v(p::SHAPER_MIX, 0.35)
                .env(0, 3.0, 0.0, 1.0, 80.0)
                .v(p::MONO, 1.0).v(p::GLIDE, 40.0).v(p::GLIDE_LEGATO, 1.0).v(p::VEL_AMP, 0.3)
                .v(p::GAIN, -4.0)
                .wheel(dst::SHAPER_DRIVE, 0.6);
        }
        "Reese" => {
            // detuned saws an octave apart, a slow-moving ladder and a sine sub
            x.osc(0, p::SHAPE, SAW).osc(0, p::UNISON, 2.0).osc(0, p::DETUNE, 24.0).osc(0, p::SPREAD, 0.4)
                .osc(1, p::ON, 1.0).osc(1, p::SHAPE, SAW).osc(1, p::OCT, -1.0).osc(1, p::FINE, 7.0).osc(1, p::LEVEL, 0.5)
                .v(p::SUB_LEVEL, 0.5)
                .v(p::F1_TYPE, LP24).v(p::F1_CUT, 900.0).v(p::F1_RES, 0.25).v(p::F1_DRIVE, 6.0)
                .v(p::SHAPER, 1.0).v(p::SHAPER_DRIVE, 6.0).v(p::SHAPER_MIX, 0.6)
                .lfo(0, L_SINE, 0.2, "off").m(src::LFO1, dst::F1_CUT, 0.06)
                .env(0, 5.0, 0.0, 1.0, 120.0)
                .v(p::MONO, 1.0).v(p::GLIDE, 60.0).v(p::GLIDE_LEGATO, 1.0).v(p::GAIN, -10.0)
                .wheel(dst::F1_CUT, 0.4);
        }
        "Growl" => {
            // sine carrier phase-modulated by a sine at about 5x; tempo-synced LFOs move the FM
            // depth and the cutoff; hard clip between the filters
            x.osc(0, p::SHAPE, SINE).osc(0, p::LEVEL, 0.9).osc(0, p::FM_FROM, 2.0).osc(0, p::FM, 0.35).osc(0, p::RANDOM, 0.0)
                .osc(1, p::ON, 1.0).osc(1, p::SHAPE, SINE).osc(1, p::OCT, 2.0).osc(1, p::SEMI, 4.0).osc(1, p::FINE, -14.0)
                .osc(1, p::LEVEL, 0.0).osc(1, p::RANDOM, 0.0)
                .v(p::SUB_LEVEL, 0.45)
                .v(p::F1_TYPE, LP24).v(p::F1_CUT, 3500.0).v(p::F1_RES, 0.3)
                .v(p::SHAPER, 2.0).v(p::SHAPER_DRIVE, 12.0)
                .v(p::F2_TYPE, LP12).v(p::F2_CUT, 6000.0)
                .lfo(0, L_SQUARE, 2.0, "1/8").m(src::LFO1, dst::OSC_FM, 0.25)
                .lfo(1, L_TRI, 2.0, "1/16").m(src::LFO2, dst::F1_CUT, 0.3)
                .env(1, 2.0, 250.0, 0.4, 100.0).m(src::ENV2, dst::OSC_FM, 0.3)
                .env(0, 2.0, 0.0, 1.0, 60.0)
                .v(p::MONO, 1.0).v(p::GLIDE, 30.0).v(p::GLIDE_LEGATO, 1.0).v(p::GAIN, -12.0)
                .wheel(dst::F2_CUT, 0.3);
        }
        "Comb growl" => {
            // Two saws, left and right, through a comb filter that an LFO sweeps from 0.6 ms to
            // 2.8 ms and back, starting again with every note. A wide notch that follows the key
            // and drops after the hit shapes the middle. Every note slides up 12.8 semitones into
            // its pitch in 0.21 s: the patch is tuned down by that and envelope 3 lifts it back,
            // and brings the level and the saws in as it does. The values are fitted to a real
            // growl hit on E2.
            x.on(0, SAW, 0.503).osc(0, p::UNISON, 2.0).osc(0, p::DETUNE, 0.13).osc(0, p::SPREAD, 0.0).osc(0, p::PAN, -0.3)
                .osc(0, p::PHASE, 0.128).fixed_phase(0)
                .on(1, SAW, 0.21).osc(1, p::PAN, 0.3).osc(1, p::PHASE, 0.724).fixed_phase(1)
                .f1(COMB, 790.5, 0.41)
                .f2(NOTCH, 1911.0, 0.0).v(p::F2_KEY, 0.861)
                .lfo(0, L_SINE, 1.9429, "off").v(p::lfo(0, 3), 1.0).v(p::lfo(0, 4), 0.287).m(src::LFO1, dst::F1_CUT, 0.2267)
                .env(1, 0.0, 212.0, 0.0, 200.0).m(src::ENV2, dst::F2_CUT, 0.429)
                .v(p::TUNE, -12.8).env(2, 210.0, 0.0, 1.0, 20000.0).m(src::ENV3, dst::PITCH, 12.8 / 24.0)
                .m(src::ENV3, dst::AMP, 0.562).m(src::ENV3, dst::OSC_LEVEL, 1.0).m(src::ENV3, dst::OSC_LEVEL + 1, 0.548)
                .env(0, 217.0, 1500.0, 0.354, 60.0)
                .mono(30.0).v(p::GAIN, -15.7)
                .wheel(dst::F1_RES, 0.5);
        }
        "Synth bass 1" => {
            // round analog: a saw over a square an octave down, a ladder closed by a short envelope
            x.on(0, SAW, 0.7).fixed_phase(0)
                .on(1, SQUARE, 0.6).osc(1, p::OCT, -1.0).fixed_phase(1)
                .f1(LP24, 520.0, 0.12).v(p::F1_KEY, 0.3).v(p::F1_ENV, 30.0)
                .env(1, 0.0, 260.0, 0.25, 120.0)
                .env(0, 2.0, 400.0, 0.8, 90.0)
                .mono(35.0).v(p::VEL_FILTER, 14.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -10.0)
                .wheel(dst::F1_CUT, 0.4);
        }
        "Synth bass 2" => {
            // bright and resonant: a saw and a narrow pulse, the ladder ringing as it closes
            x.on(0, SAW, 0.8).fixed_phase(0)
                .on(1, SQUARE, 0.5).osc(1, p::PW, 0.3).osc(1, p::FINE, 6.0).fixed_phase(1)
                .f1(LP24, 800.0, 0.55).v(p::F1_KEY, 0.5).v(p::F1_ENV, 46.0).v(p::F1_DRIVE, 4.0)
                .env(1, 0.0, 200.0, 0.4, 120.0)
                .env(0, 1.0, 500.0, 0.75, 80.0)
                .mono(30.0).v(p::VEL_FILTER, 16.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -11.3)
                .wheel(dst::F1_CUT, 0.35);
        }
        "Acid bass" => {
            // one saw into a ladder close to ringing, opened by a short envelope and by a hard
            // hit; overlapping notes slide
            x.on(0, SAW, 0.9).fixed_phase(0)
                .f1(LP24, 420.0, 0.8).v(p::F1_KEY, 0.4).v(p::F1_ENV, 44.0).v(p::F1_DRIVE, 8.0)
                .shaper(SOFT, 6.0, 0.6)
                .env(1, 0.0, 240.0, 0.15, 120.0)
                .env(0, 1.0, 600.0, 0.6, 60.0)
                .mono(70.0).v(p::VEL_FILTER, 24.0).v(p::VEL_AMP, 0.4)
                .v(p::GAIN, -11.1)
                .wheel(dst::F1_CUT, 0.45);
        }
        "FM bass" => {
            // a sine carrier phase-modulated by a sine at the same pitch; the modulation falls
            // away after the hit, over a sine sub
            x.on(0, SINE, 0.9).osc(0, p::FM_FROM, FROM_B).osc(0, p::FM, 0.12).fixed_phase(0)
                .on(1, SINE, 0.0).fixed_phase(1)
                .v(p::SUB_LEVEL, 0.4)
                .v(p::F1_TYPE, OFF)
                .env(1, 0.0, 220.0, 0.0, 120.0).m(src::ENV2, dst::OSC_FM, 0.3)
                .m(src::VELOCITY, dst::OSC_FM, 0.15)
                .env(0, 1.0, 700.0, 0.7, 90.0)
                .mono(30.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -14.3)
                .wheel(dst::OSC_FM, 0.3);
        }
        "808 bass" => {
            // a long sine with a quick pitch drop at the hit and soft drive
            x.on(0, SINE, 0.9).fixed_phase(0)
                .v(p::F1_TYPE, OFF)
                .shaper(SOFT, 8.0, 0.7)
                .env(1, 0.0, 70.0, 0.0, 70.0).m(src::ENV2, dst::PITCH, 0.3)
                .env(0, 1.0, 4200.0, 0.0, 180.0)
                .mono(60.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -14.4)
                .wheel(dst::SHAPER_DRIVE, 0.4);
        }
        // ------------------------------------------------------------------------------ lead
        "Lead" => {
            // unison saw and a narrow pulse an octave up, gentle vibrato, legato glide
            x.osc(0, p::SHAPE, SAW).osc(0, p::UNISON, 3.0).osc(0, p::DETUNE, 12.0)
                .osc(1, p::ON, 1.0).osc(1, p::SHAPE, SQUARE).osc(1, p::PW, 0.35).osc(1, p::OCT, 1.0).osc(1, p::LEVEL, 0.5)
                .v(p::F1_TYPE, LP24).v(p::F1_CUT, 3500.0).v(p::F1_RES, 0.2).v(p::F1_KEY, 0.5)
                .lfo(0, L_SINE, 5.5, "off").m(src::LFO1, dst::PITCH, 0.006)
                .env(0, 5.0, 200.0, 0.8, 150.0)
                .v(p::MONO, 1.0).v(p::GLIDE, 50.0).v(p::GLIDE_LEGATO, 1.0).v(p::GAIN, -12.0)
                .wheel(dst::F1_CUT, 0.3);
        }
        "Choir lead" => {
            // vowel wavetables in unison through two parallel band-pass formants, the vowel
            // drifting with LFO 1
            x.osc(0, p::MODE, 1.0).osc(0, p::TABLE, 1.0).osc(0, p::POS, 0.2).osc(0, p::UNISON, 4.0).osc(0, p::DETUNE, 12.0)
                .osc(0, p::SPREAD, 0.6)
                .osc(1, p::ON, 1.0).osc(1, p::MODE, 1.0).osc(1, p::TABLE, 1.0).osc(1, p::POS, 0.6).osc(1, p::OCT, -1.0)
                .osc(1, p::LEVEL, 0.4)
                .v(p::ROUTING, 1.0)
                .v(p::F1_TYPE, BP12).v(p::F1_CUT, 700.0).v(p::F1_RES, 0.55)
                .v(p::F2_TYPE, BP12).v(p::F2_CUT, 1200.0).v(p::F2_RES, 0.55)
                .lfo(0, L_TRI, 0.4, "off").m(src::LFO1, dst::OSC_POS, 0.3)
                .lfo(1, L_SINE, 5.0, "off").m(src::LFO2, dst::PITCH, 0.005)
                .env(0, 80.0, 300.0, 0.9, 400.0)
                .v(p::MONO, 1.0).v(p::GLIDE, 40.0).v(p::GLIDE_LEGATO, 1.0).v(p::GAIN, -6.0)
                .wheel(dst::F2_CUT, 0.25);
        }
        "Square lead" => {
            // two squares a few cents apart
            x.on(0, SQUARE, 0.8).osc(0, p::FINE, -3.0)
                .on(1, SQUARE, 0.5).osc(1, p::FINE, 4.0)
                .f1(LP24, 5000.0, 0.1).v(p::F1_KEY, 0.5)
                .env(0, 3.0, 0.0, 1.0, 120.0)
                .mono(40.0).v(p::VEL_FILTER, 10.0)
                .v(p::GAIN, -18.5)
                .vibrato(5.5, 35.0);
        }
        "Saw lead" => {
            // two saws a few cents apart
            x.on(0, SAW, 0.8).osc(0, p::FINE, -4.0)
                .on(1, SAW, 0.6).osc(1, p::FINE, 5.0)
                .f1(LP24, 4500.0, 0.15).v(p::F1_KEY, 0.5)
                .env(0, 3.0, 0.0, 1.0, 120.0)
                .mono(40.0).v(p::VEL_FILTER, 12.0)
                .v(p::GAIN, -14.0)
                .vibrato(5.5, 35.0);
        }
        "Calliope lead" => {
            // a steam whistle: a triangle with its octave, steady breath noise and a puff at the start
            x.on(0, TRI, 0.8)
                .on(1, SINE, 0.25).osc(1, p::OCT, 1.0)
                .v(p::NOISE, 0.45).v(p::NOISE_COLOR, 0.4)
                .f1(LP12, 3200.0, 0.1).v(p::F1_KEY, 0.6)
                .env(2, 0.0, 90.0, 0.0, 90.0).m(src::ENV3, dst::NOISE, 0.35)
                .env(0, 25.0, 0.0, 1.0, 140.0)
                .mono(30.0)
                .v(p::GAIN, -12.6)
                .vibrato(5.0, 30.0);
        }
        "Chiff lead" => {
            // a hollow pulse with a short burst of noise and a filter blip at the start
            x.on(0, SQUARE, 0.8).osc(0, p::PW, 0.4)
                .on(1, SAW, 0.3).osc(1, p::OCT, 1.0)
                .f1(LP24, 2200.0, 0.2).v(p::F1_KEY, 0.5).v(p::F1_ENV, 30.0)
                .env(1, 0.0, 70.0, 0.0, 70.0)
                .env(2, 0.0, 55.0, 0.0, 55.0).m(src::ENV3, dst::NOISE, 0.8)
                .env(0, 4.0, 0.0, 1.0, 130.0)
                .mono(40.0).v(p::VEL_FILTER, 10.0)
                .v(p::GAIN, -14.7)
                .vibrato(5.5, 35.0);
        }
        "Charang lead" => {
            // distorted: saws and a square an octave down driven into a hard clip
            x.on(0, SAW, 0.8).uni(0, 2.0, 10.0, 0.3)
                .on(1, SQUARE, 0.5).osc(1, p::OCT, -1.0)
                .f1(LP24, 3000.0, 0.3).v(p::F1_KEY, 0.5).v(p::F1_DRIVE, 6.0)
                .shaper(HARD, 18.0, 1.0)
                .f2(LP12, 5500.0, 0.0)
                .env(0, 3.0, 0.0, 1.0, 140.0)
                .mono(40.0)
                .v(p::GAIN, -18.4)
                .vibrato(5.5, 35.0);
        }
        "Voice lead" => {
            // one sung vowel, opening from "oo" to "oh" as the note starts
            x.wt(0, T_VOWEL, 0.95, 0.8).uni(0, 2.0, 8.0, 0.3)
                .f1(LP12, 3200.0, 0.0).v(p::F1_KEY, 0.4)
                .env(1, 0.0, 260.0, 0.0, 200.0).m(src::ENV2, dst::OSC_POS, -0.2)
                .env(0, 45.0, 0.0, 1.0, 220.0)
                .mono(60.0)
                .v(p::GAIN, 1.1)
                .vibrato(5.2, 40.0);
        }
        "Fifths lead" => {
            // saws on the note and a fifth above it
            x.on(0, SAW, 0.8).uni(0, 2.0, 8.0, 0.3)
                .on(1, SAW, 0.55).osc(1, p::SEMI, 7.0).uni(1, 2.0, 8.0, 0.3)
                .f1(LP24, 4200.0, 0.15).v(p::F1_KEY, 0.5)
                .env(0, 4.0, 0.0, 1.0, 140.0)
                .mono(40.0).v(p::VEL_FILTER, 10.0)
                .v(p::GAIN, -13.0)
                .vibrato(5.5, 30.0);
        }
        "Bass and lead" => {
            // fat: detuned saws, a square an octave down and a sine sub
            x.on(0, SAW, 0.8).uni(0, 2.0, 14.0, 0.3)
                .on(1, SQUARE, 0.6).osc(1, p::OCT, -1.0)
                .v(p::SUB_LEVEL, 0.35)
                .f1(LP24, 1500.0, 0.2).v(p::F1_KEY, 0.5).v(p::F1_ENV, 24.0)
                .env(1, 0.0, 320.0, 0.4, 150.0)
                .env(0, 2.0, 0.0, 1.0, 120.0)
                .mono(50.0).v(p::VEL_FILTER, 12.0)
                .v(p::GAIN, -12.9)
                .wheel(dst::F1_CUT, 0.35);
        }
        "Sync lead" => {
            // the sync wavetable swept by an envelope
            x.wt(0, T_SYNC, 0.2, 0.8).uni(0, 2.0, 8.0, 0.3)
                .f1(LP24, 9000.0, 0.1).v(p::F1_KEY, 0.3)
                .env(1, 350.0, 700.0, 0.35, 200.0).m(src::ENV2, dst::OSC_POS, 0.5)
                .env(0, 3.0, 0.0, 1.0, 140.0)
                .mono(40.0)
                .v(p::GAIN, -10.6)
                .wheel(dst::OSC_POS, 0.3);
        }
        "Hoover" => {
            // wide detuned saws over a pulse with a moving width; the pitch swoops up into each note
            x.on(0, SAW, 0.7).uni(0, 6.0, 38.0, 0.9)
                .on(1, SQUARE, 0.45).osc(1, p::OCT, -1.0).uni(1, 3.0, 25.0, 0.6)
                .on(2, SAW, 0.35).osc(2, p::OCT, 1.0).uni(2, 3.0, 30.0, 0.8)
                .lfo(0, L_TRI, 4.0, "off").m(src::LFO1, dst::PW, 0.3)
                .f1(LP24, 4200.0, 0.1).v(p::F1_KEY, 0.3)
                .shaper(SOFT, 6.0, 0.6)
                .env(1, 0.0, 200.0, 0.0, 200.0).m(src::ENV2, dst::PITCH, -0.12)
                .env(0, 8.0, 0.0, 1.0, 260.0)
                .v(p::MONO, 1.0).v(p::GLIDE, 110.0)
                .v(p::GAIN, -15.2)
                .wheel(dst::F1_CUT, -0.4);
        }
        // ------------------------------------------------------------------------------- pad
        "Pad" => {
            // wide unison saws and a moving wavetable, slow attack and release
            x.osc(0, p::SHAPE, SAW).osc(0, p::UNISON, 7.0).osc(0, p::DETUNE, 22.0).osc(0, p::SPREAD, 0.9).osc(0, p::LEVEL, 0.6)
                .osc(1, p::ON, 1.0).osc(1, p::MODE, 1.0).osc(1, p::TABLE, 0.0).osc(1, p::POS, 0.35).osc(1, p::UNISON, 5.0)
                .osc(1, p::DETUNE, 15.0).osc(1, p::SPREAD, 0.7).osc(1, p::OCT, 1.0).osc(1, p::LEVEL, 0.35)
                .v(p::F1_TYPE, LP12).v(p::F1_CUT, 2200.0).v(p::F1_RES, 0.15).v(p::F1_KEY, 0.3)
                .lfo(0, L_TRI, 0.15, "off").m(src::LFO1, dst::OSC_POS + 1, 0.3)
                .lfo(1, L_SINE, 0.3, "off").m(src::LFO2, dst::F1_CUT, 0.04)
                .env(0, 600.0, 1000.0, 0.85, 1500.0)
                .v(p::VOICES, 12.0).v(p::GAIN, -14.0)
                .wheel(dst::F1_CUT, 0.3);
        }
        "Warm pad" => {
            // soft: detuned saws and a triangle an octave down behind a low ladder
            x.on(0, SAW, 0.6).uni(0, 5.0, 18.0, 0.8)
                .wt(1, T_ANALOG, 0.2, 0.45).osc(1, p::OCT, -1.0).uni(1, 3.0, 10.0, 0.5)
                .f1(LP24, 700.0, 0.1).v(p::F1_KEY, 0.4)
                .lfo(0, L_SINE, 0.25, "off").m(src::LFO1, dst::F1_CUT, 0.03)
                .env(0, 700.0, 1500.0, 0.85, 1800.0)
                .v(p::VOICES, 12.0).v(p::VEL_AMP, 0.5).v(p::VEL_FILTER, 8.0)
                .v(p::GAIN, -10.7)
                .wheel(dst::F1_CUT, 0.4);
        }
        "New age pad" => {
            // a soft bell at the start of a glassy pad
            x.wt(0, T_FM, 0.12, 0.6).uni(0, 3.0, 12.0, 0.7)
                .on(1, SINE, 0.0).osc(1, p::OCT, 2.0)
                .wt(2, T_ANALOG, 0.25, 0.45).uni(2, 4.0, 15.0, 0.8)
                .f1(LP12, 3200.0, 0.1).v(p::F1_KEY, 0.4)
                .env(2, 0.0, 900.0, 0.0, 900.0).m(src::ENV3, dst::OSC_LEVEL + 1, 0.4)
                .lfo(0, L_TRI, 0.2, "off").m(src::LFO1, dst::OSC_POS, 0.08)
                .env(0, 140.0, 1500.0, 0.8, 1500.0)
                .v(p::VOICES, 12.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -14.1)
                .wheel(dst::F1_CUT, 0.3);
        }
        "Choir pad" => {
            // many voices on "aah", a few an octave down on "oh"
            x.wt(0, T_VOWEL, 0.0, 0.7).uni(0, 5.0, 16.0, 0.8)
                .wt(1, T_VOWEL, 0.75, 0.4).osc(1, p::OCT, -1.0).uni(1, 3.0, 12.0, 0.6)
                .f1(LP12, 3400.0, 0.0).v(p::F1_KEY, 0.3)
                .lfo(0, L_TRI, 0.2, "off").m(src::LFO1, dst::OSC_POS, 0.06)
                .env(0, 450.0, 0.0, 1.0, 1200.0)
                .v(p::VOICES, 10.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, 2.2)
                .wheel(dst::OSC_POS, 0.5);
        }
        "Bowed pad" => {
            // bowed glass: a thin glassy tone that swells slowly, with a little bow noise
            x.wt(0, T_FM, 0.08, 0.7).uni(0, 3.0, 9.0, 0.6)
                .on(1, TRI, 0.25).osc(1, p::OCT, 1.0)
                .v(p::NOISE, 0.03).v(p::NOISE_COLOR, 0.3)
                .f1(LP12, 2600.0, 0.2).v(p::F1_KEY, 0.5)
                .lfo(0, L_SINE, 4.5, "off").m(src::LFO1, dst::AMP, 0.06)
                .env(0, 900.0, 0.0, 1.0, 1500.0)
                .v(p::VOICES, 10.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -15.6)
                .wheel(dst::F1_CUT, 0.35);
        }
        "Metallic pad" => {
            // a sine phase-modulated by one that is not a harmonic of it, the depth drifting
            x.on(0, SINE, 0.8).osc(0, p::FM_FROM, FROM_B).osc(0, p::FM, 0.22).uni(0, 2.0, 8.0, 0.6)
                .on(1, SINE, 0.0).osc(1, p::OCT, 1.0).osc(1, p::SEMI, 6.0).osc(1, p::FINE, 20.0)
                .wt(2, T_FM, 0.45, 0.25).uni(2, 3.0, 14.0, 0.8)
                .f1(LP12, 6500.0, 0.0).v(p::F1_KEY, 0.3)
                .lfo(0, L_TRI, 0.18, "off").m(src::LFO1, dst::OSC_FM, 0.08)
                .env(0, 500.0, 0.0, 1.0, 1500.0)
                .v(p::VOICES, 10.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -19.0)
                .wheel(dst::OSC_FM, 0.25);
        }
        "Halo pad" => {
            // voices on "oo" with air above them and a faint high shimmer
            x.wt(0, T_VOWEL, 0.95, 0.7).uni(0, 5.0, 20.0, 0.9)
                .on(2, SINE, 0.1).osc(2, p::OCT, 2.0).uni(2, 3.0, 25.0, 1.0)
                .v(p::NOISE, 0.2).v(p::NOISE_COLOR, 0.7)
                .f1(LP12, 5000.0, 0.0).v(p::F1_KEY, 0.3)
                .lfo(0, L_TRI, 0.15, "off").m(src::LFO1, dst::OSC_POS, -0.1)
                .env(0, 650.0, 0.0, 1.0, 2000.0)
                .v(p::VOICES, 10.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -2.7)
                .wheel(dst::NOISE, 0.25);
        }
        "Sweep pad" => {
            // a resonant ladder that opens slowly and keeps moving
            x.on(0, SAW, 0.7).uni(0, 5.0, 20.0, 0.9)
                .on(1, SAW, 0.4).osc(1, p::OCT, -1.0)
                .f1(LP24, 380.0, 0.5).v(p::F1_KEY, 0.3).v(p::F1_ENV, 30.0)
                .env(1, 2600.0, 3000.0, 0.6, 1500.0)
                .lfo(0, L_TRI, 0.12, "off").m(src::LFO1, dst::F1_CUT, 0.2)
                .env(0, 400.0, 0.0, 1.0, 1500.0)
                .v(p::VOICES, 10.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -12.4)
                .wheel(dst::F1_CUT, 0.4);
        }
        "Synth strings 1" => {
            // a bright ensemble of saws
            x.on(0, SAW, 0.7).uni(0, 6.0, 25.0, 0.9)
                .on(1, SAW, 0.3).osc(1, p::OCT, 1.0).uni(1, 4.0, 18.0, 0.8)
                .f1(LP12, 3600.0, 0.05).v(p::F1_KEY, 0.4)
                .env(0, 90.0, 0.0, 1.0, 500.0)
                .v(p::VOICES, 12.0).v(p::VEL_AMP, 0.5).v(p::VEL_FILTER, 8.0)
                .v(p::GAIN, -15.4)
                .wheel(dst::F1_CUT, 0.3);
        }
        "Synth strings 2" => {
            // softer and slower: pulses with a moving width
            x.on(0, SQUARE, 0.7).uni(0, 4.0, 16.0, 0.9)
                .on(1, SAW, 0.25).uni(1, 3.0, 12.0, 0.7)
                .lfo(0, L_TRI, 0.6, "off").m(src::LFO1, dst::PW, 0.25)
                .f1(LP24, 1700.0, 0.05).v(p::F1_KEY, 0.4)
                .env(0, 280.0, 0.0, 1.0, 900.0)
                .v(p::VOICES, 12.0).v(p::VEL_AMP, 0.5).v(p::VEL_FILTER, 8.0)
                .v(p::GAIN, -16.7)
                .wheel(dst::F1_CUT, 0.35);
        }
        "Synth voice" => {
            // voices on "ooh" that start quickly
            x.wt(0, T_VOWEL, 0.8, 0.7).uni(0, 4.0, 12.0, 0.8)
                .wt(1, T_VOWEL, 0.95, 0.25).osc(1, p::OCT, 1.0).uni(1, 2.0, 10.0, 0.6)
                .f1(LP12, 2600.0, 0.0).v(p::F1_KEY, 0.3)
                .env(0, 110.0, 0.0, 1.0, 500.0)
                .v(p::VOICES, 10.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, 1.8)
                .wheel(dst::OSC_POS, -0.5);
        }
        // ------------------------------------------------------------------------------ keys
        "Pluck" => {
            // saw and square through a ladder closed by a short envelope
            x.osc(0, p::SHAPE, SAW).osc(0, p::UNISON, 3.0).osc(0, p::DETUNE, 10.0)
                .osc(1, p::ON, 1.0).osc(1, p::SHAPE, SQUARE).osc(1, p::OCT, 1.0).osc(1, p::LEVEL, 0.4)
                .v(p::F1_TYPE, LP24).v(p::F1_CUT, 300.0).v(p::F1_RES, 0.3).v(p::F1_KEY, 0.5).v(p::F1_ENV, 60.0)
                .env(1, 0.0, 220.0, 0.0, 200.0)
                .env(0, 1.0, 400.0, 0.0, 250.0)
                .v(p::VEL_FILTER, 12.0).v(p::GAIN, -10.0)
                .wheel(dst::F1_CUT, 0.3);
        }
        "Arp pluck" => {
            // very short and bright: a narrow pulse through a ladder that snaps shut
            x.wt(0, T_ANALOG, 0.8, 0.8)
                .on(1, SAW, 0.4).osc(1, p::FINE, 8.0)
                .f1(LP24, 700.0, 0.25).v(p::F1_KEY, 0.6).v(p::F1_ENV, 48.0)
                .env(1, 0.0, 110.0, 0.0, 110.0)
                .env(0, 1.0, 170.0, 0.0, 130.0)
                .v(p::VEL_FILTER, 16.0)
                .v(p::GAIN, -6.4)
                .wheel(dst::F1_CUT, 0.35);
        }
        "Stab" => {
            // a short chord hit: wide saws, the ladder closing fast
            x.on(0, SAW, 0.7).uni(0, 5.0, 22.0, 0.8)
                .on(1, SAW, 0.35).osc(1, p::OCT, 1.0).uni(1, 3.0, 16.0, 0.7)
                .f1(LP24, 1500.0, 0.2).v(p::F1_KEY, 0.4).v(p::F1_ENV, 34.0)
                .env(1, 0.0, 200.0, 0.0, 180.0)
                .env(0, 1.0, 300.0, 0.0, 180.0)
                .v(p::VOICES, 12.0).v(p::VEL_FILTER, 12.0)
                .v(p::GAIN, -8.8)
                .wheel(dst::F1_CUT, 0.35);
        }
        "Polysynth" => {
            // saws and a pulse with a filter that opens at the hit and settles
            x.on(0, SAW, 0.7).osc(0, p::FINE, -2.0).uni(0, 3.0, 14.0, 0.7)
                .on(1, SQUARE, 0.45).osc(1, p::PW, 0.45).osc(1, p::FINE, 4.0)
                .f1(LP24, 1400.0, 0.2).v(p::F1_KEY, 0.4).v(p::F1_ENV, 30.0)
                .env(1, 0.0, 380.0, 0.35, 300.0)
                .env(0, 4.0, 700.0, 0.75, 350.0)
                .v(p::VOICES, 12.0).v(p::VEL_FILTER, 14.0)
                .v(p::GAIN, -12.2)
                .wheel(dst::F1_CUT, 0.35);
        }
        "Supersaw" => {
            // seven detuned saws and seven more an octave up, wide
            x.on(0, SAW, 0.7).uni(0, 7.0, 30.0, 0.9)
                .on(1, SAW, 0.35).osc(1, p::OCT, 1.0).uni(1, 7.0, 42.0, 1.0)
                .f1(LP12, 5200.0, 0.05).v(p::F1_KEY, 0.4)
                .env(0, 5.0, 0.0, 1.0, 320.0)
                .v(p::VOICES, 12.0).v(p::VEL_FILTER, 10.0)
                .v(p::GAIN, -14.5)
                .wheel(dst::F1_CUT, 0.3);
        }
        "Synth brass 1" => {
            // saws with a filter that opens just after the note starts
            x.on(0, SAW, 0.8).osc(0, p::FINE, 3.0).uni(0, 3.0, 12.0, 0.6)
                .on(1, SAW, 0.5).osc(1, p::FINE, -4.0)
                .f1(LP24, 520.0, 0.15).v(p::F1_KEY, 0.4).v(p::F1_ENV, 40.0)
                .env(1, 50.0, 380.0, 0.55, 200.0)
                .env(0, 14.0, 0.0, 1.0, 180.0)
                .v(p::VOICES, 10.0).v(p::VEL_FILTER, 16.0)
                .v(p::GAIN, -13.8)
                .wheel(dst::F1_CUT, 0.3);
        }
        "Synth brass 2" => {
            // softer and slower: a pulse over a saw an octave down
            x.on(0, SQUARE, 0.7).osc(0, p::PW, 0.4)
                .on(1, SAW, 0.45).osc(1, p::OCT, -1.0)
                .f1(LP24, 520.0, 0.1).v(p::F1_KEY, 0.4).v(p::F1_ENV, 30.0)
                .env(1, 100.0, 550.0, 0.5, 250.0)
                .env(0, 40.0, 0.0, 1.0, 250.0)
                .v(p::VOICES, 10.0).v(p::VEL_FILTER, 14.0)
                .v(p::GAIN, -13.7)
                .wheel(dst::F1_CUT, 0.3);
        }
        "Bell" => {
            // a sine phase-modulated at 3.5 times its pitch, the modulation dying away slowly
            x.on(0, SINE, 0.8).osc(0, p::FM_FROM, FROM_B).osc(0, p::FM, 0.05)
                .on(1, SINE, 0.0).osc(1, p::OCT, 1.0).osc(1, p::SEMI, 10.0).osc(1, p::FINE, -31.0)
                .v(p::F1_TYPE, OFF)
                .env(1, 0.0, 1800.0, 0.0, 1800.0).m(src::ENV2, dst::OSC_FM, 0.2)
                .m(src::VELOCITY, dst::OSC_FM, 0.1)
                .env(0, 1.0, 3500.0, 0.0, 2500.0)
                .v(p::VOICES, 12.0)
                .v(p::GAIN, -16.2)
                .wheel(dst::OSC_FM, 0.25);
        }
        "Synth electric piano" => {
            // a sine phase-modulated at its own pitch, more for a harder hit, with a short
            // high tine at the start
            x.on(0, SINE, 0.8).osc(0, p::FM_FROM, FROM_B).osc(0, p::FM, 0.03)
                .on(1, SINE, 0.0)
                .on(2, SINE, 0.0).osc(2, p::OCT, 3.0).osc(2, p::SEMI, 10.0)
                .v(p::F1_TYPE, OFF)
                .env(1, 0.0, 600.0, 0.15, 300.0).m(src::ENV2, dst::OSC_FM, 0.18)
                .m(src::VELOCITY, dst::OSC_FM, 0.14)
                .env(2, 0.0, 130.0, 0.0, 130.0).m(src::ENV3, dst::OSC_LEVEL + 2, 0.1)
                .env(0, 1.0, 4000.0, 0.0, 260.0)
                .v(p::VOICES, 12.0)
                .v(p::GAIN, -11.0)
                .wheel(dst::OSC_FM, 0.25);
        }
        "Synth organ" => {
            // four sines as drawbars: the note, an octave below, an octave above and the fifth
            // above that
            x.on(0, SINE, 0.8).fixed_phase(0)
                .on(1, SINE, 0.45).osc(1, p::OCT, 1.0).fixed_phase(1)
                .on(2, SINE, 0.3).osc(2, p::OCT, 1.0).osc(2, p::SEMI, 7.0).fixed_phase(2)
                .v(p::SUB_LEVEL, 0.5)
                .v(p::F1_TYPE, OFF)
                .env(0, 4.0, 0.0, 1.0, 50.0)
                .v(p::VEL_AMP, 0.25)
                .v(p::GAIN, -18.3)
                .vibrato(6.5, 25.0);
        }
        // --------------------------------------------------------------------------- effects
        "Rain" => {
            // a bright glassy pluck over a quiet pad, each note somewhere else between the speakers
            x.wt(0, T_FM, 0.3, 0.0).osc(0, p::OCT, 1.0).uni(0, 3.0, 14.0, 0.8)
                .wt(1, T_ANALOG, 0.3, 0.3).uni(1, 4.0, 16.0, 0.9)
                .f1(LP12, 7000.0, 0.1).v(p::F1_KEY, 0.3)
                .env(2, 0.0, 700.0, 0.25, 700.0).m(src::ENV3, dst::OSC_LEVEL, 0.8)
                .m(src::RANDOM, dst::PAN, 0.6)
                .env(0, 2.0, 2200.0, 0.55, 1500.0)
                .v(p::VOICES, 12.0)
                .v(p::GAIN, -11.9)
                .wheel(dst::F1_CUT, -0.4);
        }
        "Soundtrack" => {
            // saws on the note and its fifth over a low sine, the filter opening over seconds
            x.on(0, SAW, 0.7).uni(0, 5.0, 18.0, 0.9)
                .on(1, SAW, 0.45).osc(1, p::SEMI, 7.0).uni(1, 3.0, 14.0, 0.8)
                .on(2, SINE, 0.5).osc(2, p::OCT, -1.0)
                .f1(LP24, 320.0, 0.25).v(p::F1_KEY, 0.3).v(p::F1_ENV, 36.0)
                .env(1, 2400.0, 3000.0, 0.6, 2000.0)
                .env(0, 900.0, 0.0, 1.0, 2500.0)
                .v(p::VOICES, 10.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -13.3)
                .wheel(dst::F1_CUT, 0.35);
        }
        "Crystal" => {
            // glass: a sine phase-modulated far above its pitch and a high ping, both dying away
            x.on(0, SINE, 0.8).osc(0, p::FM_FROM, FROM_B).osc(0, p::FM, 0.03)
                .on(1, SINE, 0.0).osc(1, p::OCT, 2.0).osc(1, p::SEMI, 10.0)
                .on(2, SINE, 0.0).osc(2, p::OCT, 2.0)
                .v(p::F1_TYPE, OFF)
                .env(1, 0.0, 500.0, 0.0, 500.0).m(src::ENV2, dst::OSC_FM, 0.25)
                .env(2, 0.0, 350.0, 0.0, 350.0).m(src::ENV3, dst::OSC_LEVEL + 2, 0.4)
                .m(src::RANDOM, dst::PAN, 0.4)
                .env(0, 1.0, 1600.0, 0.0, 1200.0)
                .v(p::VOICES, 12.0)
                .v(p::GAIN, -15.7)
                .wheel(dst::OSC_FM, 0.15);
        }
        "Atmosphere" => {
            // a plucked start that settles into a warm pad
            x.on(0, SAW, 0.7)
                .wt(1, T_ANALOG, 0.15, 0.5).uni(1, 4.0, 14.0, 0.8)
                .on(2, SINE, 0.15).osc(2, p::OCT, 1.0)
                .f1(LP24, 650.0, 0.15).v(p::F1_KEY, 0.5).v(p::F1_ENV, 38.0)
                .env(1, 0.0, 320.0, 0.0, 300.0)
                .env(0, 2.0, 2600.0, 0.6, 1800.0)
                .v(p::VOICES, 12.0).v(p::VEL_FILTER, 10.0)
                .v(p::GAIN, -10.0)
                .wheel(dst::F1_CUT, 0.35);
        }
        "Brightness" => {
            // shiny: high saws and a glassy wavetable with the low end thinned out
            x.on(0, SAW, 0.5).osc(0, p::OCT, 1.0).uni(0, 4.0, 16.0, 0.9)
                .wt(1, T_FM, 0.55, 0.6).uni(1, 2.0, 10.0, 0.6)
                .f1(HP12, 500.0, 0.0)
                .f2(LP12, 12000.0, 0.0)
                .env(0, 5.0, 2000.0, 0.55, 900.0)
                .v(p::VOICES, 12.0)
                .v(p::GAIN, -10.0)
                .wheel(dst::OSC_POS + 1, 0.3);
        }
        "Goblins" => {
            // dark and restless: a talking wavetable and a low saw behind a ladder that wanders
            x.wt(0, T_TALK, 0.2, 0.7).uni(0, 3.0, 20.0, 0.8)
                .on(1, SAW, 0.4).osc(1, p::OCT, -1.0).osc(1, p::FINE, 9.0)
                .f1(LP24, 520.0, 0.45).v(p::F1_KEY, 0.3).v(p::F1_ENV, 20.0)
                .env(1, 1800.0, 2000.0, 0.5, 2000.0)
                .lfo(0, L_RANDOM, 0.7, "off").m(src::LFO1, dst::OSC_POS, 0.3)
                .lfo(1, L_STEPS, 3.0, "off").m(src::LFO2, dst::F1_CUT, 0.1)
                .env(0, 1100.0, 0.0, 1.0, 2500.0)
                .v(p::VOICES, 10.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -18.9)
                .wheel(dst::F1_CUT, 0.4);
        }
        "Echoes" => {
            // a pad cut into repeats in time with the song, each one quieter and darker
            x.wt(0, T_ANALOG, 0.42, 0.7).uni(0, 3.0, 12.0, 0.8)
                .on(1, SINE, 0.2).osc(1, p::OCT, 1.0)
                .f1(LP12, 900.0, 0.1).v(p::F1_KEY, 0.4).v(p::F1_ENV, 30.0)
                .env(1, 0.0, 3200.0, 0.0, 1500.0)
                .lfo(0, L_SAW_DOWN, 2.0, "1/8D").m(src::LFO1, dst::AMP, 0.9)
                .env(0, 2.0, 4000.0, 0.1, 1500.0)
                .v(p::VOICES, 10.0)
                .v(p::GAIN, -14.7)
                .wheel(dst::F1_CUT, 0.3);
        }
        "Sci-fi" => {
            // a sine phase-modulated by one that drifts out of tune, over a slow sync sweep
            x.on(0, SINE, 0.8).osc(0, p::FM_FROM, FROM_B).osc(0, p::FM, 0.2)
                .on(1, SINE, 0.0).osc(1, p::OCT, 1.0).osc(1, p::SEMI, 5.0)
                .wt(2, T_SYNC, 0.3, 0.25).uni(2, 2.0, 10.0, 0.8)
                .f1(LP12, 7000.0, 0.0)
                .lfo(0, L_TRI, 0.2, "off").m(src::LFO1, dst::OSC_FM, 0.12).m(src::LFO1, dst::OSC_POS + 2, 0.25)
                .lfo(1, L_RANDOM, 0.8, "off").m(src::LFO2, dst::OSC_PITCH + 1, 0.03)
                .env(0, 300.0, 0.0, 1.0, 1500.0)
                .v(p::VOICES, 10.0).v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -16.8)
                .wheel(dst::OSC_FM, 0.25);
        }
        "Noise riser" => {
            // filtered noise and wide saws; envelopes open the band-pass and lift the pitch
            x.v(p::NOISE, 0.8).v(p::NOISE_COLOR, 0.3)
                .osc(0, p::SHAPE, SAW).osc(0, p::UNISON, 5.0).osc(0, p::DETUNE, 40.0).osc(0, p::SPREAD, 1.0).osc(0, p::LEVEL, 0.25)
                .v(p::F1_TYPE, BP12).v(p::F1_CUT, 300.0).v(p::F1_RES, 0.5).v(p::F1_ENV, 60.0)
                .env(1, 4000.0, 0.0, 1.0, 300.0)
                .env(2, 4000.0, 0.0, 1.0, 300.0).m(src::ENV3, dst::PITCH, 0.5)
                .lfo(1, L_SINE, 0.5, "off").m(src::LFO2, dst::PAN, 0.4)
                .env(0, 3500.0, 0.0, 1.0, 400.0)
                .v(p::GAIN, -8.0)
                .wheel(dst::F1_RES, 0.3);
        }
        "Noise downlifter" => {
            // the riser backwards: loud and bright at the start, the band-pass and the pitch
            // falling as it fades
            x.v(p::NOISE, 0.8).v(p::NOISE_COLOR, 0.3)
                .on(0, SAW, 0.25).uni(0, 5.0, 40.0, 1.0)
                .f1(BP12, 300.0, 0.5).v(p::F1_ENV, 60.0)
                .env(1, 0.0, 4000.0, 0.0, 400.0)
                .env(2, 0.0, 4000.0, 0.0, 400.0).m(src::ENV3, dst::PITCH, 0.5)
                .lfo(1, L_SINE, 0.5, "off").m(src::LFO2, dst::PAN, 0.4)
                .env(0, 15.0, 4200.0, 0.0, 400.0)
                .v(p::GAIN, -6.6)
                .wheel(dst::F1_RES, 0.3);
        }
        "White noise sweep" => {
            // noise through a band-pass that sweeps up and back down while the note is held
            x.osc(0, p::ON, 0.0)
                .v(p::NOISE, 1.0)
                .f1(BP12, 1400.0, 0.55)
                .lfo(0, L_TRI, 0.25, "off").m(src::LFO1, dst::F1_CUT, 0.45)
                .env(0, 300.0, 0.0, 1.0, 500.0)
                .v(p::VEL_AMP, 0.5)
                .v(p::GAIN, -10.2)
                .wheel(dst::F1_RES, 0.35);
        }
        "Laser zap" => {
            // a saw and a square whose pitch falls three octaves in a blink
            x.on(0, SAW, 0.7).fixed_phase(0)
                .on(1, SQUARE, 0.4).osc(1, p::FINE, 12.0).fixed_phase(1)
                .f1(LP24, 7000.0, 0.35)
                .env(1, 0.0, 200.0, 0.0, 200.0).m(src::ENV2, dst::PITCH, 1.0).m(src::ENV2, dst::PITCH, 0.6)
                .env(0, 1.0, 260.0, 0.0, 90.0)
                .v(p::GAIN, -3.6)
                .wheel(dst::PITCH, 0.5);
        }
        // ----------------------------------------------------------------------------- drums
        "Synth kick" => {
            // a sine that falls from a click to 49 Hz, with soft drive; the same on every key
            x.on(0, SINE, 0.9).osc(0, p::OCT, -2.0).osc(0, p::SEMI, -5.0).fixed_phase(0)
                .same_pitch_on_every_key()
                .v(p::F1_TYPE, OFF)
                .shaper(SOFT, 6.0, 0.7)
                .env(1, 0.0, 60.0, 0.0, 60.0).m(src::ENV2, dst::PITCH, 1.0).m(src::ENV2, dst::PITCH, 0.2)
                .env(0, 1.0, 380.0, 0.0, 120.0)
                .v(p::VOICES, 2.0)
                .v(p::GAIN, -8.0)
                .wheel(dst::SHAPER_DRIVE, 0.4);
        }
        "Synth snare" => {
            // a short triangle that drops in pitch under a burst of bright noise; the same on
            // every key
            x.on(0, TRI, 0.0).osc(0, p::SEMI, -6.0).fixed_phase(0)
                .same_pitch_on_every_key()
                .v(p::NOISE, 0.75).v(p::NOISE_COLOR, 0.0)
                .f1(HP12, 160.0, 0.0)
                .f2(LP12, 8000.0, 0.0)
                .env(1, 0.0, 45.0, 0.0, 45.0).m(src::ENV2, dst::PITCH, 0.25)
                .env(2, 0.0, 120.0, 0.0, 120.0).m(src::ENV3, dst::OSC_LEVEL, 0.9)
                .env(0, 1.0, 330.0, 0.0, 110.0)
                .v(p::VOICES, 2.0)
                .v(p::GAIN, -1.1)
                .wheel(dst::NOISE, -0.5);
        }
        "Synth clap" => {
            // band-passed noise. LFO 1 cuts it into bursts: it starts fast and envelope 2 slows it
            // to a stop within a few bursts, so the last burst is the tail (envelope 3 only lifts
            // its starting rate above what the rate knob reaches)
            x.osc(0, p::ON, 0.0)
                .v(p::NOISE, 1.0).v(p::NOISE_COLOR, 0.2)
                .f1(BP12, 1100.0, 0.45)
                .f2(LP12, 3500.0, 0.0)
                .lfo(0, L_SAW_DOWN, 44.5, "off").m(src::LFO1, dst::AMP, 1.0)
                .env(2, 0.0, 0.0, 1.0, 5000.0).m(src::ENV3, dst::LFO1_RATE, 0.5)
                .env(1, 168.0, 0.0, 1.0, 5000.0).m(src::ENV2, dst::LFO1_RATE, -1.0).m(src::ENV2, dst::LFO1_RATE, -1.0).m(src::ENV2, dst::LFO1_RATE, -1.0)
                .env(0, 1.0, 280.0, 0.0, 150.0)
                .v(p::VOICES, 2.0)
                .v(p::GAIN, 4.0)
                .wheel(dst::F1_CUT, 0.2);
        }
        "Synth closed hat" => {
            // very short bright noise over two high squares that are not in tune with each other;
            // the same on every key
            x.on(0, SQUARE, 0.2).osc(0, p::OCT, 4.0)
                .on(1, SQUARE, 0.2).osc(1, p::OCT, 4.0).osc(1, p::SEMI, 7.0).osc(1, p::FINE, 30.0)
                .same_pitch_on_every_key()
                .v(p::NOISE, 1.0).v(p::NOISE_COLOR, 1.0)
                .f1(HP24, 7000.0, 0.1)
                .env(0, 1.0, 90.0, 0.0, 45.0)
                .v(p::VOICES, 2.0)
                .v(p::GAIN, -8.3)
                .wheel(dst::F1_CUT, -0.2);
        }
        "Synth open hat" => {
            // the closed hat left to ring
            x.on(0, SQUARE, 0.2).osc(0, p::OCT, 4.0)
                .on(1, SQUARE, 0.2).osc(1, p::OCT, 4.0).osc(1, p::SEMI, 7.0).osc(1, p::FINE, 30.0)
                .same_pitch_on_every_key()
                .v(p::NOISE, 1.0).v(p::NOISE_COLOR, 1.0)
                .f1(HP24, 6500.0, 0.1)
                .env(0, 1.0, 480.0, 0.0, 220.0)
                .v(p::VOICES, 2.0)
                .v(p::GAIN, -13.4)
                .wheel(dst::F1_CUT, -0.2);
        }
        "Synth tom" => {
            // a sine an octave under the key that drops in pitch as it rings, with a little
            // stick noise at the hit
            x.on(0, SINE, 0.9).osc(0, p::OCT, -1.0).fixed_phase(0)
                .f1(LP12, 2500.0, 0.0)
                .shaper(SOFT, 0.0, 0.5)
                .env(1, 0.0, 70.0, 0.0, 70.0).m(src::ENV2, dst::PITCH, 0.3)
                .env(2, 0.0, 30.0, 0.0, 30.0).m(src::ENV3, dst::NOISE, 0.2)
                .env(0, 1.0, 600.0, 0.0, 200.0)
                .v(p::VOICES, 4.0)
                .v(p::GAIN, -9.2)
                .wheel(dst::SHAPER_DRIVE, 0.5);
        }
        _ => unreachable!(),
    }
    s.params.settle();
    s.times();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique_and_every_group_is_listed() {
        for (k, a) in LIST.iter().enumerate() {
            assert!(GROUPS.contains(&a.group), "{}: group {}", a.name, a.group);
            assert!(a.programs.iter().all(|g| *g < 128), "{}", a.name);
            for b in &LIST[k + 1..] {
                assert!(!a.name.eq_ignore_ascii_case(b.name), "{} twice", a.name);
                assert!(a.programs.iter().all(|g| !b.programs.contains(g)), "{} and {} share a program", a.name, b.name);
            }
        }
        // group by group, in the order of `GROUPS`
        let order: Vec<usize> = LIST.iter().map(|a| GROUPS.iter().position(|g| *g == a.group).unwrap()).collect();
        assert!(order.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(NAMES.len(), LIST.len());
    }

    #[test]
    fn every_preset_loads() {
        for name in NAMES {
            assert!(Synth::preset(name).is_some(), "{name}");
        }
        assert!(Synth::preset("No such preset").is_none());
    }
}
