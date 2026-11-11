//! Expression in the sampler and the synth: pitch bend by the right amount (channel, MPE), per-note
//! tuning, volume and pan, the mod wheel, aftertouch and brightness as modulation, the sustain
//! pedal, older states with the retired stand-in parameters, and block-size independence.

mod common;

use common::*;
use engine::{cc, Device, Event, Expression};
use instruments::sampler::p as sp;
use instruments::synth::{dst, p, src, Synth};
use instruments::Sampler;

const SR: f64 = 48000.0;
const N: usize = 4000 + (1 << 14);

fn hz(key: f64) -> f64 {
    440.0 * ((key - 69.0) / 12.0).exp2()
}

/// A plain sine synth: no filter, no velocity, fixed start phase.
fn sine() -> Synth {
    let mut s = Synth::new();
    s.set_param(p::F1_TYPE, 0.0);
    s.set_param(p::VEL_AMP, 0.0);
    s.set_param(p::osc(0, p::SHAPE), 0.0);
    s.set_param(p::osc(0, p::RANDOM), 0.0);
    s.set_param(p::GAIN, 0.0);
    s.set_param(p::osc(0, p::LEVEL), 0.5);
    s
}

fn sampler() -> Sampler {
    let mut s = Sampler::with_sample(sine_sample(SR, 440.0, 2.0), 69.0);
    s.set_param(sp::VEL_AMP, 0.0);
    s
}

/// Cents off from `semis` above A4, measured after the glide settles.
fn off_cents(out: &[Vec<f32>; 2], semis: f64) -> f64 {
    let want = hz(69.0 + semis);
    cents(measure_freq(&out[0][4000..], SR, want), want)
}

#[test]
fn pitch_bend_moves_the_pitch_by_the_bend_range() {
    for (range, bend, semis) in [(2.0, 1.0, 2.0), (12.0, -0.5, -6.0), (7.0, 0.25, 1.75), (2.0, -1.0, -2.0)] {
        let script = Script::new().bend(0, 0, bend as f32).on(0, 69, 1.0, 1);
        let mut s = sine();
        s.set_param(p::BEND_RANGE, range);
        let c = off_cents(&render(&mut s, SR, 256, N, &script), semis);
        assert!(c.abs() < 0.5, "synth range {range} bend {bend}: {c} cents");
        let mut x = sampler();
        x.set_param(sp::BEND_RANGE, range);
        let c = off_cents(&render(&mut x, SR, 256, N, &script), semis);
        assert!(c.abs() < 0.5, "sampler range {range} bend {bend}: {c} cents");
    }
}

#[test]
fn a_bend_during_a_note_glides_to_the_new_pitch() {
    // bend after the note started: the pitch moves there within a few ms
    let script = Script::new().on(0, 69, 1.0, 1).bend(1000, 0, 1.0);
    let mut s = sine();
    let out = render(&mut s, SR, 256, N, &script);
    assert!(off_cents(&out, 2.0).abs() < 0.5);
    assert!(max_step(&out[0]) < 0.08, "no jump in the wave: {}", max_step(&out[0]));
}

#[test]
fn bend_on_another_channel_leaves_the_note_alone_and_mpe_uses_both() {
    let mut s = sine();
    let script = Script::new().bend(0, 3, 1.0).on_ch(0, 69, 1.0, 1, 2);
    assert!(off_cents(&render(&mut s, SR, 256, N, &script), 0.0).abs() < 0.5);
    // MPE: master channel 0 at 2 st plus member channel 2 at 48 st
    for mut d in [Box::new(sine()) as Box<dyn Device>, Box::new(sampler())] {
        let (mpe, range) = if d.info().name == "Synth" { (p::MPE, p::MPE_BEND_RANGE) } else { (sp::MPE, sp::MPE_BEND_RANGE) };
        d.set_param(mpe, 1.0);
        d.set_param(range, 24.0);
        let script = Script::new().bend(0, 0, 0.5).bend(0, 2, 0.25).on_ch(0, 69, 1.0, 1, 2);
        let c = off_cents(&render(d.as_mut(), SR, 256, N, &script), 1.0 + 6.0);
        assert!(c.abs() < 0.5, "{} MPE: {c} cents", d.info().name);
    }
}

#[test]
fn note_tuning_moves_only_its_note() {
    for mut d in [Box::new(sine()) as Box<dyn Device>, Box::new(sampler())] {
        let script = Script::new().on(0, 69, 1.0, 1).on(0, 57, 1.0, 2).expr(0, 69, 1, Expression::Tuning, 7.0);
        let out = render(d.as_mut(), SR, 256, N, &script);
        let sp = spectrum(&out[0][4000..], 1 << 14);
        let bin = SR / (1 << 14) as f64;
        let at = |f: f64| sp[(f / bin).round() as usize];
        // note 1 moved from 440 to 659.26 Hz; note 2 stays at 220
        assert!(at(hz(76.0)) > 100.0 * at(440.0), "{}: the tuned note left 440 Hz", d.info().name);
        assert!(at(220.0) > 100.0 * at(hz(64.0)), "{}: the other note stays", d.info().name);
    }
}

#[test]
fn note_volume_and_pan() {
    for mut d in [Box::new(sine()) as Box<dyn Device>, Box::new(sampler())] {
        let base = render(d.as_mut(), SR, 256, N, &Script::new().on(0, 69, 1.0, 1));
        d.reset();
        let half = render(d.as_mut(), SR, 256, N, &Script::new().on(0, 69, 1.0, 1).expr(0, 69, 1, Expression::Volume, 0.5));
        d.reset();
        let ratio = rms(&half[0][4000..]) / rms(&base[0][4000..]);
        assert!((ratio - 0.5).abs() < 0.01, "{}: volume 0.5 gives {ratio}", d.info().name);
        let right = render(d.as_mut(), SR, 256, N, &Script::new().on(0, 69, 1.0, 1).expr(0, 69, 1, Expression::Pan, 1.0));
        assert!(rms(&right[0][4000..]) < 1e-4 && rms(&right[1][4000..]) > 0.1, "{}: pan right", d.info().name);
    }
}

#[test]
fn mod_wheel_aftertouch_and_brightness_drive_the_mod_matrix() {
    // each source routed to pitch: amount 0.25 at full source is 6 semitones
    for (source, ev) in [
        (src::WHEEL, Event::Cc { offset: 0, channel: 0, cc: cc::MOD_WHEEL, value: 1.0 }),
        (src::AFTERTOUCH, Event::ChannelPressure { offset: 0, channel: 0, value: 1.0 }),
        (src::AFTERTOUCH, Event::PolyPressure { offset: 0, key: 69, channel: 0, id: 1, value: 1.0 }),
        (src::BRIGHTNESS, Event::Cc { offset: 0, channel: 0, cc: cc::BRIGHTNESS, value: 1.0 }),
        (src::BRIGHTNESS, Event::NoteExpression { offset: 0, key: 69, channel: 0, id: 1, kind: Expression::Brightness, value: 1.0 }),
        (src::BEND, Event::PitchBend { offset: 0, channel: 0, value: 1.0 }),
    ] {
        let mut s = sine();
        s.set_param(p::BEND_RANGE, 0.0);
        s.set_param(p::mm(0, 0), source as f64);
        s.set_param(p::mm(0, 1), dst::PITCH as f64);
        s.set_param(p::mm(0, 2), 0.25);
        let c = off_cents(&render(&mut s, SR, 256, N, &Script::new().on(0, 69, 1.0, 1).event(0, ev)), 6.0);
        assert!(c.abs() < 0.5, "{ev:?}: {c} cents");
    }
    // the sampler: mod wheel, pressure and brightness move the cutoff, pressure the level
    let dull = |setup: &dyn Fn(&mut Sampler), ev: Option<Event>| {
        let mut x = Sampler::with_sample(saw_sample(SR, 220.0, 2.0), 57.0);
        x.set_param(sp::VEL_AMP, 0.0);
        x.set_param(sp::FILTER, 5.0);
        x.set_param(sp::CUTOFF, 500.0);
        setup(&mut x);
        let mut sc = Script::new().on(0, 57, 1.0, 1);
        if let Some(e) = ev {
            sc = sc.event(0, e);
        }
        rms(&render(&mut x, SR, 256, N, &sc)[0][4000..])
    };
    let closed = dull(&|_| {}, None);
    for (id, ev) in [
        (sp::WHEEL_CUTOFF, Event::Cc { offset: 0, channel: 0, cc: cc::MOD_WHEEL, value: 1.0 }),
        (sp::PRESSURE_CUTOFF, Event::ChannelPressure { offset: 0, channel: 0, value: 1.0 }),
        (sp::BRIGHT_CUTOFF, Event::NoteExpression { offset: 0, key: 57, channel: 0, id: 1, kind: Expression::Brightness, value: 1.0 }),
    ] {
        let open = dull(&|x| x.set_param(id, 48.0), Some(ev));
        assert!(open > closed * 1.5, "{ev:?}: rms {open} vs {closed}");
        // the amount alone does nothing without the controller
        let still = dull(&|x| x.set_param(id, 48.0), None);
        assert_eq!(still, closed, "parameter {id} alone");
    }
    let quiet = dull(&|x| x.set_param(sp::PRESSURE_LEVEL, 1.0), Some(Event::ChannelPressure { offset: 0, channel: 0, value: 0.25 }));
    assert!((quiet / closed - 0.25).abs() < 0.01, "pressure 0.25 to level: {}", quiet / closed);
}

#[test]
fn the_mod_wheel_scales_an_lfo_in_the_two_lfo_x_mod_wheel_sources() {
    // a square LFO to the level, amount 1: the level swings by the wheel's position each way
    for (l, source) in [(0, src::LFO1_WHEEL), (1, src::LFO2_WHEEL)] {
        let swing = |wheel: f32| {
            let mut s = sine();
            s.set_param(p::lfo(l, 0), 4.0);
            s.set_param(p::lfo(l, 1), 5.0);
            s.set_param(p::mm(0, 0), source as f64);
            s.set_param(p::mm(0, 1), dst::AMP as f64);
            s.set_param(p::mm(0, 2), 1.0);
            let script = Script::new().cc(0, 0, cc::MOD_WHEEL, wheel).on(0, 69, 1.0, 1);
            let out = render(&mut s, SR, 256, 4000 + 48000, &script);
            // 25 ms is 11 whole periods of the note
            let levels: Vec<f32> = out[0][4000..].chunks_exact(1200).map(rms).collect();
            let (lo, hi) = levels.iter().fold((f32::MAX, 0f32), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
            hi / lo
        };
        let still = swing(0.0);
        assert!(still < 1.01, "source {source}: the level moves by x{still} with the wheel down");
        let half = swing(0.5);
        assert!((half - 3.0).abs() < 0.15, "source {source}: wheel at half swings the level 0.5 to 1.5, measured x{half}");
        let quarter = swing(0.25);
        assert!((quarter - 1.25 / 0.75).abs() < 0.08, "source {source}: wheel at a quarter swings 0.75 to 1.25, measured x{quarter}");
    }
}

#[test]
fn sustain_pedal_holds_notes_until_it_comes_up() {
    for mut d in [Box::new(sine()) as Box<dyn Device>, Box::new(sampler())] {
        let name = d.info().name;
        let script = Script::new().cc(0, 0, cc::SUSTAIN, 1.0).on(0, 69, 1.0, 1).off(2000, 69, 1).cc(12000, 0, cc::SUSTAIN, 0.0);
        let out = render(d.as_mut(), SR, 256, 24000, &script);
        assert!(rms(&out[0][8000..11000]) > 0.1, "{name}: the pedal holds the note after its off");
        assert!(rms(&out[0][20000..]) < 1e-4, "{name}: the note ends after the pedal comes up");
        // a pedal on another channel doesn't hold it
        d.reset();
        let script = Script::new().cc(0, 5, cc::SUSTAIN, 1.0).on(0, 69, 1.0, 1).off(2000, 69, 1);
        let out = render(d.as_mut(), SR, 256, 24000, &script);
        assert!(rms(&out[0][8000..11000]) < 1e-4, "{name}: another channel's pedal");
        // all notes off ends pedal-held notes too
        d.reset();
        let script = Script::new().cc(0, 0, cc::SUSTAIN, 1.0).on(0, 69, 1.0, 1).off(2000, 69, 1).event(3000, Event::AllNotesOff { offset: 0 });
        let out = render(d.as_mut(), SR, 256, 24000, &script);
        assert!(rms(&out[0][12000..]) < 1e-4, "{name}: all notes off");
    }
}

#[test]
fn older_states_with_the_stand_in_values_still_load() {
    // a state as the previous version saved it: the stand-in "Pitch bend" at 0.5, range 2
    let mut old = Synth::new();
    let mut state = old.save_state();
    let set = |state: &mut Vec<u8>, id: u32, v: f64| {
        let o = 8 + id as usize * 12;
        assert_eq!(u32::from_le_bytes(state[o..o + 4].try_into().unwrap()), id);
        state[o + 4..o + 12].copy_from_slice(&v.to_le_bytes());
    };
    set(&mut state, p::BEND, 0.5);
    set(&mut state, p::F1_TYPE, 0.0);
    set(&mut state, p::VEL_AMP, 0.0);
    set(&mut state, p::osc(0, p::SHAPE), 0.0);
    set(&mut state, p::osc(0, p::RANDOM), 0.0);
    // older states also lack the new ids at the end: cut them off and fix the count
    let n_old = 132u32;
    state.truncate(8 + n_old as usize * 12);
    state[4..8].copy_from_slice(&n_old.to_le_bytes());
    old.load_state(&state).unwrap();
    old.reset();
    let c = off_cents(&render(&mut old, SR, 256, N, &Script::new().on(0, 69, 1.0, 1)), 1.0);
    assert!(c.abs() < 0.5, "the saved bend is the starting bend: {c} cents");
    // and a bend event moves on from there
    old.reset();
    let c = off_cents(&render(&mut old, SR, 256, N, &Script::new().bend(0, 0, -1.0).on(0, 69, 1.0, 1)), -2.0);
    assert!(c.abs() < 0.5, "{c} cents");
    // the stand-ins can't be set any more
    let mut s = Synth::new();
    s.set_param(p::BEND, 1.0);
    assert_eq!(s.param(p::BEND), 0.0);
    // sampler: 39 ids before this version
    let mut x = sampler();
    let mut st = x.save_state();
    let tail = st.split_off(8 + 39 * 12);
    st[4..8].copy_from_slice(&39u32.to_le_bytes());
    set(&mut st, sp::BEND, -0.5);
    // the zone and slice data after the parameters
    let after_params = &tail[(44 + 1 - 39) * 12..];
    st.extend_from_slice(after_params);
    x.load_state(&st).unwrap();
    x.reset();
    let c = off_cents(&render(&mut x, SR, 256, N, &Script::new().on(0, 69, 1.0, 1)), -1.0);
    assert!(c.abs() < 0.5, "sampler: {c} cents");
    assert!(!x.params().iter().any(|i| i.id == sp::BEND));
}

#[test]
fn expression_output_does_not_depend_on_the_block_size() {
    let script = Script::new()
        .cc(0, 0, cc::SUSTAIN, 1.0)
        .on(0, 60, 0.9, 1)
        .on(37, 67, 0.7, 2)
        .bend(500, 0, 0.3)
        .cc(733, 0, cc::MOD_WHEEL, 0.6)
        .event(901, Event::ChannelPressure { offset: 0, channel: 0, value: 0.4 })
        .expr(1200, 67, 2, Expression::Tuning, -1.5)
        .expr(1500, 60, 1, Expression::Volume, 0.7)
        .expr(1700, 60, 1, Expression::Pan, -0.4)
        .off(2000, 60, 1)
        .bend(5000, 0, -0.8)
        .cc(9000, 0, cc::SUSTAIN, 0.0);
    let mk_synth = || {
        let mut s = Synth::preset("Lead").unwrap();
        s.set_param(p::mm(7, 0), src::AFTERTOUCH as f64);
        s.set_param(p::mm(7, 1), dst::F1_CUT as f64);
        s.set_param(p::mm(7, 2), 0.4);
        s
    };
    let a = render(&mut mk_synth(), SR, 256, 20000, &script);
    let b = render(&mut mk_synth(), SR, 37, 20000, &script);
    assert_eq!(a[0], b[0]);
    assert_eq!(a[1], b[1]);
    let mk = || {
        let mut x = Sampler::with_sample(saw_sample(SR, 220.0, 2.0), 57.0);
        x.set_param(sp::FILTER, 5.0);
        x.set_param(sp::WHEEL_CUTOFF, 24.0);
        x.set_param(sp::PRESSURE_LEVEL, 0.5);
        x
    };
    let a = render(&mut mk(), SR, 256, 20000, &script);
    let b = render(&mut mk(), SR, 1, 20000, &script);
    assert_eq!(a[0], b[0]);
}
