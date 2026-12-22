//! Drum sampler tests: placement, tune, decay, choke groups, gain and pan, reverse, voice limit,
//! real one-shots, state and block-size independence.

mod common;

use common::*;
use engine::Device;
use instruments::drums::{p, MAX_VOICES};
use instruments::{Drums, SampleBuf};
use std::sync::Arc;

const SR: f64 = 48000.0;

fn sine(hz: f64, secs: f64) -> Arc<SampleBuf> {
    sine_sample(SR, hz, secs)
}

fn first_sound(x: &[f32]) -> usize {
    x.iter().position(|v| v.abs() > 1e-6).unwrap()
}

#[test]
fn hits_land_on_the_frame_and_follow_the_tune() {
    let mut d = Drums::new();
    // a sine that starts with a non-zero sample, so the first frame shows
    let x: Vec<f32> = (0..24000).map(|i| (0.3 + 2.0 * std::f64::consts::PI * 1000.0 * i as f64 / SR).sin() as f32 * 0.5).collect();
    d.set_pad(0, Some(Arc::new(SampleBuf::mono(x, SR))));
    d.set_pad(3, Some(sine(1000.0, 1.0)));
    d.set_param(p::pad(3, p::TUNE), 12.0);
    let out = render(&mut d, SR, 256, 30000, &Script::new().on(1000, 36, 1.0, 1).on(5000, 39, 1.0, 2).off(1100, 36, 1));
    assert_eq!(first_sound(&out[0]), 1000);
    // the note off did nothing: the hit plays out
    assert!(rms(&out[0][4000..4900]) > 0.3);
    // pad 4 an octave up, in a stretch where only it sounds
    let f = measure_freq(&out[0][26000..30000], SR, 2000.0);
    assert!(cents(f, 2000.0).abs() < 1.0, "{f}");
    // a sample at another rate plays at its pitch
    let mut e = Drums::new();
    e.set_pad(0, Some(sine_sample(44100.0, 1000.0, 1.0)));
    let out = render(&mut e, SR, 256, 20000, &Script::new().on(0, 36, 1.0, 1));
    assert!(cents(measure_freq(&out[0][2000..18000], SR, 1000.0), 1000.0).abs() < 1.0);
}

#[test]
fn decay_reaches_minus_60_db_on_time() {
    let mut d = Drums::new();
    d.set_pad(0, Some(sine(500.0, 2.0)));
    d.set_param(p::pad(0, p::DECAY), 100.0);
    let out = render(&mut d, SR, 256, 20000, &Script::new().on(0, 36, 1.0, 1));
    let a0 = peak(&out[0][0..480]);
    let a100 = peak(&out[0][4800 - 96..4800]);
    let db = 20.0 * (a100 / a0).log10();
    println!("drum decay 100 ms: {db:.1} dB at 100 ms");
    assert!((db + 60.0).abs() < 1.5, "{db}");
    assert!(peak(&out[0][4800 + 200..]) == 0.0, "still sounding after the decay");
    assert!(max_step(&out[0][4000..]) < max_step(&out[0][..480]));
}

#[test]
fn choke_group_cuts_without_a_click() {
    // pad 1 open hat (long sine), pad 2 closed hat, both group 1
    let open = sine(3000.0, 2.0);
    let closed = sine(5000.0, 0.2);
    let mut d = Drums::new();
    d.set_pad(0, Some(open.clone()));
    d.set_pad(1, Some(closed.clone()));
    d.set_param(p::pad(0, p::CHOKE), 1.0);
    d.set_param(p::pad(1, p::CHOKE), 1.0);
    let out = render(&mut d, SR, 256, 20000, &Script::new().on(0, 36, 1.0, 1).on(4800, 37, 1.0, 2));
    let mut only = Drums::new();
    only.set_pad(1, Some(closed));
    let c = render(&mut only, SR, 256, 20000, &Script::new().on(4800, 37, 1.0, 2));
    let fade = (0.004 * SR) as usize;
    let left: f32 = out[0][4800 + fade + 1..].iter().zip(&c[0][4800 + fade + 1..]).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(left < 1e-6, "open hat still sounds after the choke: {left}");
    // the open hat's own steps (3 kHz sine) plus the closed hat's start, no extra jump
    let open_step = max_step(&out[0][100..4700]);
    let around = max_step(&out[0][4790..4800 + fade + 10]);
    let closed_step = max_step(&c[0][4790..4800 + fade + 10]);
    println!("choke: max step {around:.4} around the cut (open alone {open_step:.4}, closed alone {closed_step:.4})");
    assert!(around <= open_step + closed_step);
    // without a group the two overlap
    let mut free = Drums::new();
    free.set_pad(0, Some(open));
    free.set_pad(1, Some(sine(5000.0, 0.2)));
    let o = render(&mut free, SR, 256, 20000, &Script::new().on(0, 36, 1.0, 1).on(4800, 37, 1.0, 2));
    assert!(rms(&o[0][12000..14000]) > 0.3);
}

#[test]
fn a_pad_in_a_group_chokes_itself() {
    let mut d = Drums::new();
    d.set_pad(0, Some(sine(1000.0, 2.0)));
    d.set_param(p::pad(0, p::CHOKE), 3.0);
    let out = render(&mut d, SR, 256, 20000, &Script::new().on(0, 36, 1.0, 1).on(4800, 36, 1.0, 2));
    // one voice after the fade: the level is that of a single hit
    assert!((rms(&out[0][10000..12000]) - rms(&out[0][1000..3000])).abs() < 0.01);
    let mut e = Drums::new();
    e.set_pad(0, Some(sine(1000.0, 2.0)));
    let two = render(&mut e, SR, 256, 20000, &Script::new().on(0, 36, 1.0, 1).on(4800, 36, 1.0, 2));
    assert!(rms(&two[0][10000..12000]) > 1.2 * rms(&two[0][1000..3000]), "no group: the hits overlap");
}

#[test]
fn gain_pan_velocity_and_reverse() {
    let s = sine(700.0, 0.5);
    let mut d = Drums::new();
    d.set_pad(0, Some(s.clone()));
    d.set_param(p::pad(0, p::GAIN), -6.0206);
    d.set_param(p::pad(0, p::PAN), -1.0);
    d.set_param(p::VEL_AMP, 0.0);
    let out = render(&mut d, SR, 256, 24000, &Script::new().on(0, 36, 0.3, 1));
    // full left at -6 dB: amplitude 0.5 * 0.5 * sqrt 2 on the left, nothing on the right
    assert!((peak(&out[0]) - 0.25 * std::f32::consts::SQRT_2).abs() < 0.005, "{}", peak(&out[0]));
    assert!(peak(&out[1]) < 1e-6);
    // velocity at full sensitivity: level by velocity squared
    let mut v = Drums::new();
    v.set_pad(0, Some(s.clone()));
    v.set_param(p::VEL_AMP, 1.0);
    let o = render(&mut v, SR, 256, 24000, &Script::new().on(0, 36, 0.5, 1));
    assert!((peak(&o[0]) - 0.5 * 0.25).abs() < 0.003);
    // reverse at the recorded pitch gives the sample back to front
    let mut r = Drums::new();
    r.set_pad(0, Some(s.clone()));
    r.set_param(p::pad(0, p::REVERSE), 1.0);
    let o = render(&mut r, SR, 256, 24000, &Script::new().on(0, 36, 1.0, 1));
    let src = s.data(0);
    let vg = 0.2 + 0.8 * 1.0;
    for k in 0..src.len() {
        assert!((o[0][k] - src[src.len() - 1 - k] * vg).abs() < 1e-5, "frame {k}");
    }
    // base key moves the pads
    let mut b = Drums::new();
    b.set_pad(2, Some(s));
    b.set_param(p::BASE_KEY, 60.0);
    let o = render(&mut b, SR, 256, 4800, &Script::new().on(0, 38, 1.0, 1).on(0, 62, 1.0, 2));
    assert!(rms(&o[0]) > 0.2 && rms(&o[0]) < 0.45, "only key 62 plays");
}

#[test]
fn voice_limit_fades_the_oldest() {
    let mut d = Drums::new();
    d.set_pad(0, Some(sine(200.0, 3.0)));
    d.set_param(p::pad(0, p::GAIN), -40.0);
    let mut sc = Script::new();
    for k in 0..(MAX_VOICES + 20) {
        sc = sc.on(k * 480, 36, 1.0, k as u32);
    }
    let out = render(&mut d, SR, 256, (MAX_VOICES + 30) * 480, &sc);
    assert!(out[0].iter().all(|v| v.is_finite()));
    // each hit adds one step at most; a cut voice would add a jump of its whole level
    let one = 0.5 * 0.01 * std::f32::consts::SQRT_2;
    let step = max_step(&out[0]);
    assert!(step < 0.2 * one * 64.0, "step {step}");
}

#[test]
fn real_kit_plays_a_pattern() {
    let Some(libs) = libs() else { return };
    let dir = libs.join(r"edmprod\edm_starter\1. Samples\1. Drums");
    let mut d = Drums::new();
    for (i, name) in ["Kick 1.wav", "Clap 1.wav", "Hat 1.wav"].iter().enumerate() {
        let s = SampleBuf::read_wav(&dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e} (needs the sample library)"));
        d.set_pad(i, Some(Arc::new(s)));
    }
    d.set_param(p::pad(2, p::CHOKE), 1.0);
    let beat = 24000;
    let mut sc = Script::new();
    for b in 0..8 {
        sc = sc.on(b * beat, 36, 1.0, b as u32 * 3);
        if b % 2 == 1 {
            sc = sc.on(b * beat, 37, 0.9, b as u32 * 3 + 1);
        }
        sc = sc.on(b * beat + beat / 2, 38, 0.6, b as u32 * 3 + 2);
    }
    let out = render(&mut d, SR, 256, 8 * beat + 48000, &sc);
    assert!(out.iter().flatten().all(|v| v.is_finite() && !v.is_subnormal()));
    let pk = peak(&out[0]);
    assert!(pk > 0.1 && pk < 4.0, "{pk}");
    assert!(first_sound(&out[0]) < 50);
}

#[test]
fn state_and_block_sizes() {
    let make = || {
        let mut d = Drums::new();
        d.set_pad(0, Some(sine(300.0, 0.5)));
        d.set_pad(5, Some(sine(900.0, 0.5)));
        d.set_param(p::pad(5, p::TUNE), -5.0);
        d.set_param(p::pad(0, p::DECAY), 150.0);
        d.set_param(p::pad(5, p::CHOKE), 2.0);
        d
    };
    let sc = Script::new().on(0, 36, 1.0, 1).on(3000, 41, 0.7, 2).param(5000, p::pad(0, p::GAIN), -12.0).on(9000, 41, 1.0, 3).on(9001, 36, 0.5, 4);
    let a = render(&mut make(), SR, 256, 30000, &sc);
    for block in [1usize, 17, 1000] {
        let b = render(&mut make(), SR, block, 30000, &sc);
        assert_eq!(a[0], b[0], "block {block}");
    }
    let x = make();
    let state = x.save_state();
    let mut y = Drums::new();
    y.load_state(&state).unwrap();
    for i in 0..x.params().len() as u32 {
        assert_eq!(x.param(i), y.param(i));
    }
    assert!(y.load_state(&state[..10]).is_err());
    assert_eq!(x.param_id("Pad 6 choke group"), Some(p::pad(5, p::CHOKE)));
}
