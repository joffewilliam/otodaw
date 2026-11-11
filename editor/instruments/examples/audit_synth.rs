//! Temporary audit: aliasing of the synth's sound sources, filter and shaper, and envelope jumps.
//! Untracked; safe to delete. Run: cargo run -p music-instruments --example audit_synth [section]
//! Sections: osc, wt, unison, vibrato, pwm, exact, mip, zipper, fm, filter, shaper, stability, env, test (default: all).

#[path = "audit_common/mod.rs"]
mod common;
use common::*;

use engine::devices::{TestSynth, Wave};
use engine::Device;
use instruments::filter::{g_of, Mode, StereoFilter};
use instruments::synth::{dst, p, src};
use instruments::util::Rng;
use instruments::Synth;

const N: usize = 1 << 16;
const SKIP: usize = 24000;

/// Oscillator A alone: no filter, level 1, gain 0 dB, fixed start phase, no attack.
fn bare(sr: f64) -> Synth {
    let _ = sr;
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
    let cents = (((k - key) * 100.0).clamp(-100.0, 100.0)) as f32;
    s.set_param(p::osc(o, p::FINE), cents as f64);
    (key as u8, 440.0 * ((key + cents as f64 / 100.0 - 69.0) / 12.0).exp2())
}

fn steady(s: &mut Synth, sr: f64, key: u8, n: usize) -> Vec<f32> {
    let (l, _) = render(s, sr, SKIP + n, &[on(0, key, 1)]);
    l[SKIP..].to_vec()
}

fn tone(name: &str, s: &mut Synth, sr: f64, hz: f64) {
    let (key, f0) = tune(s, 0, hz);
    let x = steady(s, sr, key, N);
    row(name, &harmonic_report(&x, sr, &[f0], 0));
}

fn osc(sr: f64) {
    println!("\n== Classic oscillators, filter off, {sr} Hz ==");
    for (shape, name) in [(0.0, "sine"), (1.0, "triangle"), (2.0, "saw"), (3.0, "square 50%")] {
        for hz in [110.0, 987.77, 4186.01, 5000.0, 8372.02, 12543.85] {
            let mut s = bare(sr);
            s.set_param(p::osc(0, p::SHAPE), shape);
            tone(&format!("{name} {hz}"), &mut s, sr, hz);
        }
    }
    for pw in [0.02, 0.1, 0.98] {
        for hz in [110.0, 987.77, 4186.01, 5000.0] {
            let mut s = bare(sr);
            s.set_param(p::osc(0, p::SHAPE), 3.0);
            s.set_param(p::osc(0, p::PW), pw);
            tone(&format!("pulse width {pw} {hz}"), &mut s, sr, hz);
        }
    }
    // sub square alone (oscillator A at level 0)
    for key in [69u8, 120] {
        let mut s = bare(sr);
        s.set_param(p::osc(0, p::LEVEL), 0.0);
        s.set_param(p::SUB_LEVEL, 1.0);
        s.set_param(p::SUB_SHAPE, 1.0);
        let x = steady(&mut s, sr, key, N);
        let f0 = 440.0 * ((key as f64 - 12.0 - 69.0) / 12.0f64).exp2();
        row(&format!("sub square, key {key}"), &harmonic_report(&x, sr, &[f0], 0));
    }
}

fn wt(sr: f64) {
    println!("\n== Wavetable oscillator, filter off, {sr} Hz ==");
    for (table, pos, name) in [(0.0, 0.4, "Analog saw"), (0.0, 1.0, "Analog thin pulse"), (4.0, 0.9, "Sync 7.3x"), (3.0, 1.0, "FM index 8"), (1.0, 0.0, "Vowel a")] {
        for hz in [55.0, 220.0, 987.77, 2637.02, 4186.01, 5000.0, 8372.02] {
            let mut s = bare(sr);
            s.set_param(p::osc(0, p::MODE), 1.0);
            s.set_param(p::osc(0, p::TABLE), table);
            s.set_param(p::osc(0, p::POS), pos);
            tone(&format!("{name} {hz}"), &mut s, sr, hz);
        }
    }
    // between two frames
    let mut s = bare(sr);
    s.set_param(p::osc(0, p::MODE), 1.0);
    s.set_param(p::osc(0, p::POS), 0.913);
    tone("Analog position 0.913 987.77", &mut s, sr, 987.77);
}

fn unison(sr: f64) {
    println!("\n== Unison 2 voices, detune 50 cents (two fundamentals), {sr} Hz ==");
    for (shape, name) in [(2.0, "saw"), (3.0, "square")] {
        for hz in [987.77, 4186.01] {
            let mut s = bare(sr);
            s.set_param(p::osc(0, p::SHAPE), shape);
            s.set_param(p::osc(0, p::UNISON), 2.0);
            s.set_param(p::osc(0, p::DETUNE), 50.0);
            s.set_param(p::osc(0, p::SPREAD), 0.0);
            let (key, f0) = tune(&mut s, 0, hz);
            let x = steady(&mut s, sr, key, N);
            let (a, b) = (f0 * (-50.0f64 / 1200.0).exp2(), f0 * (50.0f64 / 1200.0).exp2());
            row(&format!("{name} x2 {hz}"), &harmonic_report(&x, sr, &[a, b], 0));
        }
    }
    // wavetable unison
    let mut s = bare(sr);
    s.set_param(p::osc(0, p::MODE), 1.0);
    s.set_param(p::osc(0, p::POS), 0.4);
    s.set_param(p::osc(0, p::UNISON), 2.0);
    s.set_param(p::osc(0, p::DETUNE), 50.0);
    s.set_param(p::osc(0, p::SPREAD), 0.0);
    let (key, f0) = tune(&mut s, 0, 4186.01);
    let x = steady(&mut s, sr, key, N);
    row("wavetable saw x2 4186", &harmonic_report(&x, sr, &[f0 * (-50.0f64 / 1200.0).exp2(), f0 * (50.0f64 / 1200.0).exp2()], 0));
}

/// LFO 1 at 46.875 Hz: its period is 64 control steps = 1024 frames at 48 kHz.
fn lfo_setup(s: &mut Synth, target: usize, amount: f64) {
    s.set_param(p::lfo(0, 0), 0.0);
    s.set_param(p::lfo(0, 1), 46.875);
    s.set_param(p::mm(0, 0), src::LFO1 as f64);
    s.set_param(p::mm(0, 1), target as f64);
    s.set_param(p::mm(0, 2), amount);
}

fn vibrato() {
    let sr = 48000.0;
    let n = 1 << 19;
    println!("\n== Vibrato (LFO 46.875 Hz to pitch): components folded from above Nyquist, 48000 Hz ==");
    println!("   (dB relative to the unmodulated fundamental; 'folds hidden' = harmonics whose fold-back class lands on a legitimate class)");
    for (shape, name, amp) in [(2.0, "saw", 2.0 / std::f64::consts::PI), (3.0, "square", 4.0 / std::f64::consts::PI), (1.0, "triangle", 8.0 / (std::f64::consts::PI * std::f64::consts::PI))] {
        for hz in [4972.1, 1003.4] {
            for amount in [0.0, 0.02, 0.2] {
                let mut s = bare(sr);
                s.set_param(p::osc(0, p::SHAPE), shape);
                lfo_setup(&mut s, dst::PITCH, amount);
                let (key, f0) = tune(&mut s, 0, hz);
                let x = steady(&mut s, sr, key, n);
                let mut l = lattice_report(&x, sr, f0, 1024, &|_| 1e9);
                l.fund = amp;
                lattice_row(&format!("{name} {hz}, vibrato +-{:.2} st", amount * 24.0), &l);
            }
        }
    }
    // wavetable under vibrato (level changes included at +-4.8 st)
    for amount in [0.0, 0.02, 0.2] {
        let mut s = bare(sr);
        s.set_param(p::osc(0, p::MODE), 1.0);
        s.set_param(p::osc(0, p::POS), 0.4);
        lfo_setup(&mut s, dst::PITCH, amount);
        let (key, f0) = tune(&mut s, 0, 1003.4);
        let x = steady(&mut s, sr, key, n);
        let mut l = lattice_report(&x, sr, f0, 1024, &|_| 1e9);
        l.fund = 2.0 / std::f64::consts::PI;
        lattice_row(&format!("wavetable saw 1003.4, vibrato +-{:.2} st", amount * 24.0), &l);
    }
}

fn pwm() {
    let sr = 48000.0;
    let n = 1 << 19;
    println!("\n== Pulse width modulation (LFO 46.875 Hz to pulse width), 48000 Hz ==");
    println!("   (dB relative to a square's fundamental, 4/pi. 'far' = more than 2*pi*k*depth + 40 LFO steps from harmonic k: not there with smooth modulation)");
    for hz in [3004.6, 441.3] {
        for depth in [0.0, 0.05, 0.3] {
            let mut s = bare(sr);
            s.set_param(p::osc(0, p::SHAPE), 3.0);
            lfo_setup(&mut s, dst::PW, depth);
            let (key, f0) = tune(&mut s, 0, hz);
            let x = steady(&mut s, sr, key, n);
            let lim = move |k: usize| if k == 0 { 10.0 } else { 2.0 * std::f64::consts::PI * k as f64 * depth + 40.0 };
            let mut l = lattice_report(&x, sr, f0, 1024, &lim);
            l.fund = 4.0 / std::f64::consts::PI;
            lattice_row(&format!("square {hz}, width 0.5 +-{depth}"), &l);
        }
    }
    // 5.859375 Hz: period 8192 frames (512 control steps)
    for depth in [0.0, 0.3] {
        let mut s = bare(sr);
        s.set_param(p::osc(0, p::SHAPE), 3.0);
        lfo_setup(&mut s, dst::PW, depth);
        s.set_param(p::lfo(0, 1), 5.859375);
        let (key, f0) = tune(&mut s, 0, 3004.6);
        let x = steady(&mut s, sr, key, 1 << 21);
        let lim = move |k: usize| if k == 0 { 10.0 } else { 2.0 * std::f64::consts::PI * k as f64 * depth + 40.0 };
        let mut l = lattice_report(&x, sr, f0, 8192, &lim);
        l.fund = 4.0 / std::f64::consts::PI;
        lattice_row(&format!("square 3004.6, LFO 5.86 Hz, width 0.5 +-{depth}"), &l);
    }
}

/// Fixed start phase on notes whose frequency is a simple fraction of the sample rate: the phase
/// lands on a jump exactly.
fn exact(sr: f64) {
    println!("
== Fixed start phase, whole-number keys (A notes are simple fractions of the rate), {sr} Hz ==");
    for (shape, name) in [(2.0, "saw"), (3.0, "square 50%"), (1.0, "triangle")] {
        for key in [33u8, 45, 57, 69, 81, 93, 105, 60] {
            let mut s = bare(sr);
            s.set_param(p::osc(0, p::SHAPE), shape);
            let x = steady(&mut s, sr, key, N);
            let f0 = 440.0 * ((key as f64 - 69.0) / 12.0f64).exp2();
            row(&format!("{name} key {key}"), &harmonic_report(&x, sr, &[f0], 0));
        }
    }
    for pw in [0.1, 0.25, 0.3] {
        for key in [45u8, 69] {
            let mut s = bare(sr);
            s.set_param(p::osc(0, p::SHAPE), 3.0);
            s.set_param(p::osc(0, p::PW), pw);
            let x = steady(&mut s, sr, key, N);
            let f0 = 440.0 * ((key as f64 - 69.0) / 12.0f64).exp2();
            row(&format!("pulse width {pw} key {key}"), &harmonic_report(&x, sr, &[f0], 0));
        }
    }
    for key in [45u8, 57, 69, 81, 93] {
        let mut s = bare(sr);
        s.set_param(p::osc(0, p::LEVEL), 0.0);
        s.set_param(p::SUB_LEVEL, 1.0);
        s.set_param(p::SUB_SHAPE, 1.0);
        let x = steady(&mut s, sr, key, N);
        let f0 = 440.0 * ((key as f64 - 12.0 - 69.0) / 12.0f64).exp2();
        row(&format!("sub square, key {key}"), &harmonic_report(&x, sr, &[f0], 0));
    }
    // time domain: the size and spacing of the wrong frames (square, key 69, against key 69 with
    // the start phase moved by 1e-4)
    let run = |ph: f64, shape: f64| {
        let mut s = bare(sr);
        s.set_param(p::osc(0, p::SHAPE), shape);
        s.set_param(p::osc(0, p::PHASE), ph);
        render(&mut s, sr, 30000, &[on(0, 69, 1)]).0
    };
    for (shape, name) in [(2.0, "saw"), (3.0, "square")] {
        let (a, b) = (run(0.0, shape), run(1e-4, shape));
        let big: Vec<(usize, f32)> = (100..30000).filter(|&i| (a[i] - b[i]).abs() > 0.2).map(|i| (i, a[i] - b[i])).collect();
        println!("{name} key 69: {} frames differ by more than 0.2 from the render with start phase 1e-4; first {:?}", big.len(), &big[..big.len().min(5)]);
    }
}

/// A wavetable note at the pitch where the band-limited copy changes (22 to 16 harmonics at
/// 28000 / 22 Hz), with a small vibrato across it, against a note away from any change.
fn mip() {
    let sr = 48000.0;
    println!("
== Wavetable: copy change under vibrato +-0.1 st (LFO 46.875 Hz), 48000 Hz ==");
    println!("   (off-lattice under 16 kHz = splatter from harmonics above Nyquist/limit switching on and off)");
    for (hz, name) in [(1272.7, "the 22/16-harmonic change before the fix"), (1150.0, "away from a change"), (2545.4, "the 11/8-harmonic change before the fix"), (2300.0, "away from a change"), (1090.9, "at the 22/16-harmonic change, limit at Nyquist"), (2181.8, "at the 11/8-harmonic change, limit at Nyquist"), (3000.0, "at the 8/5-harmonic change, limit at Nyquist"), (2120.0, "inside the fade before the 11/8 change")] {
        for (table, pos, tn) in [(0.0, 0.4, "Analog saw"), (3.0, 1.0, "FM index 8")] {
            let mut s = bare(sr);
            s.set_param(p::osc(0, p::MODE), 1.0);
            s.set_param(p::osc(0, p::TABLE), table);
            s.set_param(p::osc(0, p::POS), pos);
            lfo_setup(&mut s, dst::PITCH, 0.1 / 24.0);
            let (key, f0) = tune(&mut s, 0, hz);
            let x = steady(&mut s, sr, key, 1 << 19);
            let mut l = lattice_report(&x, sr, f0, 1024, &|_| 1e9);
            l.fund = x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>().sqrt() / (x.len() as f64).sqrt() * std::f64::consts::SQRT_2;
            lattice_row(&format!("{tn} {hz} ({name})"), &l);
        }
    }
    println!("   (dB here is against the tone's RMS level x sqrt 2)");
}

/// Targets that are set once per 16-frame control step instead of ramped.
fn zipper() {
    let sr = 48000.0;
    println!("
== Control-step (16 frames = 3 kHz) stepping: sine 3004.6 Hz, LFO 46.875 Hz to a target, left channel ==");
    println!("   ('far on harmonic class' = sidebands more than 40 LFO steps (1.9 kHz) from the tone: there only if the target moves in steps)");
    let cases: [(&str, usize, f64, f64); 6] = [("amp level (ramped)", dst::AMP, 0.5, 0.0), ("filter 1 cutoff (ramped)", dst::F1_CUT, 0.2, 1.0), ("pan", dst::PAN, 1.0, 0.0), ("filter 1 resonance", dst::F1_RES, 0.4, 1.0), ("filter 1 drive", dst::F1_DRIVE, 0.3, 1.0), ("osc A level (ramped)", dst::OSC_LEVEL, 0.4, 0.0)];
    for (name, target, amount, filt) in cases {
        let mut s = bare(sr);
        s.set_param(p::osc(0, p::SHAPE), 0.0);
        s.set_param(p::osc(0, p::LEVEL), 0.5);
        s.set_param(p::F1_TYPE, filt);
        s.set_param(p::F1_CUT, 3000.0);
        s.set_param(p::F1_RES, 0.5);
        if target == dst::F1_DRIVE {
            s.set_param(p::F1_DRIVE, 12.0);
        }
        lfo_setup(&mut s, target, amount);
        let (key, f0) = tune(&mut s, 0, 3004.6);
        let x = steady(&mut s, sr, key, 1 << 19);
        let mut l = lattice_report(&x, sr, f0, 1024, &|k| if k == 0 { 10.0 } else { 40.0 });
        l.fund = x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>().sqrt() / (x.len() as f64).sqrt() * std::f64::consts::SQRT_2;
        lattice_row(&format!("LFO to {name}, amount {amount}"), &l);
    }
    // slower: 5.86 Hz
    for (name, target, amount) in [("pan", dst::PAN, 1.0), ("filter 1 resonance", dst::F1_RES, 0.4)] {
        let mut s = bare(sr);
        s.set_param(p::osc(0, p::SHAPE), 0.0);
        s.set_param(p::osc(0, p::LEVEL), 0.5);
        s.set_param(p::F1_TYPE, if target == dst::PAN { 0.0 } else { 1.0 });
        s.set_param(p::F1_CUT, 3000.0);
        s.set_param(p::F1_RES, 0.5);
        lfo_setup(&mut s, target, amount);
        s.set_param(p::lfo(0, 1), 5.859375);
        let (key, f0) = tune(&mut s, 0, 3004.6);
        let x = steady(&mut s, sr, key, 1 << 21);
        let mut l = lattice_report(&x, sr, f0, 8192, &|k| if k == 0 { 10.0 } else { 300.0 });
        l.fund = x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>().sqrt() / (x.len() as f64).sqrt() * std::f64::consts::SQRT_2;
        lattice_row(&format!("LFO 5.86 Hz to {name}, amount {amount}"), &l);
    }
}

fn fm(sr: f64) {
    println!("\n== Phase modulation between oscillators (B modulates A, same pitch, B silent), {sr} Hz ==");
    println!("   (FM amount 1 = 2 cycles of phase = index 12.6)");
    for (mode, shape, name) in [(0.0, 0.0, "sine"), (0.0, 2.0, "saw"), (0.0, 3.0, "square"), (1.0, 0.0, "wavetable Analog saw")] {
        for hz in [220.0, 987.77, 2637.02] {
            for amt in [0.05, 0.25, 1.0] {
                let mut s = bare(sr);
                s.set_param(p::osc(0, p::MODE), mode);
                s.set_param(p::osc(0, p::SHAPE), shape);
                s.set_param(p::osc(0, p::POS), 0.4);
                s.set_param(p::osc(0, p::FM_FROM), 2.0);
                s.set_param(p::osc(0, p::FM), amt);
                s.set_param(p::osc(1, p::ON), 1.0);
                s.set_param(p::osc(1, p::SHAPE), 0.0);
                s.set_param(p::osc(1, p::LEVEL), 0.0);
                s.set_param(p::osc(1, p::RANDOM), 0.0);
                let (key, f0) = tune(&mut s, 0, hz);
                tune(&mut s, 1, hz);
                let x = steady(&mut s, sr, key, N);
                row(&format!("{name} {hz}, FM amount {amt}"), &harmonic_report(&x, sr, &[f0], 0));
            }
        }
    }
    // modulators with jumps: the carrier's phase jumps with them
    for (shape, name) in [(2.0, "saw"), (3.0, "square")] {
        for hz in [987.77, 2637.02] {
            for amt in [0.25, 0.3] {
                let mut s = bare(sr);
                s.set_param(p::osc(0, p::SHAPE), 0.0);
                s.set_param(p::osc(0, p::FM_FROM), 2.0);
                s.set_param(p::osc(0, p::FM), amt);
                s.set_param(p::osc(1, p::ON), 1.0);
                s.set_param(p::osc(1, p::SHAPE), shape);
                s.set_param(p::osc(1, p::LEVEL), 0.0);
                s.set_param(p::osc(1, p::RANDOM), 0.0);
                let (key, f0) = tune(&mut s, 0, hz);
                tune(&mut s, 1, hz);
                let x = steady(&mut s, sr, key, N);
                row(&format!("sine {hz} from a {name}, FM amount {amt}"), &harmonic_report(&x, sr, &[f0], 0));
            }
        }
    }
}

fn filter(sr: f64) {
    println!("\n== Filter in the voice path, {sr} Hz ==");
    for hz in [220.0, 987.77, 4186.01, 5000.0] {
        // the default patch: saw at level 0.8 into the 24 dB ladder at 20 kHz, drive 0 dB
        let mut s = Synth::new();
        s.set_param(p::osc(0, p::RANDOM), 0.0);
        tone(&format!("default patch (ladder, drive 0) saw {hz}"), &mut s, sr, hz);
    }
    for hz in [987.77, 5000.0] {
        let mut s = Synth::new();
        s.set_param(p::osc(0, p::RANDOM), 0.0);
        s.set_param(p::osc(0, p::SHAPE), 0.0);
        tone(&format!("default patch, sine {hz}"), &mut s, sr, hz);
        let mut s = Synth::new();
        s.set_param(p::osc(0, p::RANDOM), 0.0);
        s.set_param(p::osc(0, p::SHAPE), 0.0);
        s.set_param(p::F1_RES, 0.8);
        tone(&format!("ladder resonance 0.8, sine {hz}"), &mut s, sr, hz);
    }
    for (ty, name) in [(1.0, "low 12"), (5.0, "low 24"), (6.0, "high 24")] {
        for drive in [0.0, 12.0, 24.0] {
            for (shape, sname, hz) in [(0.0, "sine", 5000.0), (0.0, "sine", 987.77), (2.0, "saw", 987.77)] {
                let mut s = bare(sr);
                s.set_param(p::osc(0, p::SHAPE), shape);
                s.set_param(p::F1_TYPE, ty);
                s.set_param(p::F1_CUT, if ty == 6.0 { 20.0 } else { 20000.0 });
                s.set_param(p::F1_DRIVE, drive);
                tone(&format!("{name} drive {drive} dB, {sname} {hz}"), &mut s, sr, hz);
            }
        }
    }
}

fn shaper(sr: f64) {
    println!("\n== Shaper, filter off, {sr} Hz ==");
    for (kind, name) in [(1.0, "soft"), (2.0, "hard"), (3.0, "fold"), (4.0, "asymmetric")] {
        for drive in [0.0, 12.0, 24.0] {
            for hz in [987.77, 5000.0] {
                let mut s = bare(sr);
                s.set_param(p::osc(0, p::SHAPE), 0.0);
                s.set_param(p::SHAPER, kind);
                s.set_param(p::SHAPER_DRIVE, drive);
                tone(&format!("{name} drive {drive} dB, sine {hz}"), &mut s, sr, hz);
            }
        }
    }
    for name in ["Sub", "Reese", "Growl", "Lead"] {
        for key in [36u8, 60, 84] {
            let mut s = Synth::preset(name).unwrap();
            for o in 0..3 {
                s.set_param(p::osc(o, p::RANDOM), 0.0);
            }
            let detuned = s.param(p::osc(0, p::UNISON)) > 1.0 || s.param(p::osc(1, p::ON)) > 0.5;
            let x = steady(&mut s, sr, key, N);
            let f0 = 440.0 * ((key as f64 - 69.0) / 12.0f64).exp2();
            if detuned {
                println!("preset {name} key {key}: several detuned sources, no harmonic mask possible (skipped)");
            } else {
                row(&format!("preset {name} key {key}"), &harmonic_report(&x, sr, &[f0], 0));
            }
        }
    }
}

fn stability() {
    let sr = 48000.0f32;
    println!("\n== Filter stability: white noise (+-1) in, resonance 1, 10 s ==");
    for mode in [Mode::Low12, Mode::Band12, Mode::High12, Mode::Notch, Mode::Low24, Mode::High24] {
        for case in ["cutoff 20 kHz", "cutoff 23.5 kHz (clamp)", "cutoff jumps 20 Hz..23.5 kHz every 16 frames"] {
            let mut f = StereoFilter::default();
            let mut rng = Rng::new(3);
            let (mut g, mut gs) = (g_of(if case.starts_with("cutoff 20 k") { 20000.0 } else { 23520.0 }, sr), 0.0f32);
            let (mut peak, mut bad) = (0f32, false);
            for n in 0..480000 {
                if case.starts_with("cutoff jumps") && n % 16 == 0 {
                    let fc = 20.0 * (1176.0f32).powf(rng.unit());
                    gs = (g_of(fc, sr) - g) / 16.0;
                }
                let x = rng.bipolar();
                let y = f.tick(mode, [x, x], g, 1.0, 1.0);
                g += gs;
                bad |= !y[0].is_finite();
                peak = peak.max(y[0].abs());
            }
            println!("{mode:?} {case}: peak {peak:.1}{}", if bad { "  NOT FINITE" } else { "" });
        }
    }
}

fn env() {
    let sr = 48000.0;
    println!("\n== Envelope jumps: sine 55 Hz, largest frame-to-frame change against the steady tone's largest ==");
    let cases: [(&str, f64, f64, f64); 4] = [("default amp envelope (1 ms attack, 50 ms release)", 1.0, 50.0, 0.25), ("attack 0 ms, start phase 0.25 (peak)", 0.0, 50.0, 0.25), ("attack 0 ms, start phase 0", 0.0, 50.0, 0.0), ("release 0 ms", 1.0, 0.0, 0.0)];
    for (name, a, r, ph) in cases {
        let mut s = bare(sr);
        s.set_param(p::osc(0, p::SHAPE), 0.0);
        s.set_param(p::osc(0, p::PHASE), ph);
        s.set_param(p::env(0, 0), a);
        s.set_param(p::env(0, 3), r);
        let (l, _) = render(&mut s, sr, 48000, &[on(1000, 33, 1), off(30011, 33, 1)]);
        let d = |a: usize, b: usize| (a..b).map(|i| (l[i + 1] - l[i]).abs()).fold(0f32, f32::max);
        let st = d(10000, 20000);
        println!("{name}: note on x{:.1}, note off x{:.1} (steady {:.5})", d(900, 2000) / st, d(30000, 47000) / st, st);
    }
    // steal: one voice, second note takes it
    let mut s = bare(sr);
    s.set_param(p::osc(0, p::SHAPE), 0.0);
    s.set_param(p::osc(0, p::PHASE), 0.0);
    s.set_param(p::env(0, 0), 1.0);
    s.set_param(p::VOICES, 1.0);
    let (l, _) = render(&mut s, sr, 48000, &[on(1000, 33, 1), on(20011, 33, 2)]);
    let d = |a: usize, b: usize| (a..b).map(|i| (l[i + 1] - l[i]).abs()).fold(0f32, f32::max);
    println!("voice steal (voices 1, second note on): x{:.1} of the steady change", d(20000, 21000) / d(10000, 20000));
    // 50 notes on one frame with voices 1: more steals than spare slots
    let mut s = bare(sr);
    s.set_param(p::osc(0, p::SHAPE), 0.0);
    s.set_param(p::osc(0, p::PHASE), 0.25);
    s.set_param(p::env(0, 0), 1.0);
    s.set_param(p::VOICES, 1.0);
    let mut ev = vec![on(1000, 33, 1)];
    for i in 0..50u32 {
        ev.push(on(20011, 33, 2 + i));
    }
    let (l, _) = render(&mut s, sr, 48000, &ev);
    let d = |a: usize, b: usize| (a..b).map(|i| (l[i + 1] - l[i]).abs()).fold(0f32, f32::max);
    println!("50 note ons on one frame, voices 1: x{:.1} of the steady change", d(20000, 21000) / d(10000, 20000));
}

fn test_synth() {
    let sr = 48000.0;
    println!("\n== engine::devices::TestSynth (2-point polyBLEP saw; used by engine/src/demo.rs and tests) ==");
    for key in [69u8, 96, 108, 111] {
        let mut s = TestSynth::new(Wave::Saw);
        let x = {
            let (l, _) = render(&mut s, sr, SKIP + N, &[on(0, key, 1)]);
            l[SKIP..].to_vec()
        };
        let f0 = 440.0 * ((key as f64 - 69.0) / 12.0f64).exp2();
        row(&format!("TestSynth saw key {key}"), &harmonic_report(&x, sr, &[f0], 0));
    }
}

fn main() {
    // sections to run (any number); none or "all" runs every section
    let args: Vec<String> = std::env::args().skip(1).collect();
    let want = |s: &str| args.is_empty() || args.iter().any(|a| a == "all" || a == s);
    if want("osc") {
        osc(48000.0);
        osc(44100.0);
    }
    if want("wt") {
        wt(48000.0);
    }
    if want("unison") {
        unison(48000.0);
    }
    if want("vibrato") {
        vibrato();
    }
    if want("pwm") {
        pwm();
    }
    if want("exact") {
        exact(48000.0);
        exact(44100.0);
    }
    if want("mip") {
        mip();
    }
    if want("zipper") {
        zipper();
    }
    if want("fm") {
        fm(48000.0);
    }
    if want("filter") {
        filter(48000.0);
    }
    if want("shaper") {
        shaper(48000.0);
    }
    if want("stability") {
        stability();
    }
    if want("env") {
        env();
    }
    if want("test") {
        test_synth();
    }
}
