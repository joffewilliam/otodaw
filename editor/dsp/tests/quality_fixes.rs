//! Regression tests for the audio-quality fixes measured by the audit programs
//! (`examples/audit_*.rs`): aliasing, stability under automation, clicks on switches, zipper
//! noise, limiter distortion, delay sweeps, level match and interpolation. Each test runs one
//! short, fixed signal and checks the number the fix brought in, with a little room.

use dsp::common::Ring;
use dsp::testutil::*;
use dsp::{Bank, Core, Fx, PDef};
use engine::device::{Device, ProcessCtx};

const SR: f64 = 48000.0;

fn dev(name: &str, settings: &[(&str, f64)]) -> Box<dyn Device> {
    let mut d = dsp::make(name, settings).unwrap_or_else(|e| panic!("{name}: {e}"));
    d.prepare(SR, 4096);
    d
}

fn id(d: &dyn Device, name: &str) -> u32 {
    d.params().iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no parameter {name}")).id
}

/// Random values from `lo` to `hi` (log spaced), a new one every `every` frames.
fn random_lane(n: usize, lo: f32, hi: f32, every: usize, seed: u32) -> Vec<f32> {
    let mut s = seed;
    let mut v = lo;
    (0..n)
        .map(|i| {
            if i % every == 0 {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                let u = (s >> 8) as f32 / (1u32 << 24) as f32;
                v = lo * (hi / lo).powf(u);
            }
            v
        })
        .collect()
}

/// The strongest component that folds back below 20 kHz, in dB re the 5 kHz fundamental. The
/// harmonics of 5 kHz above 24 kHz fold to odd numbers of kHz at 48 kHz (5 and 15 kHz are the
/// tone and its third harmonic); with a whole number of cycles in the slice (a multiple of 48
/// frames) the single-bin DFT has no leakage.
fn worst_alias_db(y: &[f32]) -> f64 {
    let f = tone_amp(y, 5000.0, SR);
    [1, 3, 7, 9, 11, 13, 17, 19].iter().map(|&k| db(tone_amp(y, k as f64 * 1000.0, SR) / f)).fold(-300.0, f64::max)
}

fn alias_of(name: &str, settings: &[(&str, f64)], amp: f32) -> f64 {
    let mut d = dev(name, settings);
    let n = 48000 + 9600;
    let y = run(d.as_mut(), &sine(5000.0, amp, SR, n), SR);
    worst_alias_db(&y[0][9600..9600 + 48000])
}

// ----------------------------------------------------------------------------------- aliasing

#[test]
fn saturation_clip_and_tape_fold_back_less_than_80_db() {
    // 24 dB of drive on a 5 kHz sine at 0 dBFS: 16x oversampling (the clip's hard part in
    // antiderivative form). Measured: sat tanh -124, tube -125, tape curve -95, clip -106, tape
    // -124 dBc. At 2x (sat) and 4x (clip) it was -28 to -60 dBc.
    for (name, set) in [
        ("sat", vec![("drive", 24.0), ("curve", 0.0)]),
        ("sat", vec![("drive", 24.0), ("curve", 1.0)]),
        ("sat", vec![("drive", 24.0), ("curve", 2.0)]),
        ("clip", vec![("drive", 24.0)]),
        ("tape", vec![("drive", 24.0), ("wow", 0.0), ("flutter", 0.0), ("bump", 0.0), ("rolloff", 20000.0)]),
    ] {
        let a = alias_of(name, &set, 1.0);
        println!("{name} {set:?}: worst alias below 20 kHz {a:.1} dBc");
        assert!(a < -80.0, "{name} {set:?}: {a:.1} dBc");
    }
}

#[test]
fn ladder_filter_folds_back_less_than_80_db() {
    // the ladder's tanh at twice the rate: measured -143 dBc, was -58 dBc
    let a = alias_of("filter", &[("mode", 0.0), ("cutoff", 20000.0), ("res", 0.4), ("type", 0.0)], 1.0);
    println!("ladder lp 20 kHz res 0.4, 5 kHz at 0 dBFS: worst alias {a:.1} dBc");
    assert!(a < -80.0, "{a:.1} dBc");
}

#[test]
fn oversampled_effects_keep_dry_and_wet_in_time() {
    // with a mix, the dry signal is delayed by the oversampler's latency. With no drive the wet
    // is the dry, so a 5 kHz tone at 50% mix keeps its level; a dry copy one frame out of time
    // would cancel 0.47 dB of it
    for (name, set) in [
        ("sat", vec![("drive", 0.0), ("mix", 0.5), ("level_match", 0.0)]),
        ("tape", vec![("drive", 0.0), ("mix", 0.5), ("wow", 0.0), ("flutter", 0.0), ("bump", 0.0), ("rolloff", 20000.0)]),
        ("clip", vec![("drive", 0.0)]),
    ] {
        let mut d = dev(name, &set);
        let y = run(d.as_mut(), &sine(5000.0, 0.01, SR, 9600), SR);
        let l = db(tone_amp(&y[0][4800..9600], 5000.0, SR) / 0.01);
        println!("{name} {set:?}: 5 kHz {l:+.3} dB");
        assert!(l.abs() < 0.2, "{name}: {l:+.2} dB");
    }
}

// -------------------------------------------------------------------- stability, NaN guard

#[test]
fn eq_stays_finite_with_the_frequency_random_every_frame() {
    let n = 24000;
    let x = noise(0.3, 5, n);
    // mode 0 lowcut, 1 highcut, 2 bell, 3 lowshelf, 4 highshelf, 5 notch
    for (mode, slope) in [(0.0, 48.0), (0.0, 12.0), (1.0, 48.0), (2.0, 12.0), (3.0, 12.0), (4.0, 12.0), (5.0, 12.0)] {
        for every in [1usize, 8, 64] {
            let mut d = dev("eq", &[("mode", mode), ("slope", slope), ("gain", 12.0), ("q", 4.0)]);
            let f = id(d.as_ref(), "freq");
            let y = run_with(d.as_mut(), &x, SR, &Run { lanes: &[(f, random_lane(n, 20.0, 20000.0, every, 7))], ..Run::default() });
            assert!(all_finite(&y), "mode {mode} slope {slope} every {every}");
            // a 12 dB boost of 0.3 noise peaks near 4; the old design reached 1e30 and NaN
            assert!(peak(&y[0]) < 8.0, "mode {mode} slope {slope} every {every}: peak {}", peak(&y[0]));
        }
    }
}

#[test]
fn phaser_stays_bounded_with_center_automated_at_high_feedback() {
    // feedback 0.9, 12 stages, center random every frame: measured peak +10.5 dBFS on 0.3
    // noise (the phaser's own LFO at its fastest reaches +9.4), was infinite
    let n = 24000;
    let x = noise(0.3, 3, n);
    for fb in [0.9, -0.9] {
        for every in [1usize, 16, 2400] {
            let mut d = dev("phaser", &[("feedback", fb), ("stages", 12.0), ("mix", 1.0)]);
            let c = id(d.as_ref(), "center");
            let y = run_with(d.as_mut(), &x, SR, &Run { lanes: &[(c, random_lane(n, 100.0, 8000.0, every, 11))], ..Run::default() });
            assert!(all_finite(&y), "fb {fb} every {every}");
            assert!(peak(&y[0]) < 5.0, "fb {fb} every {every}: peak {}", peak(&y[0]));
        }
    }
}

/// A core that passes its input but puts out one NaN, at frame 1000 of its run.
struct Broken {
    frame: usize,
    fired: bool,
}

static NO_DEFS: [PDef; 0] = [];

impl Core for Broken {
    const NAME: &'static str = "Broken";
    const TAG: [u8; 4] = *b"TBRK";
    fn defs() -> &'static [PDef] {
        &NO_DEFS
    }
    fn create() -> Self {
        Broken { frame: 0, fired: false }
    }
    fn prepare(&mut self, _sr: f64, _max_block: usize, _bank: &Bank) {}
    fn process(&mut self, ctx: ProcessCtx<'_>, _bank: &mut Bank) {
        let [il, ir] = ctx.input;
        let [ol, or] = ctx.output;
        for i in 0..ctx.frames {
            let bad = self.frame == 1000 && !self.fired;
            self.fired |= bad;
            ol[i] = if bad { f32::NAN } else { il[i] };
            or[i] = ir[i];
            self.frame += 1;
        }
    }
    fn reset(&mut self) {}
}

#[test]
fn a_non_finite_output_silences_the_block_and_resets_the_effect() {
    let n = 4096;
    let x = sine(440.0, 0.3, SR, n);
    let mut d = Fx::<Broken>::new();
    d.prepare(SR, 4096);
    let y = run_with(&mut d, &x, SR, &Run { block: 256, ..Run::default() });
    assert!(all_finite(&y));
    // the block with the NaN (768..1024) is silent, both channels; the blocks around it play
    assert!(y[0][768..1024].iter().chain(&y[1][768..1024]).all(|&v| v == 0.0));
    assert!(y[0][..768] == x[0][..768] && y[0][1024..] == x[0][1024..]);
}

#[test]
fn a_nan_in_the_input_is_read_as_silence() {
    let n = 4096;
    let mut x = sine(440.0, 0.3, SR, n);
    x[0][1000] = f32::NAN;
    x[1][1000] = f32::INFINITY;
    let mut d = dev("eq", &[("mode", 2.0), ("freq", 1000.0), ("gain", 6.0)]);
    let y = run_with(d.as_mut(), &x, SR, &Run { block: 256, ..Run::default() });
    assert!(all_finite(&y));
    assert!(peak(&y[0][2048..]) > 0.25, "{}", peak(&y[0][2048..]));
}

// ------------------------------------------------------------------------ parameter smoothing

#[test]
fn lane_sweeps_and_jumps_do_not_depend_on_the_block_size() {
    let n = 48000;
    let x = sine(1000.0, 0.25, SR, n);
    let sweep: Vec<f32> = (0..n).map(|i| 200.0 * 40f32.powf(i as f32 / n as f32)).collect();
    let jump: Vec<f32> = (0..n).map(|i| if i < n / 2 { 200.0 } else { 8000.0 }).collect();
    for lane in [sweep, jump] {
        for (name, p) in [("eq", "freq"), ("filter", "cutoff")] {
            let out = |block: usize| {
                let mut d = dev(name, &[]);
                let k = id(d.as_ref(), p);
                run_with(d.as_mut(), &x, SR, &Run { block, lanes: &[(k, lane.clone())], ..Run::default() })
            };
            assert!(out(7) == out(256), "{name}.{p}: the output depends on the block size");
        }
    }
}

#[test]
fn a_jump_in_a_lane_is_smoothed() {
    // gain 0 -> -40 dB in one frame of a lane: a 1.5 ms one-pole (on the dB value), not a step.
    // DC in, so the output is the gain; a step would be 0.99 in one frame, the one-pole's first
    // move is 0.55 dB (0.06)
    let n = 9600;
    let mut d = dev("gain", &[]);
    let k = id(d.as_ref(), "db");
    let lane: Vec<f32> = (0..n).map(|i| if i < 4800 { 0.0 } else { -40.0 }).collect();
    let y = run_with(d.as_mut(), &[vec![1.0; n], vec![1.0; n]], SR, &Run { lanes: &[(k, lane)], ..Run::default() });
    let st = max_step(&y[0]);
    assert!(st < 0.07, "largest step {st}");
    // and it lands on the new value within 10 ms
    assert!((y[0][4800 + 480] - 0.01).abs() < 0.002, "{}", y[0][4800 + 480]);
}

#[test]
fn set_values_from_a_knob_drag_keep_the_value_moving() {
    // a drag sends a value every 33 ms (30 Hz). Each value after the first ramps over 1.3 times
    // the gap, so the gain never stops between two values (a 10 ms ramp stopped for 23 ms of
    // every 33 and made the zipper sidebands). The first value of a drag ramps over the default
    // 20 ms, as there is no gap yet. DC in: the output is the gain.
    let n = 48000;
    let mut d = dev("gain", &[]);
    let k = id(d.as_ref(), "db");
    let sets: Vec<(usize, u32, f64)> = (0..30).map(|j| (j * 1600, k, -(j as f64) * 40.0 / 29.0)).collect();
    let y = run_with(d.as_mut(), &[vec![1.0; n], vec![1.0; n]], SR, &Run { sets: &sets, block: 64, ..Run::default() });
    let still = (2 * 1600..29 * 1600).filter(|&i| y[0][i] == y[0][i - 1]).count();
    assert_eq!(still, 0, "{still} frames where the gain stood still during the drag");
}

// --------------------------------------------------------------------------- switch clicks

/// The largest step between two samples after `param` goes to `to` at frame 48000, against the
/// largest in the half second before, with a 100 Hz sine at 0.5 in.
fn switch_ratio(name: &str, settings: &[(&str, f64)], param: &str, to: f64) -> f64 {
    let n = 96000;
    let mut d = dev(name, settings);
    let k = id(d.as_ref(), param);
    let x = sine(100.0, 0.5, SR, n);
    let y = run_with(d.as_mut(), &x, SR, &Run { sets: &[(48000, k, to)], ..Run::default() });
    (max_step(&y[0][48000..]) / max_step(&y[0][24000..48000])) as f64
}

#[test]
fn stepped_parameters_cross_fade_instead_of_clicking() {
    // was 27x to 135x; now 0.9x to 2.4x
    for (name, set, param, to) in [
        ("filter", vec![("mode", 0.0), ("cutoff", 1000.0), ("type", 0.0)], "mode", 1.0),
        ("filter", vec![("mode", 0.0), ("cutoff", 1000.0), ("type", 1.0)], "mode", 1.0),
        ("filter", vec![("mode", 0.0), ("cutoff", 1000.0), ("type", 0.0)], "type", 1.0),
        ("filter", vec![("mode", 0.0), ("cutoff", 1000.0), ("type", 0.0)], "mode", 6.0),
        ("comp", vec![("threshold", 0.0)], "lookahead", 5.0),
        ("gate", vec![], "lookahead", 5.0),
        ("sat", vec![("drive", 12.0)], "curve", 2.0),
        ("sat", vec![("drive", 12.0)], "level_match", 0.0),
        ("phaser", vec![], "stages", 12.0),
        ("convolution", vec![], "ir", 4.0),
        ("eq", vec![("mode", 2.0), ("freq", 100.0), ("gain", 12.0)], "mode", 3.0),
        ("eq", vec![("mode", 2.0), ("freq", 100.0), ("gain", 12.0)], "mode", 0.0),
        ("eq", vec![("mode", 0.0), ("freq", 80.0), ("slope", 12.0)], "slope", 48.0),
    ] {
        let r = switch_ratio(name, &set, param, to);
        println!("{name} {set:?} {param} -> {to}: {r:.2}x");
        assert!(r < 2.5, "{name} {set:?} {param} -> {to}: largest step {r:.2}x the tone's");
    }
}

#[test]
fn the_step_gate_ramps_over_half_a_millisecond_at_least() {
    // attack and release 0.1 ms act as 0.5 ms (24 frames): DC in, the output is the gain
    let mut d = dev("stepgate", &[("attack", 0.1), ("release", 0.1)]);
    let y = run(d.as_mut(), &[vec![1.0; 48000], vec![1.0; 48000]], SR);
    let st = max_step(&y[0]);
    assert!(st <= 1.0 / 24.0 + 1e-5, "largest step {st}");
    assert!(st > 1.0 / 25.0, "the gate did not switch: {st}");
}

// ------------------------------------------------------------------------------- the limiter

#[test]
fn the_limiter_does_not_distort_bass() {
    // 50 Hz at -6 dBFS, 6 dB of gain into a -6 dB ceiling (6 dB of limiting): the 25 ms hold
    // keeps the gain still over the cycle. Measured THD+N -147 dB, was -35.7 dB
    let n = 96000;
    for (hz, gain) in [(50.0, 6.0), (50.0, 24.0), (30.0, 6.0), (100.0, 12.0)] {
        let mut d = dev("limiter", &[("gain", gain), ("ceiling", -6.0)]);
        let y = run(d.as_mut(), &sine(hz, 0.5, SR, n), SR);
        let seg = &y[0][48000..96000];
        let t = thd_n_db(seg, hz, SR);
        let lvl = db(tone_amp(seg, hz, SR));
        println!("limiter {hz} Hz gain {gain}: THD+N {t:.1} dB, level {lvl:.2} dBFS");
        assert!(t < -60.0, "{hz} Hz gain {gain}: THD+N {t:.1} dB");
        // and the ceiling holds: the limiter aims 0.25 dB under -6 dB
        assert!(lvl < -6.2 && lvl > -6.3, "{hz} Hz gain {gain}: {lvl:.2} dBFS");
        assert!(true_peak_between(&y, 48000, 90000) <= db_to_amp(-6.0), "{hz} Hz gain {gain}: true peak over the ceiling");
    }
}

fn db_to_amp(d: f64) -> f32 {
    10f64.powf(d / 20.0) as f32
}

// ---------------------------------------------------------------------------------- the delay

#[test]
fn a_delay_time_sweep_keeps_its_level() {
    // 1/4 to 1/2 beat over 1 s at 120 BPM, wet only: the level in 5 ms windows stays within
    // 0.5 dB of a steady tone's (it dropped to -14 dB under it while the delay chased the target)
    let n = 4 * 48000;
    let mut d = dev("delay", &[("time", 0.25), ("feedback", 0.0), ("wet", 1.0), ("lowcut", 20.0), ("highcut", 20000.0)]);
    let k = id(d.as_ref(), "time");
    let lane: Vec<f32> = (0..n).map(|i| (0.25 * 2f64.powf(((i as f64 - 48000.0) / 48000.0).clamp(0.0, 1.0))) as f32).collect();
    let x = sine(1000.0, 0.25, SR, n);
    let y = run_with(d.as_mut(), &x, SR, &Run { lanes: &[(k, lane)], ..Run::default() });
    let steady = db(rms(&y[0][24000..48000]));
    for w in (48000..2 * 48000).step_by(240) {
        let l = db(rms(&y[0][w..w + 240]));
        assert!((l - steady).abs() < 0.5, "window at {w}: {l:.2} dB, steady {steady:.2} dB");
    }
    // once still, the delay lands on a whole frame (1/2 beat = 12000 frames): the output is the
    // one of a delay that was set to 1/2 beat all along
    let mut still = dev("delay", &[("time", 0.5), ("feedback", 0.0), ("wet", 1.0), ("lowcut", 20.0), ("highcut", 20000.0)]);
    let z = run(still.as_mut(), &x, SR);
    for i in 3 * 48000..n {
        assert!((y[0][i] - z[0][i]).abs() < 1e-6, "frame {i}: {} against {}", y[0][i], z[0][i]);
    }
}

// ------------------------------------------------------------------------------- level match

#[test]
fn one_huge_sample_does_not_upset_the_level_match() {
    // a sine at 0.1 with one sample of 1000 in it: 1.5 s later the level is within 0.5 dB of the
    // same sine without it (the level-match followers took seconds to forget the sample: the ott
    // was 2.9 dB low at its default depth and 8.7 dB low at depth 1, for 3 s).
    let n = 3 * 48000;
    for (name, set) in [
        ("sat", vec![("drive", 12.0)]),
        ("ott", vec![("depth", 0.0)]),
        ("ott", vec![("depth", 0.35)]),
        ("ott", vec![("depth", 1.0)]),
    ] {
        let clean = sine(1000.0, 0.1, SR, n);
        let mut hit = clean.clone();
        hit[0][24000] = 1000.0;
        hit[1][24000] = 1000.0;
        let a = run(dev(name, &set).as_mut(), &clean, SR);
        let b = run(dev(name, &set).as_mut(), &hit, SR);
        let from = 24000 + 72000;
        let diff = db(rms(&b[0][from..]) / rms(&a[0][from..]));
        println!("{name}: 1.5 s after the sample the level differs by {diff:+.3} dB");
        assert!(diff.abs() < 0.5, "{name}: {diff:+.2} dB");
    }
}

// ------------------------------------------------------------------------------ interpolation

#[test]
fn the_lagrange_read_keeps_the_treble_between_samples() {
    // a delay line read half a frame between samples, as the chorus, flanger and tape do: the
    // loss at 10 and 15 kHz (linear: 2.0 and 5.1 dB, Catmull-Rom: 0.5 and 2.5 dB)
    for (hz, most) in [(1000.0, 0.01), (10000.0, 0.2), (15000.0, 1.5)] {
        let n = 4800;
        let x = sine(hz, 1.0, SR, n);
        let mut r = Ring::new(64);
        let mut y = vec![0f32; n];
        for i in 0..n {
            r.push(x[0][i]);
            y[i] = r.read_lag6(10.5);
        }
        let loss = -db(tone_amp(&y[480..], hz, SR) / tone_amp(&x[0][480..], hz, SR));
        println!("{hz} Hz half a frame between samples: -{loss:.3} dB");
        assert!(loss < most, "{hz} Hz: -{loss:.2} dB");
    }
    // a whole number of frames reads the sample itself
    let mut r = Ring::new(16);
    for i in 0..16 {
        r.push(i as f32);
    }
    assert_eq!(r.read_lag6(4.0), 11.0);
}
