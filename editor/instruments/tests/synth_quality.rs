//! Synth sound-quality checks by measurement: aliasing of the oscillators, the wavetable, phase
//! modulation, the ladder, drive and the shaper; per-frame movement of modulated values; and
//! clicks from envelopes and from a change of the processing path mid-note. Each test renders a
//! few short notes and measures the spectrum or the frame-to-frame change.
//!
//! Spectra use the audit programs' measurement (examples/audit_common): a Kaiser window with
//! side lobes under -150 dB, and the strongest component that is not a harmonic of the note, in
//! dB under the fundamental.

#[path = "../examples/audit_common/mod.rs"]
#[allow(dead_code)]
mod audit;

use audit::*;
use engine::{Device, Event};
use instruments::synth::{dst, p, src};
use instruments::Synth;

const SR: f64 = 48000.0;
const N: usize = 1 << 16;
const SKIP: usize = 24000;

/// Oscillator A alone: no filter, level 1, gain 0 dB, fixed start phase, no attack.
fn bare() -> Synth {
    let mut s = Synth::new();
    s.set_param(p::F1_TYPE, 0.0);
    s.set_param(p::GAIN, 0.0);
    s.set_param(p::osc(0, p::LEVEL), 1.0);
    s.set_param(p::osc(0, p::RANDOM), 0.0);
    s.set_param(p::env(0, 0), 0.0);
    s
}

/// Sets oscillator `o`'s fine tune for `hz`; returns the key to play and the exact frequency.
fn tune(s: &mut Synth, o: u32, hz: f64) -> (u8, f64) {
    let k = 69.0 + 12.0 * (hz / 440.0).log2();
    let key = k.floor().clamp(0.0, 127.0);
    let cents = ((k - key) * 100.0).clamp(-100.0, 100.0) as f32;
    s.set_param(p::osc(o, p::FINE), cents as f64);
    (key as u8, 440.0 * ((key + cents as f64 / 100.0 - 69.0) / 12.0).exp2())
}

fn steady(s: &mut Synth, key: u8, n: usize) -> Vec<f32> {
    let (l, _) = render(s, SR, SKIP + n, &[on(0, key, 1)]);
    l[SKIP..].to_vec()
}

/// (strongest inharmonic component anywhere, under 20 kHz), dB under the fundamental.
fn alias(s: &mut Synth, hz: f64) -> (f64, f64) {
    let (key, f0) = tune(s, 0, hz);
    let x = steady(s, key, N);
    let r = harmonic_report(&x, SR, &[f0], 0);
    (db(r.all.amp / r.fund), db(r.b20.amp / r.fund))
}

fn key_hz(key: u8) -> f64 {
    440.0 * ((key as f64 - 69.0) / 12.0).exp2()
}

#[test]
fn jumps_that_land_on_a_frame_stay_band_limited() {
    // A notes are simple fractions of 48 kHz, so with a fixed start phase the saw's and the
    // square's jumps land exactly on frames; a step decided on the wrong side of a frame showed
    // as junk at -40 dB
    for (shape, pw, name) in [(2.0, 0.5, "saw"), (3.0, 0.5, "square"), (3.0, 0.25, "pulse 0.25")] {
        for key in [45u8, 69, 81, 93] {
            let mut s = bare();
            s.set_param(p::osc(0, p::SHAPE), shape);
            s.set_param(p::osc(0, p::PW), pw);
            let x = steady(&mut s, key, N);
            let r = harmonic_report(&x, SR, &[key_hz(key)], 0);
            let any = db(r.all.amp / r.fund);
            println!("{name} key {key}: {any:.1} dB");
            assert!(any < -100.0, "{name} key {key}: {any:.1} dB");
        }
    }
}

#[test]
fn step_residual_stops_short_of_nyquist() {
    // harmonics above Nyquist used to fold back to 19.5..24 kHz at -18..-30 dB
    for (shape, name) in [(2.0, "saw"), (3.0, "square"), (1.0, "triangle")] {
        for hz in [987.77, 4186.01, 8372.02, 12543.85] {
            let mut s = bare();
            s.set_param(p::osc(0, p::SHAPE), shape);
            let (any, b20) = alias(&mut s, hz);
            println!("{name} {hz}: any {any:.1} dB, under 20 kHz {b20:.1} dB");
            assert!(any < -100.0 && b20 < -100.0, "{name} {hz}: any {any:.1}, under 20 kHz {b20:.1}");
        }
    }
}

#[test]
fn wavetable_reads_stay_clean() {
    for (table, pos, name) in [(0.0, 0.4, "Analog saw"), (1.0, 0.0, "Vowel a"), (3.0, 1.0, "FM index 8")] {
        for hz in [55.0, 987.77, 2637.02, 5000.0] {
            let mut s = bare();
            s.set_param(p::osc(0, p::MODE), 1.0);
            s.set_param(p::osc(0, p::TABLE), table);
            s.set_param(p::osc(0, p::POS), pos);
            let (any, b20) = alias(&mut s, hz);
            println!("{name} {hz}: any {any:.1} dB, under 20 kHz {b20:.1} dB");
            assert!(any < -95.0, "{name} {hz}: {any:.1} dB");
        }
    }
}

/// LFO 1 at 46.875 Hz (a period of 1024 frames) to `target`.
fn lfo(s: &mut Synth, target: usize, amount: f64, hz: f64) {
    s.set_param(p::lfo(0, 0), 0.0);
    s.set_param(p::lfo(0, 1), hz);
    s.set_param(p::mm(0, 0), src::LFO1 as f64);
    s.set_param(p::mm(0, 1), target as f64);
    s.set_param(p::mm(0, 2), amount);
}

#[test]
fn wavetable_copy_changes_fade() {
    // a small vibrato across the pitch where the band-limited copy changes: the change used to
    // switch harmonics on and off, -43 dB of splatter
    for (hz, table, pos) in [(2545.4, 0.0, 0.4), (2181.8, 0.0, 0.4), (3000.0, 3.0, 1.0), (2120.0, 3.0, 1.0)] {
        let mut s = bare();
        s.set_param(p::osc(0, p::MODE), 1.0);
        s.set_param(p::osc(0, p::TABLE), table);
        s.set_param(p::osc(0, p::POS), pos);
        lfo(&mut s, dst::PITCH, 0.1 / 24.0, 46.875);
        let (key, f0) = tune(&mut s, 0, hz);
        let x = steady(&mut s, key, 1 << 18);
        let mut l = lattice_report(&x, SR, f0, 1024, &|_| 1e9);
        l.fund = (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt() * std::f64::consts::SQRT_2;
        let b20 = db(l.off_20.amp / l.fund);
        println!("table {table} {hz}: off the note's lines under 20 kHz {b20:.1} dB");
        assert!(b20 < -100.0, "table {table} {hz}: {b20:.1} dB");
    }
}

#[test]
fn phase_modulation_aliases_less() {
    // B (silent, same pitch) phase modulates A; the oscillators run above the sample rate
    let cases = [(0.0, 0.0, 2637.02, 1.0, -95.0), (0.0, 0.0, 2637.02, 0.25, -120.0), (0.0, 2.0, 987.77, 0.25, -110.0), (0.0, 3.0, 987.77, 0.25, -110.0), (1.0, 0.0, 987.77, 1.0, -110.0), (1.0, 0.0, 2637.02, 0.25, -110.0)];
    for (mode, shape, hz, amount, limit) in cases {
        let mut s = bare();
        s.set_param(p::osc(0, p::MODE), mode);
        s.set_param(p::osc(0, p::SHAPE), shape);
        s.set_param(p::osc(0, p::POS), 0.4);
        s.set_param(p::osc(0, p::FM_FROM), 2.0);
        s.set_param(p::osc(0, p::FM), amount);
        s.set_param(p::osc(1, p::ON), 1.0);
        s.set_param(p::osc(1, p::SHAPE), 0.0);
        s.set_param(p::osc(1, p::LEVEL), 0.0);
        s.set_param(p::osc(1, p::RANDOM), 0.0);
        tune(&mut s, 1, hz);
        let (_, b20) = alias(&mut s, hz);
        println!("mode {mode} shape {shape} {hz} FM {amount}: under 20 kHz {b20:.1} dB");
        assert!(b20 < limit, "mode {mode} shape {shape} {hz} FM {amount}: {b20:.1} dB");
    }
}

#[test]
fn ladder_saturation_does_not_fold_back() {
    // the default patch: saw into the 24 dB ladder at 20 kHz, whose loop has a tanh
    for hz in [220.0, 987.77, 4186.01, 5000.0] {
        let mut s = Synth::new();
        s.set_param(p::osc(0, p::RANDOM), 0.0);
        let (any, b20) = alias(&mut s, hz);
        println!("default patch saw {hz}: any {any:.1} dB, under 20 kHz {b20:.1} dB");
        assert!(any < -80.0 && b20 < -110.0, "{hz}: any {any:.1}, under 20 kHz {b20:.1}");
    }
}

#[test]
fn drive_and_shaper_do_not_fold_back() {
    // 12 dB of drive: filter type (0 for none), shaper, signal, Hz, limit under 20 kHz
    let cases = [
        (1.0, 0.0, 0.0, 5000.0, -110.0),
        (1.0, 0.0, 2.0, 987.77, -85.0),
        (5.0, 0.0, 0.0, 5000.0, -120.0),
        (5.0, 0.0, 2.0, 987.77, -100.0),
        (6.0, 0.0, 2.0, 987.77, -80.0),
        (0.0, 1.0, 0.0, 5000.0, -110.0),
        (0.0, 2.0, 0.0, 5000.0, -90.0),
        (0.0, 3.0, 0.0, 5000.0, -95.0),
        (0.0, 4.0, 0.0, 5000.0, -110.0),
    ];
    for (ty, shaper, shape, hz, limit) in cases {
        let mut s = bare();
        s.set_param(p::osc(0, p::SHAPE), shape);
        if ty > 0.0 {
            s.set_param(p::F1_TYPE, ty);
            s.set_param(p::F1_CUT, if ty == 6.0 { 20.0 } else { 20000.0 });
            s.set_param(p::F1_DRIVE, 12.0);
        } else {
            s.set_param(p::SHAPER, shaper);
            s.set_param(p::SHAPER_DRIVE, 12.0);
        }
        let (_, b20) = alias(&mut s, hz);
        println!("filter {ty} shaper {shaper} shape {shape} {hz}: under 20 kHz {b20:.1} dB");
        assert!(b20 < limit, "filter {ty} shaper {shaper} shape {shape} {hz}: {b20:.1} dB");
    }
}

#[test]
fn modulated_values_move_every_frame() {
    // a 3 kHz sine with LFO 1 at 46.875 Hz on a value that used to move once per 16 frames: the
    // steps put sidebands 3 kHz apart at -45..-50 dB
    let cases = [(dst::PAN, 1.0, 0.0), (dst::F1_RES, 0.4, 1.0), (dst::F1_DRIVE, 0.3, 1.0)];
    for (target, amount, filt) in cases {
        let mut s = bare();
        s.set_param(p::osc(0, p::SHAPE), 0.0);
        s.set_param(p::osc(0, p::LEVEL), 0.5);
        s.set_param(p::F1_TYPE, filt);
        s.set_param(p::F1_CUT, 3000.0);
        s.set_param(p::F1_RES, 0.5);
        if target == dst::F1_DRIVE {
            s.set_param(p::F1_DRIVE, 12.0);
        }
        lfo(&mut s, target, amount, 46.875);
        let (key, f0) = tune(&mut s, 0, 3004.6);
        let x = steady(&mut s, key, 1 << 18);
        let mut l = lattice_report(&x, SR, f0, 1024, &|k| if k == 0 { 10.0 } else { 40.0 });
        l.fund = (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt() * std::f64::consts::SQRT_2;
        let (off, far) = (db(l.off_all.amp / l.fund), db(l.far_harm.amp / l.fund));
        println!("target {target}: off the lines {off:.1} dB, far sidebands {far:.1} dB");
        assert!(off < -79.0 && far < -79.0, "target {target}: off {off:.1}, far {far:.1}");
    }
    // pulse width: the edges follow the width every frame
    let mut s = bare();
    s.set_param(p::osc(0, p::SHAPE), 3.0);
    lfo(&mut s, dst::PW, 0.3, 5.859375);
    let (key, f0) = tune(&mut s, 0, 3004.6);
    let x = steady(&mut s, key, 1 << 21);
    let lim = |k: usize| if k == 0 { 10.0 } else { 2.0 * std::f64::consts::PI * k as f64 * 0.3 + 40.0 };
    let mut l = lattice_report(&x, SR, f0, 8192, &lim);
    l.fund = 4.0 / std::f64::consts::PI;
    let far = db(l.far_harm.amp / l.fund);
    println!("pulse width +-0.3: far sidebands {far:.1} dB");
    assert!(far < -100.0, "pulse width: {far:.1} dB");
}

/// Largest frame-to-frame change in `x[a..b]`.
fn step(x: &[f32], a: usize, b: usize) -> f32 {
    (a..b).map(|i| (x[i + 1] - x[i]).abs()).fold(0.0, f32::max)
}

#[test]
fn zero_attack_and_release_take_a_millisecond() {
    // a sine started and stopped at its peak
    let run = |a: f64, r: f64| {
        let mut s = bare();
        s.set_param(p::osc(0, p::SHAPE), 0.0);
        s.set_param(p::osc(0, p::PHASE), 0.25);
        s.set_param(p::env(0, 0), a);
        s.set_param(p::env(0, 3), r);
        render(&mut s, SR, 48000, &[on(1000, 33, 1), off(30011, 33, 1)]).0
    };
    let (zero, one) = (run(0.0, 0.0), run(1.0, 1.0));
    assert_eq!(zero, one, "0 ms plays as 1 ms");
    let natural = step(&zero, 10000, 20000);
    let (on_step, off_step) = (step(&zero, 900, 2000) / natural, step(&zero, 30000, 47000) / natural);
    println!("attack 0: note on x{on_step:.1}, release 0: note off x{off_step:.1} of the tone's own change");
    // a jump to full level was x40 and down to 0 x73
    assert!(on_step < 3.0 && off_step < 15.0, "on x{on_step:.1}, off x{off_step:.1}");
}

#[test]
fn a_note_through_the_ladder_starts_smoothly() {
    // the path above the rate takes the oscillators' first frames too, so the sound and the
    // attack start together
    let mut s = Synth::new();
    s.set_param(p::osc(0, p::SHAPE), 0.0);
    s.set_param(p::GAIN, 0.0);
    let (l, _) = render(&mut s, SR, 48000, &[on(0, 43, 1)]);
    let ratio = step(&l, 0, 480) / step(&l, 20000, 40000);
    println!("ladder, attack 1 ms: largest change at the start x{ratio:.2} of the tone's own");
    assert!(ratio < 2.5, "x{ratio:.2}");
}

#[test]
fn drive_coming_in_mid_note_does_not_click() {
    // drive from 0 to 6 dB and back on a state variable filter: the path changes to the one
    // above the rate while the note sounds, and stays there
    for (key, cut) in [(43u8, 300.0), (43, 5000.0), (83, 2000.0)] {
        let mut s = Synth::new();
        s.set_param(p::osc(0, p::SHAPE), 0.0);
        s.set_param(p::osc(0, p::RANDOM), 0.0);
        s.set_param(p::GAIN, 0.0);
        s.set_param(p::F1_TYPE, 1.0);
        s.set_param(p::F1_CUT, cut);
        let ev = vec![on(0, key, 1), (24000, Event::Param { offset: 0, id: p::F1_DRIVE, value: 6.0 }), (48000, Event::Param { offset: 0, id: p::F1_DRIVE, value: 0.0 })];
        let (l, _) = render(&mut s, SR, 72000, &ev);
        let d2 = |a: usize, b: usize| (a..b).map(|i| (l[i + 1] - 2.0 * l[i] + l[i - 1]).abs()).fold(0f32, f32::max);
        let natural = d2(10000, 20000);
        let on_x = d2(23500, 24600) / natural;
        println!("key {key} cutoff {cut}: drive on x{on_x:.2} of the tone's own second difference");
        assert!(on_x < 3.0, "key {key} cutoff {cut}: x{on_x:.2}");
    }
}

#[test]
fn a_stolen_low_note_fades_over_a_cycle() {
    // one voice: a 98 Hz sine is stolen at a peak by a 24.5 Hz one. A 4 ms fade cut the 98 Hz
    // wave down within half a swing (x2.8 of the tone's own change); the fade now lasts a cycle
    let mk = || {
        let mut s = bare();
        s.set_param(p::osc(0, p::SHAPE), 0.0);
        s.set_param(p::env(0, 0), 1.0);
        s.set_param(p::VOICES, 1.0);
        s
    };
    let (held, _) = render(&mut mk(), SR, 48000, &[on(0, 43, 1)]);
    let natural = step(&held, 20000, 40000);
    let pk = (24000..24600).max_by(|a, b| held[*a].abs().total_cmp(&held[*b].abs())).unwrap();
    let (l, _) = render(&mut mk(), SR, 48000, &[on(0, 43, 1), on(pk, 19, 2)]);
    let ratio = (pk - 4..pk + 2000).map(|i| (l[i + 1] - l[i]).abs()).fold(0f32, f32::max) / natural;
    println!("steal at a peak: largest change x{ratio:.2} of the tone's own");
    assert!(ratio < 2.0, "x{ratio:.2}");
}
