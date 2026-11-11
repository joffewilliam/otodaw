//! Filter, delay and reverb: responses, timing, tails, level.

use dsp::testutil::*;
use dsp::{DelayFx, FilterFx, ReverbFx};
use engine::device::{Device, Tail};

const SR: f64 = 48000.0;

fn gain_at(dev: &mut dyn Device, f: f64) -> f64 {
    let n = (SR * 0.6) as usize;
    dev.prepare(SR, 4096);
    let x = sine(f, 0.1, SR, n);
    let y = run(dev, &x, SR);
    db(tone_amp(&y[0][n / 2..], f, SR) / 0.1)
}

/// The bilinear-mapped analog Butterworth curve: wn = tan(pi f / sr) / tan(pi fc / sr).
fn wn(f: f64, fc: f64) -> f64 {
    wn_at(f, fc, SR)
}

fn wn_at(f: f64, fc: f64, sr: f64) -> f64 {
    (std::f64::consts::PI * f / sr).tan() / (std::f64::consts::PI * fc / sr).tan()
}

#[test]
fn filter_modes_follow_butterworth_at_zero_resonance() {
    let fc = 1000.0;
    for (mode, order, kind) in [(0.0, 4, "lp"), (3.0, 2, "lp"), (1.0, 4, "hp"), (4.0, 2, "hp")] {
        let mut f = FilterFx::new().with(&[("mode", mode), ("cutoff", fc), ("res", 0.0), ("type", 1.0)]);
        for r in [0.1, 0.25, 0.5, 0.8, 1.0, 1.25, 2.0, 4.0] {
            let fq = fc * r;
            // the filter runs at twice the rate
            let w = wn_at(fq, fc, 2.0 * SR);
            let want = if kind == "lp" { -10.0 * (1.0 + w.powi(2 * order)).log10() } else { -10.0 * (1.0 + w.powi(-2 * order)).log10() };
            let got = gain_at(&mut f, fq);
            if want > -70.0 {
                assert!((got - want).abs() < 0.5, "mode {mode} at {fq} Hz: got {got:.2} want {want:.2}");
            }
        }
    }
    // band-pass: 0 dB at the cutoff, falling both sides; notch: deep at the cutoff
    for mode in [2.0, 5.0] {
        let mut f = FilterFx::new().with(&[("mode", mode), ("cutoff", fc), ("res", 0.0), ("type", 1.0)]);
        let c = gain_at(&mut f, fc);
        assert!(c.abs() < 0.2, "bp {mode} centre {c}");
        assert!(gain_at(&mut f, 100.0) < -6.0 && gain_at(&mut f, 10000.0) < -6.0);
    }
    for mode in [6.0, 7.0] {
        let mut f = FilterFx::new().with(&[("mode", mode), ("cutoff", fc), ("res", 0.0), ("type", 1.0)]);
        assert!(gain_at(&mut f, fc) < -50.0, "notch {mode}");
        assert!(gain_at(&mut f, 100.0).abs() < 1.5);
    }
}

#[test]
fn filter_resonance_peaks() {
    let mut f = FilterFx::new().with(&[("mode", 3.0), ("cutoff", 1000.0), ("res", 0.4), ("type", 1.0)]);
    let p12 = (800..1300).step_by(25).map(|hz| gain_at(&mut f, hz as f64)).fold(-99.0, f64::max);
    let mut f = FilterFx::new().with(&[("mode", 0.0), ("cutoff", 1000.0), ("res", 0.4), ("type", 1.0)]);
    let p24 = (800..1300).step_by(25).map(|hz| gain_at(&mut f, hz as f64)).fold(-99.0, f64::max);
    println!("resonance 0.4 peaks: 12 dB low-pass {p12:.1} dB, 24 dB low-pass {p24:.1} dB");
    assert!(p12 > 7.0 && p12 < 11.0, "{p12}");
    assert!(p24 > 3.0 && p24 < 6.5, "{p24}");
}

#[test]
fn filter_fast_sweep_is_stable() {
    // the Python test: a res 0.4 low-pass (24 dB) swept 200 Hz - 12.8 kHz at 8 Hz on noise may
    // not peak more than 6 dB over the input; the 12 dB one has a 9 dB resonance of its own
    for (mode, limit, ty) in [(0.0, 6.0, 1.0), (3.0, 12.0, 1.0), (0.0, 6.0, 0.0), (3.0, 12.0, 0.0), (1.0, 12.0, 0.0), (2.0, 12.0, 0.0)] {
        let mut f = FilterFx::new().with(&[("mode", mode), ("cutoff", 1000.0), ("res", 0.4), ("type", ty)]);
        f.prepare(SR, 4096);
        let n = SR as usize * 2;
        let x = noise(0.2, 9, n);
        let sweep: Vec<f32> = (0..n).map(|i| 200.0 * 2f32.powf(6.0 * (0.5 + 0.5 * (2.0 * std::f32::consts::PI * 8.0 * i as f32 / SR as f32).sin()))).collect();
        let y = run_with(&mut f, &x, SR, &Run { lanes: &[(1, sweep)], ..Run::default() });
        assert!(all_finite(&y));
        let pk = db(peak(&y[0]) as f64) - db(peak(&x[0]) as f64);
        println!("mode {mode} type {ty} res 0.4 swept 200 Hz - 12.8 kHz at 8 Hz on noise: peak change {pk:+.1} dB");
        assert!(pk < limit, "mode {mode} type {ty}: {pk}");
    }
}

/// The gain (dB) of the Python filter (Pedalboard's ladder) measured with sines at 0.01 amplitude:
/// `(mode, cutoff, res, [(Hz, dB)])`, 48 kHz. The ladder type must stay within 1 dB of every point.
const PYTHON_FILTER: &[(f64, f64, f64, &[(f64, f64)])] = &[
    (0.0, 1000.0, 0.0, &[(100.0, 0.29), (635.0, -1.71), (800.0, -4.21), (1008.0, -8.11), (1270.0, -13.11), (1600.0, -18.81), (2016.0, -25.11), (3200.0, -39.21)]),
    (0.0, 1000.0, 0.2, &[(100.0, -1.01), (635.0, 1.79), (800.0, 0.59), (1008.0, -4.01), (1270.0, -9.91), (1600.0, -16.21)]),
    (0.0, 1000.0, 0.4, &[(100.0, -1.71), (635.0, 2.99), (800.0, 4.99), (1008.0, 0.29), (1270.0, -7.21), (1600.0, -14.11), (2016.0, -20.91)]),
];

#[test]
fn ladder_follows_the_python_filter() {
    for &(mode, fc, res, pts) in PYTHON_FILTER {
        let mut f = FilterFx::new().with(&[("mode", mode), ("cutoff", fc), ("res", res)]);
        for &(hz, want) in pts {
            let got = {
                let n = (SR * 0.6) as usize;
                f.prepare(SR, 4096);
                let x = sine(hz, 0.01, SR, n);
                let y = run(&mut f, &x, SR);
                db(tone_amp(&y[0][n / 2..], hz, SR) / 0.01)
            };
            assert!((got - want).abs() < 1.0, "lp res {res} at {hz} Hz: got {got:.2} want {want:.2}");
        }
    }
}

#[test]
fn ladder_high_pass_has_the_python_passband() {
    // Pedalboard: the 24 dB high-pass passes +0.3 dB at any resonance and is -10.8 dB at its
    // cutoff with no resonance
    for res in [0.0, 0.2, 0.4] {
        let mut f = FilterFx::new().with(&[("mode", 1.0), ("cutoff", 1000.0), ("res", res)]);
        let top = gain_at(&mut f, 10000.0);
        assert!((top - 0.3).abs() < 0.8, "hp res {res}: passband {top:.2}");
        let low = gain_at(&mut f, 100.0);
        assert!(low < -30.0, "hp res {res}: 100 Hz only {low:.1} dB down");
    }
    let mut f = FilterFx::new().with(&[("mode", 1.0), ("cutoff", 1000.0), ("res", 0.0)]);
    let at = gain_at(&mut f, 1000.0);
    assert!((at + 10.8).abs() < 1.0, "hp at the cutoff {at:.2}");
}

#[test]
fn ladder_saturates_like_the_python_filter() {
    // Pedalboard, 24 dB low-pass wide open, 100 Hz sine at 0.9: gain -1.0 dB and the third
    // harmonic 26 dB below the fundamental; at 0.01 the gain is +0.25 dB and the harmonic is gone
    let n = SR as usize;
    let measure = |amp: f64| {
        let mut f = FilterFx::new().with(&[("mode", 0.0), ("cutoff", 20000.0), ("res", 0.0)]);
        f.prepare(SR, 4096);
        let x = sine(100.0, amp as f32, SR, n);
        let y = run(&mut f, &x, SR);
        let seg = &y[0][n / 2..];
        (db(tone_amp(seg, 100.0, SR) / amp), db(tone_amp(seg, 300.0, SR) / tone_amp(seg, 100.0, SR)))
    };
    let (g, h3) = measure(0.9);
    assert!((g + 1.0).abs() < 1.0, "gain at 0.9: {g:.2}");
    assert!((h3 + 26.3).abs() < 3.0, "third harmonic at 0.9: {h3:.1}");
    let (g, h3) = measure(0.01);
    assert!((g - 0.25).abs() < 0.8, "gain at 0.01: {g:.2}");
    assert!(h3 < -80.0, "third harmonic at 0.01: {h3:.1}");
}

#[test]
fn filter_types_and_state() {
    // the ladder is the default; the Butterworth filter is type 1; both are saved
    let f = FilterFx::new();
    assert_eq!(f.param(FilterFx::id_of("type").unwrap()), 0.0);
    let a = FilterFx::new().with(&[("mode", 4.0), ("cutoff", 777.0), ("res", 0.3), ("type", 1.0)]);
    let bytes = a.save_state();
    let mut b = FilterFx::new();
    b.load_state(&bytes).unwrap();
    for name in ["mode", "cutoff", "res", "type"] {
        let id = FilterFx::id_of(name).unwrap();
        assert_eq!(a.param(id), b.param(id), "{name}");
    }
    // the two designs differ at the cutoff: the ladder is about -8 dB there, the Butterworth -3 dB
    let mut l = FilterFx::new().with(&[("mode", 0.0), ("cutoff", 1000.0), ("res", 0.0)]);
    let mut s = FilterFx::new().with(&[("mode", 0.0), ("cutoff", 1000.0), ("res", 0.0), ("type", 1.0)]);
    let (gl, gs) = (gain_at(&mut l, 1000.0), gain_at(&mut s, 1000.0));
    assert!((gl + 8.1).abs() < 1.0 && (gs + 3.0).abs() < 0.5, "{gl:.2} {gs:.2}");
    // a state saved before the type parameter existed (three parameters) still loads
    let mut old = a.save_state();
    old.truncate(8 + 3 * 12);
    old[4..8].copy_from_slice(&3u32.to_le_bytes());
    let mut c = FilterFx::new();
    c.load_state(&old).unwrap();
    assert_eq!(c.param(FilterFx::id_of("cutoff").unwrap()), 777.0);
}

#[test]
fn filter_cutoff_move_is_smooth() {
    let mut f = FilterFx::new().with(&[("mode", 0.0), ("cutoff", 8000.0), ("res", 0.0), ("type", 1.0)]);
    f.prepare(SR, 4096);
    let n = SR as usize;
    let x = sine(150.0, 0.5, SR, n);
    let o = Run { sets: &[(n / 2, 1, 200.0)], ..Run::default() };
    let y = run_with(&mut f, &x, SR, &o);
    // a 150 Hz sine at 0.5 steps at most 0.5 * 2 pi 150 / 48000 = 0.0098
    assert!(max_step(&y[0]) < 0.0098 * 1.5, "{}", max_step(&y[0]));
}

fn burst(freq: f64, amp: f32, len: usize, total: usize) -> [Vec<f32>; 2] {
    let mut x = silence(total);
    for i in 0..len {
        // Hann-windowed 1 kHz burst, so the HP/LP in the loop change it very little
        let w = 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / len as f64).cos();
        let v = (amp as f64 * w * (2.0 * std::f64::consts::PI * freq * i as f64 / SR).sin()) as f32;
        x[0][i] = v;
        x[1][i] = v;
    }
    x
}

fn window_peak(x: &[f32], centre: usize, half: usize) -> f32 {
    peak(&x[centre.saturating_sub(half)..(centre + half).min(x.len())])
}

#[test]
fn delay_repeats_on_the_tempo_grid_with_the_set_feedback() {
    // 120 bpm, 1/8 note = 0.5 beat = 0.25 s = 12000 frames
    let mut d = DelayFx::new().with(&[("time", 0.5), ("feedback", 0.5), ("wet", 1.0), ("lowcut", 20.0), ("highcut", 20000.0)]);
    d.prepare(SR, 4096);
    let x = burst(1000.0, 0.5, 480, 60000);
    let y = run_with(&mut d, &x, SR, &Run { bpm: 120.0, ..Run::default() });
    let t = 12000;
    let centre = 240;
    let a: Vec<f32> = (1..=4).map(|k| window_peak(&y[0], centre + k * t, 300)).collect();
    // the burst envelope peaks near its centre: compare repeats
    for k in 1..4 {
        let r = a[k] / a[k - 1];
        assert!((r - 0.5).abs() < 0.03, "repeat {} / {} = {r}", k + 1, k);
    }
    assert!((a[0] - 0.5).abs() < 0.04, "first repeat {}", a[0]);
    // nothing between the repeats
    assert!(window_peak(&y[0], centre + t / 2, 2000) < 0.01);
    // a different tempo moves them: 60 bpm doubles the time
    let mut d = DelayFx::new().with(&[("time", 0.5), ("feedback", 0.0), ("wet", 1.0), ("lowcut", 20.0), ("highcut", 20000.0)]);
    d.prepare(SR, 4096);
    let y = run_with(&mut d, &x, SR, &Run { bpm: 60.0, ..Run::default() });
    assert!(window_peak(&y[0], centre + 24000, 300) > 0.4);
    assert!(window_peak(&y[0], centre + 12000, 1000) < 0.01);
}

/// Gain of a first-order filter (bilinear, as Pedalboard's) at `f` for the corner `fc`.
fn one_pole_db(f: f64, fc: f64, high_pass: bool) -> f64 {
    let r = wn(f, fc);
    let g = if high_pass { r / (1.0 + r * r).sqrt() } else { 1.0 / (1.0 + r * r).sqrt() };
    db(g)
}

#[test]
fn delay_wet_filters_are_first_order() {
    // Python filters the wet once with a 6 dB/oct high-pass and low-pass (Pedalboard's
    // HighpassFilter and LowpassFilter); the delay without feedback shows just that
    let mk = |lowcut: f64, highcut: f64| DelayFx::new().with(&[("time", 0.0625), ("feedback", 0.0), ("wet", 1.0), ("lowcut", lowcut), ("highcut", highcut)]);
    for f in [50.0, 200.0, 800.0] {
        let got = gain_at(&mut mk(200.0, 20000.0), f);
        let want = one_pole_db(f, 200.0, true) + one_pole_db(f, 20000.0, false);
        assert!((got - want).abs() < 0.1, "lowcut 200 Hz at {f} Hz: {got:.2} dB, want {want:.2}");
    }
    for f in [2000.0, 8000.0, 16000.0] {
        let got = gain_at(&mut mk(20.0, 8000.0), f);
        let want = one_pole_db(f, 20.0, true) + one_pole_db(f, 8000.0, false);
        assert!((got - want).abs() < 0.1, "highcut 8 kHz at {f} Hz: {got:.2} dB, want {want:.2}");
    }
    // the slope is 6 dB per octave well above the corner: an octave up from 8 kHz-ish, 2 kHz cut
    let a = gain_at(&mut mk(20.0, 1000.0), 4000.0);
    let b = gain_at(&mut mk(20.0, 1000.0), 8000.0);
    assert!((a - b - 6.0).abs() < 1.0, "slope {:.2} dB per octave", a - b);
}

#[test]
fn delay_filters_the_wet_once_and_not_in_the_loop() {
    // highcut at 2 kHz, feedback 0.5: every repeat is the previous one times 0.5, and all of them
    // get the same filter once, so an 8 kHz burst is lower than a 500 Hz one by the filter's
    // gain (about 13 dB) in every repeat, not more with each repeat
    let mk = |hz: f64| {
        let mut d = DelayFx::new().with(&[("time", 0.5), ("feedback", 0.5), ("wet", 1.0), ("lowcut", 20.0), ("highcut", 2000.0)]);
        d.prepare(SR, 4096);
        let x = burst(hz, 0.5, 960, 60000);
        let y = run_with(&mut d, &x, SR, &Run::default());
        let a1 = window_peak(&y[0], 480 + 12000, 500);
        let a2 = window_peak(&y[0], 480 + 24000, 500);
        let a3 = window_peak(&y[0], 480 + 36000, 500);
        (a1, a2 / a1, a3 / a1)
    };
    let (lo1, lo2, lo3) = mk(500.0);
    let (hi1, hi2, hi3) = mk(8000.0);
    assert!((lo2 - 0.5).abs() < 0.03 && (lo3 - 0.25).abs() < 0.03, "500 Hz repeats {lo2} {lo3}");
    assert!((hi2 - 0.5).abs() < 0.03 && (hi3 - 0.25).abs() < 0.03, "8 kHz repeats {hi2} {hi3}");
    let want = one_pole_db(8000.0, 2000.0, false) - one_pole_db(500.0, 2000.0, false);
    let got = db((hi1 / lo1) as f64);
    assert!((got - want).abs() < 1.0, "8 kHz against 500 Hz in the first repeat: {got:.1} dB, want {want:.1}");
}

#[test]
fn delay_repeats_are_whole_frames_cut_down_like_pedalboard() {
    // Pedalboard's delay: floor(seconds as f32 * rate). 133 bpm, half a beat: 10827.07 frames.
    // 100 bpm, three quarters of a beat: 0.45 s, which is 21599.9994 as f32, so 21599 and not 21600.
    for (bpm, beats, frames) in [(133.0, 0.5, 10827usize), (100.0, 0.75, 21599)] {
        let mut d = DelayFx::new().with(&[("time", beats), ("feedback", 0.5), ("wet", 1.0), ("lowcut", 20.0), ("highcut", 20000.0)]);
        d.prepare(SR, 4096);
        let x = impulse(frames * 2 + 400, 100, 0.5);
        let y = run_with(&mut d, &x, SR, &Run { bpm, ..Run::default() });
        let at = |lo: usize, hi: usize| (lo..hi).max_by(|&a, &b| y[0][a].abs().total_cmp(&y[0][b].abs())).unwrap();
        assert_eq!(at(101, 100 + frames + 200), 100 + frames, "first repeat at {bpm} bpm");
        // the loop is exactly one delay long: the second repeat at twice the time, half the size
        assert_eq!(at(101 + frames + 200, 100 + 2 * frames + 200), 100 + 2 * frames, "second repeat at {bpm} bpm");
        let r = y[0][100 + 2 * frames] / y[0][100 + frames];
        assert!((r - 0.5).abs() < 0.01, "second / first {r}");
    }
}

#[test]
fn delay_ping_pong_alternates_sides() {
    let mut d = DelayFx::new().with(&[("time", 0.5), ("feedback", 0.6), ("wet", 1.0), ("pingpong", 1.0), ("lowcut", 20.0), ("highcut", 20000.0)]);
    d.prepare(SR, 4096);
    let mut x = burst(1000.0, 0.5, 480, 60000);
    x[1].iter_mut().for_each(|v| *v = 0.0); // only the left side plays
    let y = run(&mut d, &x, SR);
    let t = 12000;
    let w = |ch: usize, k: usize| window_peak(&y[ch], 240 + k * t, 300);
    assert!(w(0, 1) > 0.1 && w(1, 1) < 0.01, "first repeat left: {} {}", w(0, 1), w(1, 1));
    assert!(w(1, 2) > 0.05 && w(0, 2) < 0.01, "second repeat right: {} {}", w(0, 2), w(1, 2));
    assert!(w(0, 3) > 0.02 && w(1, 3) < 0.01, "third repeat left");
}

#[test]
fn delay_tail_covers_the_repeats() {
    let mut d = DelayFx::new().with(&[("time", 0.25), ("feedback", 0.6), ("wet", 1.0)]);
    d.prepare(SR, 4096);
    let Tail::Frames(tail) = d.tail() else { panic!("tail") };
    let x = burst(1000.0, 0.5, 480, 480 + tail as usize + 48000);
    let y = run_with(&mut d, &x, SR, &Run { bpm: 120.0, ..Run::default() });
    let after = &y[0][480 + tail as usize..];
    assert!(db(peak(after) as f64) < -50.0, "{} dB after the reported tail ({tail} frames)", db(peak(after) as f64));
}

#[test]
fn delay_time_change_does_not_click() {
    let mut d = DelayFx::new().with(&[("time", 0.5), ("feedback", 0.4), ("wet", 1.0)]);
    d.prepare(SR, 4096);
    let n = SR as usize * 2;
    let x = sine(220.0, 0.3, SR, n);
    let y = run_with(&mut d, &x, SR, &Run { sets: &[(SR as usize, 0, 1.0)], ..Run::default() });
    // slides read a different part of the sine at a different rate; no step larger than the tone's own (x1.3 for the bend)
    // the echo of a 220 Hz sine at 0.3, up to 0.5 with the repeats, may not step more than its own slope
    assert!(max_step(&y[0]) < 0.5 * 2.0 * std::f32::consts::PI * 220.0 / SR as f32 * 1.2, "{}", max_step(&y[0]));
}

// ---------------------------------------------------------------------------------- reverb

// Level, decay time and impulse response against the Python reverb: tests/reverb.rs.

#[test]
fn reverb_damping_darkens_the_tail() {
    let mk = |damp: f64| {
        let mut r = ReverbFx::new().with(&[("size", 0.5), ("damping", damp), ("wet", 1.0), ("predelay", 0.0), ("highcut", 20000.0)]);
        r.prepare(SR, 4096);
        let n = SR as usize * 4;
        let y = run(&mut r, &impulse(n, 0, 0.5), SR);
        // the second half second of the tail: high band (above 4 kHz, by a difference filter)
        let seg = &y[0][SR as usize..SR as usize * 3 / 2];
        let hi: f64 = seg.windows(2).map(|w| ((w[1] - w[0]) as f64).powi(2)).sum();
        let all: f64 = seg.iter().map(|&v| (v as f64).powi(2)).sum();
        hi / all
    };
    assert!(mk(1.0) < mk(0.2) * 0.5, "damping 1 {} damping 0.2 {}", mk(1.0), mk(0.2));
}

#[test]
fn reverb_predelay_and_width() {
    let mut r = ReverbFx::new().with(&[("predelay", 100.0), ("wet", 1.0), ("lowcut", 80.0), ("highcut", 20000.0)]);
    r.prepare(SR, 4096);
    let y = run(&mut r, &impulse(24000, 0, 0.5), SR);
    let first = y[0].iter().position(|v| v.abs() > 1e-4).unwrap();
    assert!(first >= 4800 - 5, "first sound at {first}, predelay 100 ms = 4800");
    let mut r = ReverbFx::new().with(&[("width", 0.0), ("wet", 1.0)]);
    r.prepare(SR, 4096);
    let y = run(&mut r, &noise(0.3, 2, 20000), SR);
    let d = y[0].iter().zip(&y[1]).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
    assert!(d < 1e-5, "width 0 should be mono: {d}");
}

#[test]
fn reverb_is_stable_under_loud_input_and_its_tail_is_reported() {
    let mut r = ReverbFx::new().with(&[("size", 0.85), ("damping", 0.2), ("wet", 1.0)]);
    r.prepare(SR, 4096);
    let n = SR as usize * 5;
    let y = run(&mut r, &noise(1.0, 8, n), SR);
    assert!(all_finite(&y));
    assert!(peak(&y[0]) < 4.0, "{}", peak(&y[0]));
    let mut r = ReverbFx::new().with(&[("size", 0.85), ("damping", 0.2), ("wet", 1.0), ("predelay", 10.0)]);
    r.prepare(SR, 4096);
    let Tail::Frames(tail) = r.tail() else { panic!() };
    let m = tail as usize + SR as usize * 2;
    let y = run(&mut r, &impulse(m, 0, 0.5), SR);
    let after = peak(&y[0][tail as usize..]) as f64;
    // 60 dB under the impulse (0.5 -> -6 dB) plus the first reflections' build-up
    assert!(db(after) < -6.0 - 55.0, "level after the reported tail: {} dB", db(after));
}
