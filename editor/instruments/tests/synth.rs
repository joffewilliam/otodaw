//! Synth tests: pitch, aliasing, envelope timing, stealing, glide, FM depth, tempo-synced LFOs,
//! presets, state, block-size independence, NaN and denormals.

mod common;

use common::*;
use engine::{Device, Event, ProcessCtx};
use instruments::synth::LATENCY;
use instruments::synth::{dst, p, presets, src, Synth};

const SR: f64 = 48000.0;

/// A plain single-oscillator synth: no filter, no velocity, fixed start phase.
fn plain(shape: f64) -> Synth {
    let mut s = Synth::new();
    s.set_param(p::F1_TYPE, 0.0);
    s.set_param(p::VEL_AMP, 0.0);
    s.set_param(p::osc(0, p::SHAPE), shape);
    s.set_param(p::osc(0, p::RANDOM), 0.0);
    s.set_param(p::GAIN, 0.0);
    s.set_param(p::osc(0, p::LEVEL), 0.5);
    s
}

fn hz(key: f64) -> f64 {
    440.0 * ((key - 69.0) / 12.0).exp2()
}

#[test]
fn pitch_is_within_a_cent() {
    let mut worst = 0f64;
    for (name, mode, shape, pos) in [("sine", 0.0, 0.0, 0.0), ("triangle", 0.0, 1.0, 0.0), ("saw", 0.0, 2.0, 0.0), ("square", 0.0, 3.0, 0.0), ("wavetable saw", 1.0, 0.0, 0.4), ("wavetable vowel", 1.0, 0.0, 0.0)] {
        let mut w = 0f64;
        for key in (24..=108).step_by(7) {
            let mut s = plain(shape);
            s.set_param(p::osc(0, p::MODE), mode);
            s.set_param(p::osc(0, p::POS), pos);
            if name == "wavetable vowel" {
                s.set_param(p::osc(0, p::TABLE), 1.0);
            }
            let out = render(&mut s, SR, 256, 4000 + (1 << 14), &Script::new().on(0, key, 1.0, 1));
            let f = measure_freq(&out[0][4000..], SR, hz(key as f64));
            w = w.max(cents(f, hz(key as f64)).abs());
        }
        println!("{name:<16} worst {w:.4} cents over keys 24..108");
        assert!(w < 1.0, "{name}: {w} cents");
        worst = worst.max(w);
    }
    println!("synth pitch worst {worst:.4} cents");
}

#[test]
fn tune_and_octave_move_the_pitch() {
    for (param, value, semis) in [(p::TUNE, 3.0, 3.0), (p::osc(0, p::OCT), -1.0, -12.0)] {
        let mut s = plain(0.0);
        s.set_param(param, value);
        let out = render(&mut s, SR, 256, 4000 + (1 << 14), &Script::new().on(0, 69, 1.0, 1));
        let want = hz(69.0 + semis);
        let c = cents(measure_freq(&out[0][4000..], SR, want), want);
        assert!(c.abs() < 1.0, "param {param} = {value}: {c} cents");
    }
}

/// Energy away from the harmonics of f0, in dB under the harmonic energy: (below 20 kHz, whole band).
fn alias_db(x: &[f32], f0: f64) -> (f64, f64) {
    let n = 1 << 16;
    let sp = spectrum(x, n);
    let bin = SR / n as f64;
    let (mut harm, mut junk, mut audible) = (0f64, 0f64, 0f64);
    for (k, &e) in sp.iter().enumerate().skip(4) {
        let f = k as f64 * bin;
        let h = (f / f0).round();
        if h >= 1.0 && (f - h * f0).abs() <= 6.0 * bin {
            harm += e;
        } else {
            junk += e;
            if f < 20000.0 {
                audible += e;
            }
        }
    }
    (10.0 * (audible / harm).log10(), 10.0 * (junk / harm).log10())
}

/// A plain saw from a phase counter, for comparison.
fn naive_saw(f0: f64, n: usize) -> Vec<f32> {
    let mut ph = 0.0f64;
    (0..n)
        .map(|_| {
            ph = (ph + f0 / SR).fract();
            (2.0 * ph - 1.0) as f32 * 0.5
        })
        .collect()
}

#[test]
fn high_saw_aliasing() {
    // stepped notes from C7 to E9 (2.1 to 10.5 kHz) at 48 kHz, 37 cents off the keys
    println!("saw aliasing at 48 kHz, energy away from harmonics (dB under the harmonics)");
    println!("  note Hz     classic <20k  classic all  wavetable <20k  naive <20k");
    for key in [96u8, 100, 104, 108, 112, 116, 120, 124] {
        let f0 = hz(key as f64 + 0.37);
        let mut s = plain(2.0);
        s.set_param(p::osc(0, p::FINE), 37.0);
        let out = render(&mut s, SR, 256, 4000 + (1 << 16), &Script::new().on(0, key, 1.0, 1));
        let (a, all) = alias_db(&out[0][4000..], f0);
        let mut w = plain(0.0);
        w.set_param(p::osc(0, p::MODE), 1.0);
        w.set_param(p::osc(0, p::POS), 0.4);
        w.set_param(p::osc(0, p::FINE), 37.0);
        let wo = render(&mut w, SR, 256, 4000 + (1 << 16), &Script::new().on(0, key, 1.0, 1));
        let (wa, _) = alias_db(&wo[0][4000..], f0);
        let (na, _) = alias_db(&naive_saw(f0, 1 << 16), f0);
        println!("  {f0:<10.0} {a:<13.1} {all:<12.1} {wa:<15.1} {na:.1}");
        assert!(a < -60.0, "classic saw at {f0:.0} Hz: {a:.1} dB audible aliasing");
        assert!(wa < -70.0, "wavetable saw at {f0:.0} Hz: {wa:.1} dB audible aliasing");
        assert!(a < na - 25.0);
    }
}

#[test]
fn saw_sweep_aliasing() {
    // a 3 s glide from C6 (1 kHz) to G9 (12.5 kHz): aliases that fold under the fundamental are
    // all junk, so the energy below 0.7 f0 measures the aliasing as the note moves
    let mut s = plain(2.0);
    s.set_param(p::MONO, 1.0);
    s.set_param(p::GLIDE, 3000.0);
    let start = 4800;
    let out = render(&mut s, SR, 256, start + 3 * 48000, &Script::new().on(0, 84, 1.0, 1).on(start, 127, 1.0, 2));
    let x = &out[0];
    let n = 4096;
    let mut worst = -200f64;
    let mut f = start + LATENCY + 2048;
    while f + n < x.len() {
        let mid = f + n / 2 - start - LATENCY;
        let key = 84.0 + 43.0 * (mid as f64 / (3.0 * SR)).min(1.0);
        let f0 = hz(key);
        let sp = spectrum(&x[f..f + n], n);
        let bin = SR / n as f64;
        // the glide moves f0 by up to a semitone over a window; stay well under it
        let lo = (0.7 * f0 * 2f64.powf(-1.0 / 12.0) / bin) as usize;
        let below: f64 = sp[4..lo].iter().sum();
        let total: f64 = sp[4..].iter().sum();
        worst = worst.max(10.0 * (below / total).log10());
        f += n;
    }
    println!("saw glide 1 to 12.5 kHz: worst energy under the fundamental {worst:.1} dB");
    assert!(worst < -60.0, "{worst:.1} dB");
}

/// Render with and without an envelope and divide, giving the envelope itself.
fn envelope(times: (f64, f64, f64, f64), on: usize, off: usize, frames: usize) -> Vec<f64> {
    let mut a = plain(0.0);
    for (k, v) in [times.0, times.1, times.2, times.3].into_iter().enumerate() {
        a.set_param(p::env(0, k as u32), v);
    }
    let x = render(&mut a, SR, 256, frames, &Script::new().on(on, 69, 1.0, 1).off(off, 69, 1));
    let mut b = plain(0.0);
    for (k, v) in [0.0, 0.0, 1.0, 0.0].into_iter().enumerate() {
        b.set_param(p::env(0, k as u32), v);
    }
    let y = render(&mut b, SR, 256, frames, &Script::new().on(on, 69, 1.0, 1));
    x[0].iter().zip(&y[0]).map(|(u, v)| if v.abs() > 0.2 { (*u / *v) as f64 } else { f64::NAN }).collect()
}

#[test]
fn envelope_timing_is_exact() {
    // 10 ms attack, 20 ms decay to 0.5, 30 ms release at 48 kHz: 480, 960 and 1440 frames
    let (on, off) = (1000, 6000);
    let e = envelope((10.0, 20.0, 0.5, 30.0), on, off, 9000);
    let t0 = on + LATENCY;
    let near = |i: usize| -> f64 {
        // the nearest frame where the division is defined
        (0..40).flat_map(|d| [i + d, i.saturating_sub(d)]).map(|k| e[k]).find(|v| v.is_finite()).unwrap()
    };
    // attack: linear, half way at 240 frames, full at 480
    assert!((near(t0 + 240) - 0.5).abs() < 0.03, "attack half {}", near(t0 + 240));
    let peak_at = (t0..t0 + 700).filter(|&k| e[k].is_finite()).max_by(|&a, &b| e[a].partial_cmp(&e[b]).unwrap()).unwrap();
    assert!((peak_at as i64 - (t0 + 480) as i64).abs() <= 20, "attack ends at {}", peak_at - t0);
    // decay reaches the sustain level at 480 + 960
    let s_at = t0 + 480 + 960;
    assert!((near(s_at + 30) - 0.5).abs() < 0.005, "sustain {}", near(s_at + 30));
    // the decay is exponential (aimed just past the sustain level, so it lands on time): still
    // above the level shortly before, and half way down at about a ninth of the time
    assert!(near(s_at - 200) > 0.5008, "decay arrives early: {}", near(s_at - 200));
    assert!((near(t0 + 480 + 107) - 0.75).abs() < 0.03, "decay shape {}", near(t0 + 480 + 107));
    // release: from 0.5 at the note off (plus latency) to silence 1440 frames later
    let r0 = off + LATENCY;
    assert!((near(r0) - 0.5).abs() < 0.01);
    assert!(near(r0 + 1200) > 0.0005, "release ends early: {}", near(r0 + 1200));
    let end = (r0..9000).find(|&k| e[k].is_finite() && e[k].abs() < 1e-6).unwrap();
    assert!(end <= r0 + 1440 + 40, "release ends at {} frames", end - r0);
    println!("envelope: peak at {} frames (want 480), silent {} frames after the note off (want 1440)", peak_at - t0, end - r0);
}

#[test]
fn stealing_does_not_click() {
    // two voices of sine, a third note steals the oldest
    let script = Script::new().on(0, 60, 1.0, 1).on(4800, 64, 1.0, 2).on(9600, 67, 1.0, 3);
    let mut s = plain(0.0);
    s.set_param(p::VOICES, 2.0);
    let stolen = render(&mut s, SR, 256, 14400, &script);
    let mut c = plain(0.0);
    c.set_param(p::VOICES, 3.0);
    let clean = render(&mut c, SR, 256, 14400, &script);
    let a = max_step(&stolen[0][9000..]);
    let b = max_step(&clean[0][9000..]);
    println!("stealing: max step {a:.4} (three free voices {b:.4})");
    assert!(a <= b * 1.05, "steal step {a} vs clean {b}");
    // and the stolen voice is gone after the fade
    let tail = render(&mut plain(0.0), SR, 256, 14400, &Script::new().on(4800, 64, 1.0, 2).on(9600, 67, 1.0, 3));
    let late: f32 = stolen[0][11000..].iter().zip(&tail[0][11000..]).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
    assert!(late < 1e-4, "stolen voice still sounds: {late}");
}

#[test]
fn mono_legato_glides() {
    let mut s = plain(0.0);
    s.set_param(p::MONO, 1.0);
    s.set_param(p::GLIDE, 200.0);
    s.set_param(p::GLIDE_LEGATO, 1.0);
    // 60 held, 72 joins at 1 s: glide 200 ms up; 72 released at 2 s: glide back to 60
    let out = render(&mut s, SR, 256, 3 * 48000, &Script::new().on(0, 60, 1.0, 1).on(48000, 72, 1.0, 2).off(96000, 72, 2));
    let w = 4096;
    let at = |f: usize, key: f64| cents(measure_freq(&out[0][f..f + w], SR, hz(key)), hz(key));
    assert!(at(40000, 60.0).abs() < 1.0);
    assert!(at(48000 + LATENCY + 9600 + 2000, 72.0).abs() < 1.0, "after the glide up");
    assert!(at(96000 + LATENCY + 9600 + 2000, 60.0).abs() < 1.0, "back to the held note");
    // half way through the glide up, about 66
    let mid = measure_freq(&out[0][48000 + LATENCY + 4800 - 512..48000 + LATENCY + 4800 + 512], SR, hz(66.0));
    let st = 12.0 * (mid / hz(60.0)).log2();
    assert!((st - 6.0).abs() < 0.8, "mid glide at {st:.2} semitones");
    // legato: one voice the whole time, no restart (no gap in level)
    let lvl = |a: usize| rms(&out[0][a..a + 960]);
    assert!(lvl(48000 + LATENCY) > 0.9 * lvl(40000));
}

#[test]
fn fm_depth_matches_phase_modulation() {
    // carrier sine at f, modulator sine at 2f (level 0) with FM amount 0.1: index 2 pi * 2 * 0.1
    let f = 100.0;
    let key = 69.0 + 12.0 * (f / 440.0f64).log2();
    let mut s = plain(0.0);
    s.set_param(p::TUNE, key - 43.0);
    s.set_param(p::osc(1, p::ON), 1.0);
    s.set_param(p::osc(1, p::SHAPE), 0.0);
    s.set_param(p::osc(1, p::OCT), 1.0);
    s.set_param(p::osc(1, p::LEVEL), 0.0);
    s.set_param(p::osc(1, p::RANDOM), 0.0);
    s.set_param(p::osc(0, p::FM_FROM), 2.0);
    s.set_param(p::osc(0, p::FM), 0.1);
    let n = 1 << 16;
    let out = render(&mut s, SR, 256, 4000 + n, &Script::new().on(0, 43, 1.0, 1));
    // the same signal from the formula, the modulator one frame behind
    let beta = 2.0 * std::f64::consts::PI * 2.0 * 0.1;
    let r: Vec<f32> = (0..n).map(|i| {
        let t = i as f64 / SR;
        (2.0 * std::f64::consts::PI * f * t + beta * (2.0 * std::f64::consts::PI * 2.0 * f * (t - 1.0 / SR)).sin()).sin() as f32
    }).collect();
    let a = spectrum(&out[0][4000..], n);
    let b = spectrum(&r, n);
    let bin = SR / n as f64;
    let band = |sp: &[f64], h: f64| -> f64 {
        let c = (h * f / bin).round() as usize;
        sp[c - 6..=c + 6].iter().sum()
    };
    let (a1, b1) = (band(&a, 1.0), band(&b, 1.0));
    println!("FM sidebands relative to the fundamental (synth, formula):");
    for h in [3.0, 5.0, 7.0] {
        let da = 10.0 * (band(&a, h) / a1).log10();
        let db = 10.0 * (band(&b, h) / b1).log10();
        println!("  harmonic {h}: {da:.2} dB, {db:.2} dB");
        assert!((da - db).abs() < 0.3, "harmonic {h}: {da:.2} vs {db:.2}");
    }
}

/// Render with a transport that moves on each block, for tempo-synced LFOs.
fn render_song(d: &mut dyn Device, block: usize, frames: usize, bpm: f64, events: &[(usize, Event)]) -> Vec<f32> {
    d.prepare(SR, block);
    let mut out = vec![0f32; frames];
    let mut r = vec![0f32; frames];
    let z = vec![0f32; block];
    let mut done = 0;
    while done < frames {
        let n = block.min(frames - done);
        let mut t = transport(SR, bpm);
        t.frame = done as i64;
        t.beat = done as f64 / SR * bpm / 60.0;
        let evs: Vec<Event> = events.iter().filter(|(f, _)| *f >= done && *f < done + n).map(|(f, e)| match *e {
            Event::NoteOn { key, velocity, channel, id, .. } => Event::NoteOn { offset: (f - done) as u32, key, velocity, channel, id },
            e => e,
        }).collect();
        d.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [&mut out[done..done + n], &mut r[done..done + n]], sidechain: None, events: &evs, automation: &[], transport: &t });
        done += n;
    }
    out
}

#[test]
fn synced_lfo_follows_the_song() {
    // LFO 1 square at 1/4 (free running, locked to the song) on the amp level: the level flips
    // every eighth of a 120 bpm bar's beat... once per half beat, at 0.25 s
    for block in [256usize, 100] {
        let mut s = plain(0.0);
        s.set_param(p::lfo(0, 0), 4.0);
        s.set_param(p::lfo(0, 2), instruments::lfo::sync_index("1/4").unwrap() as f64);
        s.set_param(p::lfo(0, 3), 0.0);
        s.set_param(p::mm(0, 0), src::LFO1 as f64);
        s.set_param(p::mm(0, 1), dst::AMP as f64);
        s.set_param(p::mm(0, 2), -0.8);
        // a note that starts off the beat: the LFO still flips on the beat grid
        let x = render_song(&mut s, block, 2 * 48000, 120.0, &[(3333, Event::NoteOn { offset: 0, key: 81, velocity: 1.0, channel: 0, id: 1 })]);
        // level in 2 ms windows; find where it jumps
        let w = 96;
        let lv: Vec<f32> = x.chunks(w).map(rms).collect();
        let mut flips = vec![];
        for k in 1..lv.len() {
            let (a, b) = (lv[k - 1], lv[k]);
            if a > 0.01 && b > 0.01 && (b / a > 2.0 || a / b > 2.0) {
                flips.push(k * w);
            }
        }
        assert!(flips.len() >= 5, "block {block}: flips {flips:?}");
        for f in &flips {
            let grid = 12000.0;
            let d = (*f as f64 - LATENCY as f64) / grid;
            let err = (d - d.round()).abs() * grid;
            assert!(err <= 2.0 * w as f64, "block {block}: flip at {f} is {err} frames off the half-beat grid");
        }
    }
}

#[test]
fn presets_play_clean() {
    for name in presets::NAMES {
        let mut s = Synth::preset(name).unwrap();
        let script = Script::new().on(0, 36, 0.9, 1).on(12000, 48, 0.8, 2).on(24000, 55, 1.0, 3).off(40000, 36, 1).off(42000, 48, 2).off(44000, 55, 3);
        let out = render(&mut s, SR, 256, 48000 * 2 + 200000, &script);
        let pk = peak(&out[0]).max(peak(&out[1]));
        let bad = out.iter().flatten().filter(|v| !v.is_finite() || (v.is_subnormal())).count();
        let tail = peak(&out[0][out[0].len() - 4800..]);
        println!("{name:<12} peak {:.1} dB, tail {tail:e}", 20.0 * pk.log10());
        assert_eq!(bad, 0, "{name}: NaN or denormal output");
        assert!(pk > 0.02 && pk < 2.0, "{name}: peak {pk}");
        assert!(tail < 1e-6, "{name}: still sounding long after the release ({tail})");
    }
}

#[test]
fn presets_are_block_size_independent() {
    for name in presets::NAMES {
        let script = Script::new().on(0, 40, 0.9, 1).on(5000, 47, 0.7, 2).off(20000, 40, 1).param(9000, p::F1_CUT, 1200.0).off(30000, 47, 2);
        let a = render(&mut Synth::preset(name).unwrap(), SR, 256, 40000, &script);
        for block in [1usize, 17, 1000] {
            let b = render(&mut Synth::preset(name).unwrap(), SR, block, 40000, &script);
            let d = a[0].iter().zip(&b[0]).chain(a[1].iter().zip(&b[1])).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
            assert!(d == 0.0, "{name}: block {block} differs by {d}");
        }
    }
}

#[test]
fn state_round_trip() {
    let mut a = Synth::preset("Growl").unwrap();
    a.set_param(p::F1_CUT, 1234.0);
    a.set_param(p::mm(5, 2), -0.25);
    let state = a.save_state();
    let mut b = Synth::new();
    b.load_state(&state).unwrap();
    for i in 0..a.params().len() as u32 {
        assert_eq!(a.param(i), b.param(i), "param {i}");
    }
    let script = Script::new().on(0, 40, 1.0, 1).off(20000, 40, 1);
    let x = render(&mut a, SR, 256, 30000, &script);
    let y = render(&mut b, SR, 256, 30000, &script);
    assert_eq!(x[0], y[0]);
    assert!(b.load_state(&state[..state.len() - 3]).is_err());
    assert!(b.load_state(b"nope").is_err());
}

#[test]
fn params_have_names_and_ranges() {
    let s = Synth::new();
    let ps = s.params();
    // 134 ids; the retired stand-ins for pitch bend and the mod wheel are not listed
    assert_eq!(ps.len(), 132);
    assert!(ps.windows(2).all(|w| w[0].id < w[1].id));
    assert!(!ps.iter().any(|i| i.id == p::BEND || i.id == p::MOD_WHEEL || i.name == "Pitch bend" || i.name == "Mod wheel"));
    assert_eq!(ps.last().unwrap().id, p::MPE_BEND_RANGE);
    for info in &ps {
        assert!(!info.name.is_empty() && info.min < info.max && info.default >= info.min && info.default <= info.max, "{info:?}");
    }
    assert_eq!(s.param_id("Filter 1 cutoff"), Some(p::F1_CUT));
    assert_eq!(s.param_id("B FM amount"), Some(p::osc(1, p::FM)));
    assert_eq!(s.latency(), LATENCY as u32);
}

/// The SIMD state variable filters (both channels in one register) give the same samples as the
/// plain code, bit for bit: every state variable mode on both filters, serial and parallel,
/// with drive, with the cutoffs moving (LFOs) and holding still.
#[test]
fn simd_filters_match_the_plain_code_bit_for_bit() {
    let script = Script::new().on(0, 40, 0.8, 1).on(100, 52, 0.7, 2).on(333, 64, 0.9, 3).off(9000, 52, 2);
    // low 12, band 12, high 12, notch
    let modes = [1.0, 2.0, 3.0, 4.0];
    for m1 in modes {
        for m2 in [0.0, 1.0, 2.0, 3.0, 4.0] {
            for routing in [0.0, 1.0] {
                for moving in [false, true] {
                    let make = |simd: bool| {
                        let mut s = Synth::preset("Pad").unwrap();
                        s.set_param(p::MONO, 0.0);
                        s.set_param(p::F1_TYPE, m1);
                        s.set_param(p::F1_RES, 0.6);
                        s.set_param(p::F1_DRIVE, 2.5);
                        s.set_param(p::F2_TYPE, m2);
                        s.set_param(p::F2_CUT, 900.0);
                        s.set_param(p::F2_RES, 0.4);
                        s.set_param(p::ROUTING, routing);
                        // slot 1 moves the first cutoff (the preset's LFO 2), slot 2 the second
                        s.set_param(p::mm(1, 2), if moving { 0.3 } else { 0.0 });
                        s.set_param(p::mm(2, 0), src::LFO2 as f64);
                        s.set_param(p::mm(2, 1), dst::F2_CUT as f64);
                        s.set_param(p::mm(2, 2), if moving { 0.2 } else { 0.0 });
                        s.set_simd(simd);
                        s
                    };
                    let x = render(&mut make(true), 48000.0, 333, 12000, &script);
                    let y = render(&mut make(false), 48000.0, 333, 12000, &script);
                    for c in 0..2 {
                        assert!(peak(&x[c]) > 0.0, "filters {m1} {m2}: silent");
                        let same = x[c].iter().zip(&y[c]).all(|(u, v)| u.to_bits() == v.to_bits());
                        assert!(same, "filters {m1} {m2}, routing {routing}, moving {moving}, channel {c}: SIMD and plain renders differ");
                    }
                }
            }
        }
    }
}

/// Noise through the comb filter: the spectrum has peaks at the cutoff and its multiples and dips
/// between them, on either filter, and key tracking moves them with the key.
#[test]
fn comb_filter_peaks_follow_the_cutoff_and_the_key() {
    let make = |filter: u32, track: f64| {
        let mut s = plain(0.0);
        s.set_param(p::osc(0, p::LEVEL), 0.0);
        s.set_param(p::NOISE, 1.0);
        let (ty, cut, res, key) = if filter == 0 { (p::F1_TYPE, p::F1_CUT, p::F1_RES, p::F1_KEY) } else { (p::F2_TYPE, p::F2_CUT, p::F2_RES, p::F2_KEY) };
        s.set_param(ty, 7.0);
        s.set_param(cut, 750.0);
        s.set_param(res, 0.8);
        s.set_param(key, track);
        s
    };
    // power around `hz`, from 16 spectra of 2^13 frames added up
    let n = 8192;
    let around = |pw: &[f64], hz: f64| {
        let b = (hz / SR * n as f64).round() as usize;
        pw[b - 2..=b + 2].iter().sum::<f64>()
    };
    for filter in 0..2 {
        for (track, key, fc) in [(0.0, 60u8, 750.0), (0.0, 72, 750.0), (1.0, 72, 1500.0), (1.0, 48, 375.0)] {
            let out = render(&mut make(filter, track), SR, 256, 8000 + 16 * n, &Script::new().on(0, key, 1.0, 1));
            let mut pw = vec![0f64; n / 2 + 1];
            for seg in 0..16 {
                for (sum, v) in pw.iter_mut().zip(spectrum(&out[0][8000 + seg * n..8000 + (seg + 1) * n], n)) {
                    *sum += v;
                }
            }
            for k in 1..=4 {
                let (peak, dip) = (around(&pw, fc * k as f64), around(&pw, fc * (k as f64 - 0.5)));
                let db = 10.0 * (peak / dip).log10();
                // feedback 0.776: 18 dB from the top of a peak to the bottom of a dip
                assert!((12.0..21.0).contains(&db), "filter {} comb at {fc} Hz, key {key}: peak {k} is {db:.1} dB over the dip", filter + 1);
            }
        }
    }
}

/// An LFO that starts with the note sweeps the comb: every note gets the same sweep (the comb
/// starts empty with each note), in any block size, at the sample rate and above it (shaper and
/// drive), and the sweep leaves no steps in the sound.
#[test]
fn comb_sweep_restarts_with_each_note_and_does_not_click() {
    let make_type = |above: bool, moving: bool, ty: f64| {
        let mut s = plain(0.0);
        s.set_param(p::osc(0, p::LEVEL), 0.8);
        s.set_param(p::F1_TYPE, ty);
        s.set_param(p::F1_CUT, 700.0);
        s.set_param(p::F1_RES, 0.7);
        s.set_param(p::env(0, 3), 20.0);
        // LFO 1: a sine from the top, 12 times a second, 2 octaves each way
        s.set_param(p::lfo(0, 1), 12.0);
        s.set_param(p::lfo(0, 4), 0.25);
        s.set_param(p::mm(0, 0), src::LFO1 as f64);
        s.set_param(p::mm(0, 1), dst::F1_CUT as f64);
        s.set_param(p::mm(0, 2), if moving { 0.4 } else { 0.0 });
        if above {
            s.set_param(p::SHAPER, 1.0);
            s.set_param(p::SHAPER_DRIVE, 6.0);
            s.set_param(p::F1_DRIVE, 6.0);
            s.set_param(p::F2_TYPE, 7.0);
            s.set_param(p::F2_CUT, 300.0);
            s.set_param(p::F2_RES, 0.5);
        }
        s
    };
    let make = |above: bool, moving: bool| make_type(above, moving, 7.0);
    // a sine at key 45 (110 Hz); the second note starts long after the first has ended
    let script = Script::new().on(0, 45, 1.0, 1).off(14400, 45, 1).on(48000, 45, 1.0, 2).off(62400, 45, 2);
    for above in [false, true] {
        let a = render(&mut make(above, true), SR, 256, 72000, &script);
        assert!(peak(&a[0][..20000]) > 0.05, "silent");
        // the same sweep on the second note
        let d = (0..20000).map(|i| (a[0][i] - a[0][48000 + i]).abs()).fold(0.0, f32::max);
        assert!(d == 0.0, "above {above}: the second note differs from the first by {d}");
        // nothing left of the first note when the second starts, and silence at the end
        assert!(peak(&a[0][40000..48000]) < 1e-6 && peak(&a[0][70000..]) < 1e-6);
        for block in [1usize, 17, 1000] {
            let b = render(&mut make(above, true), SR, block, 72000, &script);
            let d = a[0].iter().zip(&b[0]).chain(a[1].iter().zip(&b[1])).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
            assert!(d == 0.0, "above {above}: block {block} differs by {d}");
        }
        // no steps: a step is a click, sound at every frequency. Next to nothing of this low sine
        // is above 12 kHz with the sweep (the same sweep of a band pass is printed beside it).
        let high = |x: &[f32]| {
            let pw = spectrum(&x[2400..2400 + 8192], 8192);
            let cut = (12000.0 / SR * 8192.0) as usize;
            10.0 * (pw[cut..].iter().sum::<f64>() / pw.iter().sum::<f64>()).log10()
        };
        let band = render(&mut make_type(above, true, 2.0), SR, 256, 72000, &script);
        let (comb, band) = (high(&a[0]), high(&band[0]));
        println!("comb sweep (above the rate: {above}): {comb:.1} dB of the sound is above 12 kHz, band pass {band:.1} dB");
        assert!(comb < -95.0, "above {above}: steps in the sweep: {comb:.1} dB above 12 kHz (band pass {band:.1} dB)");
    }
}

/// Both filters as combs at full resonance, swept fast by an LFO, with saws, noise and velocity
/// at full: the output stays finite and bounded, and ends after the release.
#[test]
fn combs_at_full_resonance_stay_bounded_and_end() {
    for (shaper, routing) in [(0.0, 0.0), (0.0, 1.0), (3.0, 0.0), (2.0, 1.0)] {
        let mut s = Synth::new();
        s.set_param(p::osc(0, p::UNISON), 4.0);
        s.set_param(p::NOISE, 0.5);
        s.set_param(p::F1_TYPE, 7.0);
        s.set_param(p::F1_CUT, 220.0);
        s.set_param(p::F1_RES, 1.0);
        s.set_param(p::F1_KEY, 1.0);
        s.set_param(p::F2_TYPE, 7.0);
        s.set_param(p::F2_CUT, 3000.0);
        s.set_param(p::F2_RES, 1.0);
        s.set_param(p::ROUTING, routing);
        s.set_param(p::SHAPER, shaper);
        s.set_param(p::SHAPER_DRIVE, 12.0);
        s.set_param(p::lfo(0, 1), 40.0);
        s.set_param(p::mm(0, 0), src::LFO1 as f64);
        s.set_param(p::mm(0, 1), dst::F1_CUT as f64);
        s.set_param(p::mm(0, 2), 1.0);
        s.set_param(p::mm(1, 0), src::LFO1 as f64);
        s.set_param(p::mm(1, 1), dst::F2_CUT as f64);
        s.set_param(p::mm(1, 2), -1.0);
        let script = Script::new().on(0, 33, 1.0, 1).on(3000, 45, 1.0, 2).on(6000, 81, 1.0, 3).off(30000, 33, 1).off(30000, 45, 2).off(30000, 81, 3);
        let out = render(&mut s, SR, 256, 48000 + 200000, &script);
        let pk = peak(&out[0]).max(peak(&out[1]));
        let bad = out.iter().flatten().filter(|v| !v.is_finite() || v.is_subnormal()).count();
        let tail = peak(&out[0][out[0].len() - 4800..]);
        println!("combs at full resonance, shaper {shaper}, routing {routing}: peak {:.1} dB, tail {tail:e}", 20.0 * pk.log10());
        assert_eq!(bad, 0, "NaN or denormal output");
        assert!(pk > 0.02 && pk < 16.0, "peak {pk}");
        assert!(tail < 1e-6, "still sounding long after the release ({tail})");
    }
}

/// The AVX2 unison code gives the same samples as the plain code, bit for bit: every preset,
/// unison counts changed while notes sound (voices turned off keep their phases), and strong
/// FM (the frame-by-frame path). On a CPU without AVX2 both renders use the plain code.
#[test]
fn simd_matches_the_plain_code_bit_for_bit() {
    let script = Script::new()
        .on(0, 40, 0.8, 1)
        .on(100, 52, 0.7, 2)
        .on(333, 64, 0.9, 3)
        .param(6000, p::osc(0, p::UNISON), 3.0)
        .param(6000, p::osc(1, p::UNISON), 2.0)
        .param(12000, p::osc(0, p::UNISON), 8.0)
        .param(12000, p::osc(1, p::UNISON), 8.0)
        .bend(15000, 0, 0.5)
        .off(20000, 52, 2)
        .on(21000, 47, 0.6, 4);
    let make = |name: &str, fm: bool, simd: bool| {
        let mut s = Synth::preset(name).unwrap();
        s.set_param(p::MONO, 0.0);
        if fm {
            s.set_param(p::osc(1, p::FM_FROM), 1.0);
            s.set_param(p::osc(1, p::FM), 1.0);
        }
        s.set_simd(simd);
        s
    };
    let cases = presets::NAMES.iter().map(|&n| (n, false)).chain([("Pad", true), ("Choir lead", true)]);
    for (name, fm) in cases {
        for sr in [44100.0, 96000.0] {
            let x = render(&mut make(name, fm, true), sr, 333, 30000, &script);
            let y = render(&mut make(name, fm, false), sr, 333, 30000, &script);
            for c in 0..2 {
                assert!(peak(&x[c]) > 0.0, "{name}: silent");
                let same = x[c].iter().zip(&y[c]).all(|(u, v)| u.to_bits() == v.to_bits());
                assert!(same, "{name} (FM {fm}) at {sr} Hz, channel {c}: AVX2 and plain renders differ");
            }
        }
    }
}
