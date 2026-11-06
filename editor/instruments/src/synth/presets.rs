//! Factory presets. Each starts from the default values and sets what it needs.

use super::{dst, p, src, Synth};
use crate::lfo;

pub const NAMES: [&str; 8] = ["Sub", "Reese", "Growl", "Pad", "Pluck", "Lead", "Choir lead", "Noise riser"];

struct Set<'a>(&'a mut Synth, usize);

impl Set<'_> {
    fn v(&mut self, id: u32, value: f64) -> &mut Self {
        self.0.params.set(id, value);
        self
    }
    fn osc(&mut self, o: u32, k: u32, value: f64) -> &mut Self {
        self.v(p::osc(o, k), value)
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
        self.1 += 1;
        self.v(p::mm(s, 0), source as f64).v(p::mm(s, 1), target as f64).v(p::mm(s, 2), amount)
    }
}

const SINE: f64 = 0.0;
const SAW: f64 = 2.0;
const SQUARE: f64 = 3.0;
// filter types (filter::Mode::from_index)
const OFF: f64 = 0.0;
const LP12: f64 = 1.0;
const BP12: f64 = 2.0;
const LP24: f64 = 5.0;
// LFO shapes
const L_SINE: i32 = 0;
const L_TRI: i32 = 1;
const L_SQUARE: i32 = 4;

/// Set a factory preset by name; false if there is none.
pub fn apply(s: &mut Synth, name: &str) -> bool {
    if !NAMES.contains(&name) {
        return false;
    }
    s.defaults();
    let mut x = Set(s, 0);
    match name {
        "Sub" => {
            // a clean sine with a little soft drive for small speakers
            x.osc(0, p::SHAPE, SINE).osc(0, p::LEVEL, 0.9).osc(0, p::RANDOM, 0.0)
                .v(p::F1_TYPE, OFF)
                .v(p::SHAPER, 1.0).v(p::SHAPER_DRIVE, 4.0).v(p::SHAPER_MIX, 0.35)
                .env(0, 3.0, 0.0, 1.0, 80.0)
                .v(p::MONO, 1.0).v(p::GLIDE, 40.0).v(p::GLIDE_LEGATO, 1.0).v(p::VEL_AMP, 0.3)
                .v(p::GAIN, -4.0);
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
                .v(p::MONO, 1.0).v(p::GLIDE, 60.0).v(p::GLIDE_LEGATO, 1.0).v(p::GAIN, -10.0);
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
                .v(p::MONO, 1.0).v(p::GLIDE, 30.0).v(p::GLIDE_LEGATO, 1.0).v(p::GAIN, -12.0);
        }
        "Pad" => {
            // wide unison saws and a moving wavetable, slow attack and release
            x.osc(0, p::SHAPE, SAW).osc(0, p::UNISON, 7.0).osc(0, p::DETUNE, 22.0).osc(0, p::SPREAD, 0.9).osc(0, p::LEVEL, 0.6)
                .osc(1, p::ON, 1.0).osc(1, p::MODE, 1.0).osc(1, p::TABLE, 0.0).osc(1, p::POS, 0.35).osc(1, p::UNISON, 5.0)
                .osc(1, p::DETUNE, 15.0).osc(1, p::SPREAD, 0.7).osc(1, p::OCT, 1.0).osc(1, p::LEVEL, 0.35)
                .v(p::F1_TYPE, LP12).v(p::F1_CUT, 2200.0).v(p::F1_RES, 0.15).v(p::F1_KEY, 0.3)
                .lfo(0, L_TRI, 0.15, "off").m(src::LFO1, dst::OSC_POS + 1, 0.3)
                .lfo(1, L_SINE, 0.3, "off").m(src::LFO2, dst::F1_CUT, 0.04)
                .env(0, 600.0, 1000.0, 0.85, 1500.0)
                .v(p::VOICES, 12.0).v(p::GAIN, -14.0);
        }
        "Pluck" => {
            // saw and square through a ladder closed by a short envelope
            x.osc(0, p::SHAPE, SAW).osc(0, p::UNISON, 3.0).osc(0, p::DETUNE, 10.0)
                .osc(1, p::ON, 1.0).osc(1, p::SHAPE, SQUARE).osc(1, p::OCT, 1.0).osc(1, p::LEVEL, 0.4)
                .v(p::F1_TYPE, LP24).v(p::F1_CUT, 300.0).v(p::F1_RES, 0.3).v(p::F1_KEY, 0.5).v(p::F1_ENV, 60.0)
                .env(1, 0.0, 220.0, 0.0, 200.0)
                .env(0, 1.0, 400.0, 0.0, 250.0)
                .v(p::VEL_FILTER, 12.0).v(p::GAIN, -10.0);
        }
        "Lead" => {
            // unison saw and a narrow pulse an octave up, gentle vibrato, legato glide
            x.osc(0, p::SHAPE, SAW).osc(0, p::UNISON, 3.0).osc(0, p::DETUNE, 12.0)
                .osc(1, p::ON, 1.0).osc(1, p::SHAPE, SQUARE).osc(1, p::PW, 0.35).osc(1, p::OCT, 1.0).osc(1, p::LEVEL, 0.5)
                .v(p::F1_TYPE, LP24).v(p::F1_CUT, 3500.0).v(p::F1_RES, 0.2).v(p::F1_KEY, 0.5)
                .lfo(0, L_SINE, 5.5, "off").m(src::LFO1, dst::PITCH, 0.006)
                .env(0, 5.0, 200.0, 0.8, 150.0)
                .v(p::MONO, 1.0).v(p::GLIDE, 50.0).v(p::GLIDE_LEGATO, 1.0).v(p::GAIN, -12.0);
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
                .v(p::MONO, 1.0).v(p::GLIDE, 40.0).v(p::GLIDE_LEGATO, 1.0).v(p::GAIN, -6.0);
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
                .v(p::GAIN, -8.0);
        }
        _ => unreachable!(),
    }
    s.params.settle();
    s.times();
    true
}
