//! The player of an SFZ file (`Sampler::sfz`, docs/sfz.md): every zone that fits a note plays,
//! round robin by `seq`, random choice by `rand`, release zones on the note's end, loops (the
//! zone's, the file's, sustain loops, none), start offsets, keyswitches, per-zone envelopes, key
//! tracking, velocity tracking, and `group`/`off_by`.
//!
//! Run: cargo test -p music-instruments --test sampler_sfz

mod common;

use common::*;
use engine::Device;
use instruments::sampler::{SfzLoop, SfzTrigger, SfzZone, ZoneEnv};
use instruments::{Later, SampleBuf, Sampler, Zone};
use std::sync::Arc;

const SR: f64 = 48000.0;

fn sfz_zone(sample: Arc<SampleBuf>, root: u8, keys: (u8, u8), s: SfzZone) -> Zone {
    let mut z = Zone::new(sample, root as f32).keys(keys.0, keys.1);
    z.sfz = Some(Box::new(s));
    z
}

/// A zone on key 60 that plays a sine at `tone` Hz for `secs`.
fn tone_zone(tone: f64, secs: f64, s: SfzZone) -> Zone {
    sfz_zone(sine_sample(SR, tone, secs), 60, (60, 60), s)
}

fn player(zones: Vec<Zone>) -> Sampler {
    let mut s = Sampler::sfz();
    s.set_zones(zones);
    s
}

/// The level of `tone` Hz in a stretch of audio (0 when it isn't there).
fn level_of(x: &[f32], tone: f64) -> f64 {
    let n = x.len();
    let (mut re, mut im) = (0.0, 0.0);
    for (i, v) in x.iter().enumerate() {
        let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos();
        let ph = 2.0 * std::f64::consts::PI * tone * i as f64 / SR;
        re += *v as f64 * w * ph.cos();
        im += *v as f64 * w * ph.sin();
    }
    (re * re + im * im).sqrt() * 4.0 / n as f64
}

/// Which of `tones` sounds in a stretch.
fn heard(x: &[f32], tones: &[f64]) -> usize {
    (0..tones.len()).max_by(|a, b| level_of(x, tones[*a]).total_cmp(&level_of(x, tones[*b]))).unwrap()
}

#[test]
fn every_zone_that_fits_a_note_plays() {
    let mut s = player(vec![tone_zone(440.0, 1.0, SfzZone::default()), tone_zone(660.0, 1.0, SfzZone::default()), sfz_zone(sine_sample(SR, 990.0, 1.0), 72, (70, 80), SfzZone::default())]);
    let out = render(&mut s, SR, 256, 24000, &Script::new().on(0, 60, 0.8, 1));
    let part = &out[0][4000..20000];
    assert!(level_of(part, 440.0) > 0.1 && level_of(part, 660.0) > 0.1, "both layers sound");
    assert!(level_of(part, 990.0) < 0.001, "a zone on other keys stays silent");
}

#[test]
fn seq_plays_zones_in_turn_and_starts_over_after_a_reset() {
    let tones = [500.0, 700.0, 900.0];
    let mut s = player(tones.iter().enumerate().map(|(i, t)| tone_zone(*t, 1.0, SfzZone { seq: (3, i as u32 + 1), ..Default::default() })).collect());
    let script = (0..6).fold(Script::new(), |sc, i| sc.on(i * 12000, 60, 0.8, i as u32 + 1).off(i * 12000 + 9000, 60, i as u32 + 1));
    let order = |out: &[Vec<f32>; 2]| -> Vec<usize> { (0..6).map(|i| heard(&out[0][i * 12000 + 1000..i * 12000 + 8000], &tones)).collect() };
    let first = render(&mut s, SR, 256, 72000, &script);
    assert_eq!(order(&first), [0, 1, 2, 0, 1, 2]);
    s.reset();
    assert_eq!(first, render(&mut s, SR, 256, 72000, &script), "the same notes after a reset give the same audio");
}

#[test]
fn rand_picks_one_zone_per_note_the_same_way_after_a_reset() {
    let tones = [500.0, 800.0];
    let mut s = player(vec![tone_zone(500.0, 1.0, SfzZone { rand: (0.0, 0.5), ..Default::default() }), tone_zone(800.0, 1.0, SfzZone { rand: (0.5, 1.0), ..Default::default() })]);
    let notes = 24;
    let script = (0..notes).fold(Script::new(), |sc, i| sc.on(i * 6000, 60, 0.8, i as u32 + 1).off(i * 6000 + 4000, 60, i as u32 + 1));
    let out = render(&mut s, SR, 256, notes * 6000, &script);
    let mut picks = vec![];
    for i in 0..notes {
        let part = &out[0][i * 6000 + 500..i * 6000 + 3500];
        // exactly one of the two plays
        let (a, b) = (level_of(part, tones[0]), level_of(part, tones[1]));
        assert!((a > 0.1) != (b > 0.1), "note {i}: {a} {b}");
        picks.push(heard(part, &tones));
    }
    assert!(picks.contains(&0) && picks.contains(&1), "{picks:?}");
    s.reset();
    assert_eq!(out, render(&mut s, SR, 256, notes * 6000, &script));
}

#[test]
fn a_release_zone_plays_on_the_note_end_quieter_the_longer_the_note() {
    let rel = SfzZone { trigger: SfzTrigger::Release, rt_decay: 6.0, ..Default::default() };
    let mut s = player(vec![tone_zone(440.0, 2.0, SfzZone::default()), tone_zone(880.0, 0.5, rel)]);
    let level_after = |s: &mut Sampler, held: usize| -> (f64, f64) {
        s.reset();
        let out = render(s, SR, 256, held + 12000, &Script::new().on(0, 60, 0.8, 1).off(held, 60, 1));
        (level_of(&out[0][2000..held - 1000], 880.0), level_of(&out[0][held + 1000..held + 9000], 880.0))
    };
    let (during, short) = level_after(&mut s, 12000);
    assert!(during < 0.001, "nothing of it while the note is held: {during}");
    assert!(short > 0.1, "it plays after the note: {short}");
    // held 1 s longer: 6 dB quieter
    let (_, long) = level_after(&mut s, 60000);
    assert!((db(long / short) + 6.0).abs() < 0.5, "{} dB", db(long / short));
}

fn db(a: f64) -> f64 {
    20.0 * a.log10()
}

/// The level of `tone` from `from` to `to` frames into a note on key 60 held for `held` frames.
fn level_over(s: &mut Sampler, held: usize, from: usize, to: usize, tone: f64) -> f64 {
    s.reset();
    let out = render(s, SR, 256, to + 100, &Script::new().on(0, 60, 0.8, 1).off(held, 60, 1));
    level_of(&out[0][from..to], tone)
}

#[test]
fn loops_go_round_by_the_zone_or_the_file_and_stop_by_their_mode() {
    // 0.1 s of sound; a note held for 1 s
    let looped = |mode: Option<SfzLoop>, loop_frames: Option<(usize, usize)>| {
        let mut z = tone_zone(500.0, 0.1, SfzZone { loop_mode: mode, env: ZoneEnv { release_ms: 300.0, ..Default::default() }, ..Default::default() });
        z.loop_frames = loop_frames;
        player(vec![z])
    };
    // whole cycles of 500 Hz: 96 frames each
    let points = Some((960, 3840));
    for (mode, frames, sounds) in [
        (Some(SfzLoop::Continuous), points, true),
        (Some(SfzLoop::Continuous), None, true),
        (Some(SfzLoop::Sustain), points, true),
        (None, points, true),
        (None, None, false),
        (Some(SfzLoop::NoLoop), points, false),
        (Some(SfzLoop::OneShot), points, false),
    ] {
        let mut s = looped(mode, frames);
        let l = level_over(&mut s, 48000, 30000, 40000, 500.0);
        assert_eq!(l > 0.1, sounds, "{mode:?} {frames:?}: {l}");
    }
    // a continuous loop goes on round through the release; a sustain loop plays to the sample's
    // end once the note is let go
    let mut cont = looped(Some(SfzLoop::Continuous), points);
    assert!(level_over(&mut cont, 24000, 24000 + 4800, 24000 + 9600, 500.0) > 0.01);
    let mut sus = looped(Some(SfzLoop::Sustain), points);
    assert!(level_over(&mut sus, 24000, 24000 + 4800, 24000 + 9600, 500.0) < 0.001);
    // the loop the file holds, when the zone has none
    let later = Arc::new(Later::new());
    later.set_file_loop((960, 3840));
    later.set(sine_sample(SR, 500.0, 0.1));
    let mut z = Zone::later(later, 60.0).keys(60, 60);
    z.sfz = Some(Box::new(SfzZone::default()));
    let mut s = player(vec![z]);
    assert!(level_over(&mut s, 48000, 30000, 40000, 500.0) > 0.1);
}

#[test]
fn offset_and_end_choose_the_part_that_plays() {
    // 0.25 s at 440 Hz, then 0.25 s at 660 Hz
    let x: Vec<f32> = (0..24000).map(|i| (2.0 * std::f64::consts::PI * if i < 12000 { 440.0 } else { 660.0 } * i as f64 / SR).sin() as f32 * 0.5).collect();
    let b = Arc::new(SampleBuf::mono(x, SR));
    let mut s = player(vec![sfz_zone(b.clone(), 60, (60, 60), SfzZone { offset: 12000, ..Default::default() })]);
    let out = render(&mut s, SR, 256, 12000, &Script::new().on(0, 60, 0.8, 1));
    assert_eq!(heard(&out[0][1000..10000], &[440.0, 660.0]), 1);
    let mut s = player(vec![sfz_zone(b, 60, (60, 60), SfzZone { end: Some(6000), ..Default::default() })]);
    let out = render(&mut s, SR, 256, 24000, &Script::new().on(0, 60, 0.8, 1));
    assert!(rms(&out[0][7000..12000]) < 1e-4, "it stops at its end");
}

#[test]
fn keyswitches_choose_the_zones_and_make_no_sound() {
    let mut s = player(vec![
        sfz_zone(sine_sample(SR, 440.0, 1.0), 60, (48, 72), SfzZone { sw_last: Some(24), ..Default::default() }),
        sfz_zone(sine_sample(SR, 660.0, 1.0), 60, (48, 72), SfzZone { sw_last: Some(25), ..Default::default() }),
    ]);
    s.set_keyswitch(24, 25, Some(24));
    let script = Script::new().on(0, 60, 0.8, 1).off(9000, 60, 1).on(12000, 25, 0.8, 2).off(12100, 25, 2).on(24000, 60, 0.8, 3).off(33000, 60, 3);
    let out = render(&mut s, SR, 256, 36000, &script);
    assert_eq!(heard(&out[0][1000..8000], &[440.0, 660.0]), 0, "the default switch");
    assert!(rms(&out[0][16000..23000]) < 1e-4, "a keyswitch is silent");
    assert_eq!(heard(&out[0][25000..32000], &[440.0, 660.0]), 1);
    // a reset goes back to the default
    s.reset();
    let out = render(&mut s, SR, 256, 9000, &Script::new().on(0, 60, 0.8, 1));
    assert_eq!(heard(&out[0][1000..8000], &[440.0, 660.0]), 0);
}

#[test]
fn each_zone_has_its_own_envelope_and_attack_and_release_add_to_it() {
    let env = ZoneEnv { delay_ms: 100.0, attack_ms: 100.0, release_ms: 50.0, ..Default::default() };
    let mut s = player(vec![tone_zone(500.0, 2.0, SfzZone { env, ..Default::default() })]);
    let out = render(&mut s, SR, 256, 48000, &Script::new().on(0, 60, 0.8, 1));
    assert!(peak(&out[0][..4700]) < 1e-6, "silent through the delay");
    // half way up the attack, then the full level
    let mid = rms(&out[0][7000..7400]);
    let full = rms(&out[0][20000..24000]);
    assert!(mid > full * 0.3 && mid < full * 0.7, "{mid} {full}");
    // Release (id 2) adds 450 ms to the zone's 50: 500 ms after the note's end it has faded
    s.set_param(2, 450.0);
    s.reset();
    let out = render(&mut s, SR, 256, 48000 + 24000 + 4800, &Script::new().on(0, 60, 0.8, 1).off(24000, 60, 1));
    assert!(rms(&out[0][24000 + 4800..24000 + 5800]) > full * 0.1, "still sounding 100 ms into the release");
    assert!(rms(&out[0][24000 + 24000..24000 + 26000]) < full * 0.01);
}

#[test]
fn keytrack_and_velocity_track() {
    // pitch_keytrack=0: every key plays the root's pitch
    let mut s = player(vec![sfz_zone(sine_sample(SR, 500.0, 1.0), 60, (36, 84), SfzZone { keytrack: 0.0, ..Default::default() })]);
    for key in [40u8, 60, 80] {
        s.reset();
        let out = render(&mut s, SR, 256, 24000, &Script::new().on(0, key, 0.8, 1));
        assert!(cents(measure_freq(&out[0][4000..20000], SR, 500.0), 500.0).abs() < 1.0, "key {key}");
    }
    // amp_veltrack=0: soft and hard notes are as loud; 100: a soft note is quieter
    let loud = |track: f32, vel: f32| {
        let mut s = player(vec![tone_zone(500.0, 1.0, SfzZone { vel_track: track, ..Default::default() })]);
        let out = render(&mut s, SR, 256, 12000, &Script::new().on(0, 60, vel, 1));
        rms(&out[0][2000..10000])
    };
    assert!((loud(0.0, 0.2) / loud(0.0, 1.0) - 1.0).abs() < 1e-3);
    assert!((loud(1.0, 0.5) / loud(1.0, 1.0) - 0.25).abs() < 1e-3);
}

#[test]
fn a_group_stops_the_zones_it_is_off_by() {
    // the open hat (group 2, off_by 1) stops when the closed hat (group 1) plays
    let mut s = player(vec![
        sfz_zone(sine_sample(SR, 500.0, 1.0), 46, (46, 46), SfzZone { group: 2, off_by: Some(1), loop_mode: Some(SfzLoop::OneShot), ..Default::default() }),
        sfz_zone(sine_sample(SR, 800.0, 0.1), 42, (42, 42), SfzZone { group: 1, loop_mode: Some(SfzLoop::OneShot), ..Default::default() }),
    ]);
    let out = render(&mut s, SR, 256, 24000, &Script::new().on(0, 46, 0.8, 1).off(100, 46, 1).on(12000, 42, 0.8, 2).off(12100, 42, 2));
    assert!(level_of(&out[0][1000..11000], 500.0) > 0.1);
    // after the closed hat's 0.1 s
    assert!(level_of(&out[0][18000..23000], 500.0) < 0.001, "the open hat stopped");
}
