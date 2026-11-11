//! The player of an instrument file (`Sampler::instrument`, docs/instrument_files.md): zone
//! choice by key, velocity and round robin, silence outside the zones, one-shots, choke groups,
//! zones whose audio comes later, loops only where a zone has loop points, the short parameter
//! list with set values and automation, and the same output after a reset.
//!
//! Run: cargo test -p music-instruments --test instrument

mod common;

use common::*;
use engine::{Device, Event, ParamLane, ProcessCtx};
use instruments::sampler::{p, CUTOFF_OPEN, INSTRUMENT_PARAMS};
use instruments::{Later, Sampler, Zone};
use std::sync::Arc;

const SR: f64 = 48000.0;

/// A zone that plays a sine at `tone` Hz when its root key is played.
fn zone(tone: f64, root: u8, keys: (u8, u8), vels: (f32, f32), rr: u32) -> Zone {
    Zone::new(sine_sample(SR, tone, 1.0), root as f32).keys(keys.0, keys.1).vels(vels.0, vels.1).rr(rr)
}

fn player(zones: Vec<Zone>) -> Sampler {
    let mut s = Sampler::instrument();
    s.set_zones(zones);
    s
}

/// The frequency a note plays at, read from half a second of it.
fn tone_of(s: &mut Sampler, key: u8, vel: f32, guess: f64) -> f64 {
    s.reset();
    let out = render(s, SR, 256, 24000, &Script::new().on(0, key, vel, 1));
    assert!(rms(&out[0][4000..]) > 0.01, "key {key} at {vel} plays");
    measure_freq(&out[0][4000..], SR, guess)
}

#[test]
fn zones_are_chosen_by_key_and_velocity() {
    // low keys play 220 Hz, high keys 880 Hz soft and 1760 Hz hard, each on its root
    let mut s = player(vec![
        zone(220.0, 48, (36, 59), (0.0, 1.0), 0),
        zone(880.0, 72, (60, 84), (0.0, 0.5), 0),
        zone(1760.0, 72, (60, 84), (0.5001, 1.0), 0),
    ]);
    assert!(cents(tone_of(&mut s, 48, 0.8, 220.0), 220.0).abs() < 1.0);
    assert!(cents(tone_of(&mut s, 72, 0.3, 880.0), 880.0).abs() < 1.0);
    assert!(cents(tone_of(&mut s, 72, 0.9, 1760.0), 1760.0).abs() < 1.0);
    // a key in a zone sounds at its own pitch: 7 keys above the root is 7 semitones up
    let want = 220.0 * 2f64.powf(7.0 / 12.0);
    assert!(cents(tone_of(&mut s, 55, 0.8, want), want).abs() < 1.0);
    // a key no zone covers is silent
    for key in [20u8, 35, 85, 120] {
        s.reset();
        let out = render(&mut s, SR, 256, 12000, &Script::new().on(0, key, 0.8, 1));
        assert_eq!(peak(&out[0]), 0.0, "key {key} is outside the zones");
    }
}

#[test]
fn a_velocity_between_the_layers_plays_the_nearest_layer() {
    let mut s = player(vec![zone(880.0, 72, (60, 84), (0.2, 0.4), 0), zone(1760.0, 72, (60, 84), (0.6, 0.8), 0)]);
    // every velocity as loud, so the softest note can be read
    s.set_param(5, 0.0);
    assert!(cents(tone_of(&mut s, 72, 0.05, 880.0), 880.0).abs() < 1.0);
    assert!(cents(tone_of(&mut s, 72, 0.45, 880.0), 880.0).abs() < 1.0);
    assert!(cents(tone_of(&mut s, 72, 0.55, 1760.0), 1760.0).abs() < 1.0);
    assert!(cents(tone_of(&mut s, 72, 1.0, 1760.0), 1760.0).abs() < 1.0);
}

#[test]
fn round_robin_plays_the_slots_in_turn_and_starts_over_after_a_reset() {
    let tones = [500.0, 700.0, 900.0];
    let mut s = player(tones.iter().enumerate().map(|(i, t)| zone(*t, 60, (60, 60), (0.0, 1.0), 3 - i as u32)).collect());
    // six notes, 0.25 s apart; each is read on its own
    let script = (0..6).fold(Script::new(), |sc, i| sc.on(i * 12000, 60, 0.8, i as u32 + 1).off(i * 12000 + 9000, 60, i as u32 + 1));
    let heard = |out: &[Vec<f32>; 2]| -> Vec<usize> {
        (0..6)
            .map(|i| {
                let part = &out[0][i * 12000 + 2000..i * 12000 + 9000];
                (0..3).min_by(|a, b| cents(measure_freq(part, SR, tones[*a]), tones[*a]).abs().total_cmp(&cents(measure_freq(part, SR, tones[*b]), tones[*b]).abs())).unwrap()
            })
            .collect()
    };
    let first = render(&mut s, SR, 256, 72000, &script);
    // the slots go by their number, lowest first: zones 2, 1, 0
    assert_eq!(heard(&first), [2, 1, 0, 2, 1, 0]);
    s.reset();
    let again = render(&mut s, SR, 256, 72000, &script);
    assert_eq!(first, again, "the same notes after a reset give the same audio");
}

#[test]
fn a_one_shot_plays_to_its_end_and_a_held_zone_stops_with_its_note() {
    let mut hit = zone(440.0, 60, (60, 60), (0.0, 1.0), 0);
    hit.one_shot = true;
    let held = zone(440.0, 62, (62, 62), (0.0, 1.0), 0);
    let mut s = player(vec![hit, held]);
    s.set_param(2, 20.0);
    let short = |key: u8| Script::new().on(0, key, 1.0, 1).off(2400, key, 1);
    let out = render(&mut s, SR, 256, 60000, &short(60));
    assert!(rms(&out[0][30000..46000]) > 0.1, "the hit goes on after its note ends");
    assert_eq!(peak(&out[0][49000..]), 0.0, "the hit ends with its sample");
    s.reset();
    let out = render(&mut s, SR, 256, 60000, &short(62));
    assert!(rms(&out[0][..2400]) > 0.1);
    assert!(peak(&out[0][6000..]) < 1e-4, "the held zone stops after its note");
    // one-shots lengthen the tail the engine renders for
    match s.tail() {
        engine::Tail::Frames(n) => assert!(n >= 48000),
        other => panic!("tail {other:?}"),
    }
}

#[test]
fn a_choke_group_stops_the_voices_of_its_group_only() {
    let mk = |tone: f64, key: u8, choke: u8| {
        let mut z = zone(tone, key, (key, key), (0.0, 1.0), 0);
        z.one_shot = true;
        z.choke = choke;
        z
    };
    // open hat 46 and closed hat 42 share group 1; the kick has none
    let mut s = player(vec![mk(300.0, 36, 0), mk(3000.0, 42, 1), mk(5000.0, 46, 1)]);
    let energy = |x: &[f32], f: f64| {
        let (mut re, mut im) = (0f64, 0f64);
        for (i, v) in x.iter().enumerate() {
            let a = 2.0 * std::f64::consts::PI * f * i as f64 / SR;
            re += *v as f64 * a.cos();
            im += *v as f64 * a.sin();
        }
        (re * re + im * im).sqrt() / x.len() as f64
    };
    // kick and open hat at 0, the closed hat at 0.25 s
    let out = render(&mut s, SR, 256, 40000, &Script::new().on(0, 36, 1.0, 1).on(0, 46, 1.0, 2).on(12000, 42, 1.0, 3));
    let (before, after) = (&out[0][4000..12000], &out[0][16000..24000]);
    assert!(energy(before, 5000.0) > 0.1, "the open hat rings");
    assert!(energy(after, 5000.0) < 1e-3, "the closed hat stopped the open hat: {}", energy(after, 5000.0));
    assert!(energy(after, 3000.0) > 0.1, "the closed hat plays");
    assert!(energy(after, 300.0) > 0.1, "the kick is in no group and goes on");
    // the choke is a short fade, not a click
    assert!(max_step(&out[0][11900..12400]) < 0.9);
}

#[test]
fn a_zone_without_audio_is_silent_and_asks_for_it_then_plays() {
    let later = Arc::new(Later::new());
    let mut s = player(vec![Zone::later(later.clone(), 69.0).keys(60, 80), zone(220.0, 45, (40, 50), (0.0, 1.0), 0)]);
    assert!(!later.ready() && !later.wanted());
    let out = render(&mut s, SR, 256, 12000, &Script::new().on(0, 69, 1.0, 1).on(0, 45, 1.0, 2));
    assert!(later.wanted(), "the note asked for the zone's audio");
    // only the zone that has its audio is heard
    assert!(cents(measure_freq(&out[0][2000..], SR, 220.0), 220.0).abs() < 1.0);
    later.set(sine_sample(SR, 440.0, 1.0));
    assert!(later.ready());
    assert!(cents(tone_of(&mut s, 69, 1.0, 440.0), 440.0).abs() < 1.0);
    // an offline render gives the audio at the note that needs it
    let later = Arc::new(Later::new());
    let mut s = player(vec![Zone::later(later.clone(), 69.0).keys(60, 80)]);
    let give = later.clone();
    s.set_on_miss(Some(Box::new(move |zone| {
        assert_eq!(zone, 0);
        give.set(sine_sample(SR, 440.0, 1.0));
    })));
    assert!(cents(tone_of(&mut s, 69, 1.0, 440.0), 440.0).abs() < 1.0);
}

#[test]
fn only_a_zone_with_loop_points_loops() {
    let mut looped = zone(440.0, 60, (60, 60), (0.0, 1.0), 0);
    // 100 whole periods of 440 Hz at 48 kHz are 10909.09 frames: loop 110 periods = 12000 frames
    looped.loop_frames = Some((12000, 24000));
    let plain = zone(440.0, 62, (62, 62), (0.0, 1.0), 0);
    let mut s = player(vec![looped, plain]);
    let out = render(&mut s, SR, 256, 144000, &Script::new().on(0, 60, 1.0, 1));
    assert!(rms(&out[0][120000..]) > 0.3, "the looped zone holds past the sample's one second");
    s.reset();
    let out = render(&mut s, SR, 256, 144000, &Script::new().on(0, 62, 1.0, 1));
    assert_eq!(peak(&out[0][60000..]), 0.0, "a zone without loop points ends with its sample");
}

#[test]
fn the_parameters_are_the_short_list_and_they_work() {
    let mut s = player(vec![zone(440.0, 69, (0, 127), (0.0, 1.0), 0)]);
    let ps = s.params();
    assert_eq!(ps.iter().map(|q| q.name.as_str()).collect::<Vec<_>>(), ["Volume", "Attack", "Release", "Cutoff", "Tune", "Velocity sensitivity"]);
    assert_eq!(ps.iter().map(|q| q.id).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
    assert_eq!(INSTRUMENT_PARAMS.len(), ps.len());
    let level = |s: &mut Sampler, vel: f32| {
        s.reset();
        let out = render(s, SR, 256, 24000, &Script::new().on(0, 69, vel, 1));
        rms(&out[0][12000..])
    };
    let full = level(&mut s, 1.0);
    // Volume: -6 dB halves the level
    s.set_param(0, -6.0);
    assert!((level(&mut s, 1.0) / full - 0.501).abs() < 0.01);
    assert_eq!(s.param(0), -6.0);
    assert_eq!(s.own(p::GAIN), -6.0);
    s.set_param(0, 0.0);
    // Velocity sensitivity: at 0 a soft note is as loud as a hard one
    assert!(level(&mut s, 0.5) < 0.3 * full);
    s.set_param(5, 0.0);
    assert!((level(&mut s, 0.5) / full - 1.0).abs() < 0.01);
    s.set_param(5, 1.0);
    // Tune: 12 semitones up is an octave
    s.set_param(4, 12.0);
    assert!(cents(tone_of(&mut s, 69, 1.0, 880.0), 880.0).abs() < 1.0);
    s.set_param(4, 0.0);
    // Attack: 200 ms in, a 400 ms attack is still rising
    s.set_param(1, 400.0);
    s.reset();
    let out = render(&mut s, SR, 256, 24000, &Script::new().on(0, 69, 1.0, 1));
    assert!(rms(&out[0][..2400]) < 0.2 * rms(&out[0][21600..]));
    s.set_param(1, 1.0);
    // Release: the note rings on after its end for about the release time
    s.set_param(2, 500.0);
    s.reset();
    let out = render(&mut s, SR, 256, 48000, &Script::new().on(0, 69, 1.0, 1).off(4800, 69, 1));
    assert!(rms(&out[0][9600..14400]) > 0.01 && peak(&out[0][40000..]) < 1e-3);
    // Cutoff: open it changes nothing; at 200 Hz a 440 Hz tone is well down
    assert!(s.param(3) >= CUTOFF_OPEN as f64);
    s.set_param(3, 200.0);
    assert!(level(&mut s, 1.0) < 0.35 * full);
    // a set value on the way (an event) and an automation lane reach the same parameters
    s.set_param(3, 20000.0);
    s.reset();
    let out = render(&mut s, SR, 256, 48000, &Script::new().on(0, 69, 1.0, 1).param(24000, 0, -12.0));
    assert!((rms(&out[0][36000..]) / rms(&out[0][12000..24000]) - 0.251).abs() < 0.01);
    s.reset();
    s.prepare(SR, 512);
    let lane = vec![100.0f32; 512];
    let (mut l, mut r, z) = (vec![0f32; 512], vec![0f32; 512], vec![0f32; 512]);
    let t = transport(SR, 120.0);
    let mut last = 0.0;
    for block in 0..40 {
        let events = if block == 0 { vec![Event::NoteOn { offset: 0, key: 69, velocity: 1.0, channel: 0, id: 1 }] } else { vec![] };
        s.process(ProcessCtx { frames: 512, input: [&z, &z], output: [&mut l, &mut r], sidechain: None, events: &events, automation: &[ParamLane { id: 3, values: &lane }], transport: &t });
        last = rms(&l);
    }
    assert!(last < 0.2 * full, "the Cutoff lane closed the filter: {last} of {full}");
    assert_eq!(s.param(3), 100.0);
}
