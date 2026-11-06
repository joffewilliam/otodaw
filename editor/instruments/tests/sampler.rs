//! Sampler: pitch accuracy, pitch-up quality against linear reading, glide, loop crossfade,
//! click-free stealing, key map (velocity layers, round robin), slice mode on real loops, state,
//! and no NaN or denormal output.
//!
//! Run: cargo test -p music-instruments --test sampler -- --nocapture (prints the measurements)

mod common;

use common::*;
use engine::Device;
use instruments::sampler::p;
use instruments::{DetectOptions, Interp, SampleBuf, Sampler, Slice, Zone};
use std::sync::Arc;

const SR: f64 = 48000.0;

#[test]
fn pitch_is_within_a_cent_across_the_keyboard() {
    let src = sine_sample(SR, 440.0, 1.0);
    let mut worst = 0f64;
    for key in (21u8..=108).step_by(3) {
        for interp in [Interp::Sinc, Interp::Linear] {
            let mut s = Sampler::with_sample(src.clone(), 69.0);
            s.set_param(p::INTERP, if interp == Interp::Sinc { 1.0 } else { 0.0 });
            let n = 24000;
            let out = render(&mut s, SR, 256, 4000 + n, &Script::new().on(0, key, 1.0, 1));
            let want = 440.0 * 2f64.powf((key as f64 - 69.0) / 12.0);
            let f = measure_freq(&out[0][4000..], SR, want);
            let c = cents(f, want).abs();
            worst = worst.max(c);
            assert!(c < 1.0, "key {key} {interp:?}: {f:.4} Hz, want {want:.4} ({c:.3} cents)");
        }
    }
    println!("sampler pitch: worst error {worst:.4} cents over keys 21..108");
}

#[test]
fn fractional_root_and_tuning_are_exact() {
    let src = sine_sample(SR, 440.0, 1.0);
    // the sample is A4; tell the sampler it sounds 30 cents sharp of A4 and tune +7 cents
    let mut s = Sampler::new();
    s.set_zones(vec![Zone::new(src, 69.3)]);
    s.set_param(p::FINE, 7.0);
    let out = render(&mut s, SR, 128, 30000, &Script::new().on(0, 69, 1.0, 1));
    let want = 440.0 * 2f64.powf((-0.3 + 0.07) / 12.0);
    let f = measure_freq(&out[0][6000..], SR, want);
    assert!(cents(f, want).abs() < 0.2, "{f} vs {want}");
}

/// Share of energy (dB) that is not at a harmonic of f0: aliasing and other junk.
fn non_harmonic_db(x: &[f32], f0: f64) -> f64 {
    let n = 1 << 16;
    let sp = spectrum(x, n);
    let bin = SR / n as f64;
    let (mut harm, mut junk) = (0f64, 0f64);
    for (k, &e) in sp.iter().enumerate().skip(4) {
        let f = k as f64 * bin;
        let h = (f / f0).round();
        if h >= 1.0 && (f - h * f0).abs() <= 6.0 * bin {
            harm += e;
        } else {
            junk += e;
        }
    }
    10.0 * (junk / harm).log10()
}

#[test]
fn pitching_up_does_not_alias() {
    // a saw with harmonics up to 0.45 of the rate: any pitch-up without filtering folds them back
    let src = saw_sample(SR, 1000.0, 10.0);
    // 37 cents of fine tune keep the ratios off whole numbers, where aliases would land on
    // harmonics and hide
    println!("sampler pitch-up, energy not at harmonics (dB below the harmonics):");
    println!("  semitones   sinc      linear");
    for semis in [3u8, 7, 12, 19, 24, 31] {
        let mut row = vec![];
        for interp in [1.0, 0.0] {
            let mut s = Sampler::with_sample(src.clone(), 60.0);
            s.set_param(p::INTERP, interp);
            s.set_param(p::FINE, 37.0);
            let out = render(&mut s, SR, 256, 8000 + (1 << 16), &Script::new().on(0, 60 + semis, 1.0, 1));
            let f0 = 1000.0 * 2f64.powf((semis as f64 + 0.37) / 12.0);
            row.push(non_harmonic_db(&out[0][8000..], f0));
        }
        println!("  +{semis}.37{:<6} {:<9.1} {:.1}", "", row[0], row[1]);
        assert!(row[0] < -80.0, "+{semis} st: sinc leaves {:.1} dB of aliasing", row[0]);
        assert!(row[0] < row[1] - 20.0, "+{semis} st: sinc {:.1} dB is not much better than linear {:.1} dB", row[0], row[1]);
    }
}

#[test]
fn pitching_down_keeps_the_signal_clean() {
    let src = saw_sample(SR, 2000.0, 2.0);
    for semis in [5u8, 12, 24] {
        let mut s = Sampler::with_sample(src.clone(), 72.0);
        let out = render(&mut s, SR, 256, 8000 + (1 << 16), &Script::new().on(0, 72 - semis, 1.0, 1));
        let f0 = 2000.0 * 2f64.powf(-(semis as f64) / 12.0);
        let d = non_harmonic_db(&out[0][8000..], f0);
        println!("sampler pitch-down -{semis} st: {d:.1} dB not at harmonics");
        assert!(d < -80.0, "-{semis}: {d:.1} dB");
    }
}

#[test]
fn mono_legato_glides_without_restarting() {
    let src = sine_sample(SR, 440.0, 4.0);
    let mut s = Sampler::with_sample(src, 69.0);
    s.set_param(p::MONO, 1.0);
    s.set_param(p::GLIDE, 100.0);
    // 57 held, 69 on top of it after 0.5 s: glide up over 100 ms
    let sc = Script::new().on(0, 57, 1.0, 1).on(24000, 69, 1.0, 2).off(26000, 57, 1);
    let out = render(&mut s, SR, 200, 48000, &sc);
    let f_before = measure_freq(&out[0][12000..24000], SR, 220.0);
    let f_after = measure_freq(&out[0][30000..48000], SR, 440.0);
    assert!(cents(f_before, 220.0).abs() < 1.0, "{f_before}");
    assert!(cents(f_after, 440.0).abs() < 1.0, "{f_after}");
    // in the middle of the glide the pitch is between (zero-crossing estimate)
    let mid = &out[0][24000 + 2000..24000 + 2960];
    let zc = mid.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count() as f64 / (960.0 / SR);
    assert!(zc > 240.0 && zc < 420.0, "mid-glide pitch {zc} Hz");
    // no restart: no click at the new note
    let step = max_step(&out[0][23000..27000]);
    assert!(step < 0.06, "step at the legato note {step}");
}

#[test]
fn loop_crossfade_hides_the_seam() {
    // a sine with a loop that cuts mid-cycle: without a crossfade the seam jumps
    let src = sine_sample(SR, 441.3, 1.0);
    let run = |xfade: f64| {
        let mut s = Sampler::with_sample(src.clone(), 69.0);
        s.set_param(p::LOOP, 1.0);
        s.set_param(p::LOOP_START, 0.3013);
        s.set_param(p::LOOP_END, 0.7071);
        s.set_param(p::XFADE, xfade);
        // key 69 + a little, so the read is fractional
        render(&mut s, SR, 256, 4 * 48000, &Script::new().on(0, 69, 1.0, 1))
    };
    let hard = run(0.0);
    let soft = run(30.0);
    // the sound keeps going for 4 s on a 1 s sample
    assert!(rms(&soft[0][3 * 48000..]) > 0.3);
    let normal = 0.5 * 2.0 * std::f32::consts::PI * 441.3 / SR as f32;
    let hs = max_step(&hard[0][1000..]);
    let ss = max_step(&soft[0][1000..]);
    println!("loop seam: max step {hs:.4} without crossfade, {ss:.4} with 30 ms (a clean sine steps {normal:.4})");
    assert!(hs > 3.0 * normal, "the test loop should click without a crossfade ({hs})");
    assert!(ss < 1.3 * normal, "crossfaded loop steps {ss}, clean {normal}");
}

#[test]
fn ping_pong_loop_and_reverse_play() {
    let src = saw_sample(SR, 200.0, 0.5);
    let mut s = Sampler::with_sample(src.clone(), 60.0);
    s.set_param(p::LOOP, 2.0);
    let out = render(&mut s, SR, 256, 3 * 48000, &Script::new().on(0, 60, 1.0, 1));
    assert!(rms(&out[0][2 * 48000..]) > 0.1, "ping-pong keeps playing");
    // reverse at the recorded pitch is the sample backwards, frame for frame
    let mut s = Sampler::with_sample(src.clone(), 60.0);
    s.set_param(p::REVERSE, 1.0);
    s.set_param(p::ATTACK, 0.0);
    let out = render(&mut s, SR, 256, 24000, &Script::new().on(0, 60, 1.0, 1));
    let d = src.data(0);
    let n = d.len();
    for k in 0..20000 {
        assert!((out[0][k] - d[n - 1 - k]).abs() < 1e-6, "frame {k}");
    }
}

#[test]
fn stealing_does_not_click() {
    let src = sine_sample(SR, 220.0, 3.0);
    let mut s = Sampler::with_sample(src, 57.0);
    s.set_param(p::VOICES, 2.0);
    s.set_param(p::RELEASE, 200.0);
    let mut sc = Script::new();
    // two held notes, then four more: each steals the oldest
    sc = sc.on(0, 57, 0.8, 1).on(100, 64, 0.8, 2);
    for k in 0..4u32 {
        sc = sc.on(12000 + k as usize * 6007, 60 + k as u8, 0.8, 10 + k);
    }
    let out = render(&mut s, SR, 128, 48000, &sc);
    let step = max_step(&out[0][..]);
    // a hard cut of a 0.4-amplitude voice would step up to 0.4
    let clean = 2.0 * 0.4 * 2.0 * std::f32::consts::PI * 330.0 / SR as f32;
    println!("sampler stealing: max step {step:.4} (two clean voices step up to about {clean:.4})");
    assert!(step < 1.5 * clean, "step {step}");
    // never more than the limit plus the fading voices
    let late = rms(&out[0][40000..]);
    assert!(late > 0.1 && late < 0.6, "level after steals {late}");
}

#[test]
fn velocity_layers_and_round_robin() {
    let lo = sine_sample(SR, 440.0, 1.0);
    let hi = sine_sample(SR, 880.0, 1.0);
    let alt = sine_sample(SR, 660.0, 1.0);
    let mut s = Sampler::new();
    // soft: 440 Hz sample; loud: alternate 880 and 660 (all mapped as root 69)
    s.set_zones(vec![
        Zone::new(lo, 69.0).vels(0.0, 0.5),
        Zone::new(hi, 69.0).vels(0.5001, 1.0).rr(0),
        Zone::new(alt, 69.0).vels(0.5001, 1.0).rr(1),
    ]);
    let sc = Script::new().on(0, 69, 0.3, 1).off(9000, 69, 1).on(10000, 69, 0.9, 2).off(19000, 69, 2).on(20000, 69, 0.9, 3).off(29000, 69, 3).on(30000, 69, 0.9, 4);
    let out = render(&mut s, SR, 256, 40000, &sc);
    let f = |a: usize, guess: f64| measure_freq(&out[0][a..a + 6000], SR, guess);
    assert!(cents(f(1000, 440.0), 440.0).abs() < 2.0);
    assert!(cents(f(11000, 880.0), 880.0).abs() < 2.0);
    assert!(cents(f(21000, 660.0), 660.0).abs() < 2.0);
    assert!(cents(f(31000, 880.0), 880.0).abs() < 2.0);
}

#[test]
fn key_ranges_pick_the_nearest_zone() {
    let a = sine_sample(SR, 220.0, 1.0);
    let b = sine_sample(SR, 880.0, 1.0);
    let mut s = Sampler::new();
    s.set_zones(vec![Zone::new(a, 57.0).keys(0, 63), Zone::new(b, 81.0).keys(64, 127)]);
    let out = render(&mut s, SR, 256, 10000, &Script::new().on(0, 60, 1.0, 1).on(0, 84, 1.0, 2));
    let f1 = measure_freq(&out[0][2000..10000], SR, 261.63);
    let f2 = measure_freq(&out[0][2000..10000], SR, 1046.5);
    assert!(cents(f1, 261.6256).abs() < 1.0 && cents(f2, 1046.502).abs() < 1.0, "{f1} {f2}");
}

fn load(rel: &str) -> Option<Arc<SampleBuf>> {
    let p = libs().join(rel);
    match SampleBuf::read_wav(&p) {
        Ok(b) => Some(Arc::new(b)),
        Err(e) => {
            panic!("sample library file missing ({e}); these tests need D:\\New folder\\tools\\music\\libs or PAPERWING_MUSIC_TOOLS")
        }
    }
}

#[test]
fn slice_detection_finds_placed_drum_hits_exactly() {
    // a loop built from real one-shots at known frames, hats quiet under the kick tail
    let kick = load(r"edmprod\edm_starter\1. Samples\1. Drums\Kick 1.wav").unwrap();
    let clap = load(r"edmprod\edm_starter\1. Samples\1. Drums\Clap 1.wav").unwrap();
    let hat = load(r"edmprod\edm_starter\1. Samples\1. Drums\Hat 1.wav").unwrap();
    let sr = kick.rate;
    let beat = (sr * 60.0 / 140.0) as usize;
    let n = beat * 8;
    let mut x = vec![0f32; n];
    let mut truth = vec![];
    let mut place = |s: &SampleBuf, at: usize, g: f32, truth: &mut Vec<usize>| {
        // a 5 ms fade at the end, as a mix would have, so a cut-off tail isn't a hit
        let d = s.data(0);
        let fade = (s.rate * 0.005) as usize;
        for (k, v) in d.iter().enumerate() {
            let f = ((d.len() - k) as f32 / fade as f32).min(1.0);
            if at + k < n {
                x[at + k] += v * g * f;
            }
        }
        truth.push(at);
    };
    for b in 0..8 {
        if b % 2 == 0 {
            place(&kick, b * beat, 1.0, &mut truth);
        } else {
            place(&clap, b * beat, 0.8, &mut truth);
        }
        // off-beat hats at -14 dB, one swung late
        let swing = if b == 5 { beat / 12 } else { 0 };
        place(&hat, b * beat + beat / 2 + swing, 0.2, &mut truth);
    }
    truth.sort_unstable();
    let buf = SampleBuf::mono(x, sr);
    let got = instruments::slices::detect(&buf, &DetectOptions::default());
    println!("placed hits {}, found {}", truth.len(), got.len());
    assert_eq!(got.len(), truth.len(), "found {got:?}\nwanted {truth:?}");
    let tol = (sr * 0.002) as i64;
    for (g, t) in got.iter().zip(&truth) {
        assert!((*g as i64 - *t as i64).abs() <= tol, "slice at {g}, hit at {t}");
    }
}

#[test]
fn slice_detection_on_a_real_drum_loop_matches_the_python_chop() {
    // the onsets `chop onsets 9` finds on this loop (tools/music/daw/edit.py), in seconds
    let py = [
        0.0, 0.21, 0.4, 0.45, 0.6, 0.8, 1.01, 1.2, 1.31, 1.41, 1.6, 1.8, 2.0, 2.08, 2.14, 2.2, 2.4, 2.61, 2.8, 2.94, 3.01, 3.2, 3.41, 3.6, 3.65, 3.8, 4.0, 4.21, 4.4, 4.54, 4.61, 4.8, 5.0, 5.1, 5.2, 5.28,
        5.34, 5.4, 5.6, 5.81, 6.0, 6.14, 6.21,
    ];
    let loop_ = load(r"edmprod\edm_starter\1. Samples\1. Drums\Lofi Drum Loop 150.wav").unwrap();
    let got = instruments::slices::detect(&loop_, &DetectOptions::default());
    let sr = loop_.rate;
    let secs: Vec<f64> = got.iter().map(|&g| g as f64 / sr).collect();
    // the Python chop works on 10 ms windows, so a hit can land up to 10 ms before ours
    let matched = py.iter().filter(|&&t| secs.iter().any(|&s| (s - t).abs() <= 0.015)).count();
    let extra = secs.iter().filter(|&&s| !py.iter().any(|&t| (s - t).abs() <= 0.015)).count();
    println!("lofi drum loop: python {} slices, ours {}, matched {matched}, ours not in python {extra}", py.len(), secs.len());
    println!("  ours: {:?}", secs.iter().map(|s| (s * 1000.0).round() / 1000.0).collect::<Vec<_>>());
    assert!(matched as f64 >= 0.9 * py.len() as f64, "matched {matched} of {}", py.len());
    assert!(extra <= 4, "{extra} slices Python doesn't have");
    // every slice starts on a rise: the peak of the 10 ms after it is above the 10 ms before
    let x = loop_.data(0);
    let w = (sr * 0.010) as usize;
    for &g in got.iter().skip(1) {
        let before = peak(&x[g.saturating_sub(w)..g]);
        let after = peak(&x[g..(g + w).min(x.len())]);
        assert!(after > 1.5 * before, "slice at {:.3} s isn't on a rise ({before} -> {after})", g as f64 / sr);
    }
}

#[test]
fn slice_detection_on_a_real_bass_resample() {
    // the bass the riddim guide chops (`3_150_asharp/chorus_saw_bass`); Python finds these
    let py = [0.0, 2.22, 3.55, 5.77, 7.11, 9.33, 10.66, 12.0];
    let bass = load(r"edmprod\edm_starter\1. Samples\2. Synths\Chorus Saw Bass 150 A#.wav").unwrap();
    let got = instruments::slices::detect(&bass, &DetectOptions::default());
    let secs: Vec<f64> = got.iter().map(|&g| g as f64 / bass.rate).collect();
    println!("bass resample: python {:?}\n  ours {:?}", py, secs.iter().map(|s| (s * 1000.0).round() / 1000.0).collect::<Vec<_>>());
    for t in py {
        assert!(secs.iter().any(|&s| (s - t).abs() <= 0.015), "no slice near {t} s");
    }
    assert!(secs.len() <= py.len() + 2, "too many slices: {}", secs.len());
}

#[test]
fn slices_played_in_order_rebuild_the_loop() {
    let loop_ = load(r"edmprod\edm_starter\1. Samples\1. Drums\Lofi Drum Loop 150.wav").unwrap();
    let sr = loop_.rate;
    let mut s = Sampler::with_sample(loop_.clone(), 60.0);
    let n = s.slice_by_beats(150.0, 0.5);
    s.set_param(p::SLICE_MODE, 1.0);
    s.set_param(p::SLICE_KEY, 36.0);
    s.set_param(p::ATTACK, 0.0);
    s.set_param(p::RELEASE, 0.0);
    s.set_param(p::SLICE_FADE, 0.0);
    let starts: Vec<usize> = s.slices().iter().map(|x| x.start).collect();
    let mut sc = Script::new();
    for (i, &a) in starts.iter().enumerate() {
        sc = sc.on(a, 36 + i as u8, 1.0, i as u32 + 1);
    }
    let frames = loop_.frames();
    let out = render(&mut s, sr, 256, frames, &sc);
    let d = loop_.data(0);
    let err = out[0].iter().zip(d).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
    println!("{n} slices of half a beat, played in order: largest difference {err:e}");
    assert!(err < 1e-6, "rebuilt loop differs by {err}");
}

#[test]
fn per_slice_pitch_gain_and_reverse() {
    let src = saw_sample(SR, 200.0, 1.0);
    let mut s = Sampler::with_sample(src.clone(), 60.0);
    s.set_slices(vec![Slice::at(0), Slice { start: 12000, pitch: 12.0, gain_db: -6.0206, reverse: false }, Slice { start: 24000, pitch: 0.0, gain_db: 0.0, reverse: true }, Slice::at(36000)]);
    s.set_param(p::SLICE_MODE, 1.0);
    s.set_param(p::SLICE_KEY, 48.0);
    s.set_param(p::ATTACK, 0.0);
    s.set_param(p::SLICE_FADE, 0.0);
    // slice 1 an octave up at half gain: 12000 frames play in 6000
    let out = render(&mut s, SR, 256, 12000, &Script::new().on(0, 49, 1.0, 1));
    assert!(rms(&out[0][6100..]) == 0.0, "an octave up the slice ends at half its length");
    let f = measure_freq(&out[0][500..5500], SR, 400.0);
    assert!(cents(f, 400.0).abs() < 2.0, "{f}");
    let ratio = rms(&out[0][500..5500]) / rms(&src.data(0)[12000..17000]);
    assert!((ratio - 0.5).abs() < 0.02, "gain {ratio}");
    // slice 2 reversed
    let mut s2 = Sampler::with_sample(src.clone(), 60.0);
    s2.set_slices(s.slices().to_vec());
    s2.set_param(p::SLICE_MODE, 1.0);
    s2.set_param(p::SLICE_KEY, 48.0);
    s2.set_param(p::ATTACK, 0.0);
    s2.set_param(p::SLICE_FADE, 0.0);
    let out = render(&mut s2, SR, 256, 12000, &Script::new().on(0, 50, 1.0, 1));
    let d = src.data(0);
    for k in 0..11000 {
        assert!((out[0][k] - d[35999 - k]).abs() < 1e-6, "frame {k}");
    }
}

#[test]
fn slice_fades_remove_edge_clicks() {
    // slices cut a loud sine mid-wave: with the 2 ms fade the ends are smooth
    let src = sine_sample(SR, 97.0, 1.0);
    let mut s = Sampler::with_sample(src, 60.0);
    s.set_slice_points(vec![0, 7777, 15555, 23333]);
    s.set_param(p::SLICE_MODE, 1.0);
    s.set_param(p::SLICE_KEY, 60.0);
    s.set_param(p::SLICE_GATE, 0.0);
    let out = render(&mut s, SR, 256, 12000, &Script::new().on(100, 61, 1.0, 1));
    let start = max_step(&out[0][95..400]);
    let end = max_step(&out[0][7700..7900]);
    assert!(start < 0.012 && end < 0.012, "edges step {start} and {end}");
    // without the fade the same edges jump
    s.set_param(p::SLICE_FADE, 0.0);
    s.reset();
    let out = render(&mut s, SR, 256, 12000, &Script::new().on(100, 61, 1.0, 1));
    assert!(max_step(&out[0][95..400]).max(max_step(&out[0][7700..7900])) > 0.1);
}

#[test]
fn state_round_trips() {
    let src = sine_sample(SR, 440.0, 0.5);
    let mut a = Sampler::with_sample(src.clone(), 69.0);
    a.set_param(p::CUTOFF, 1234.0);
    a.set_param(p::LOOP, 2.0);
    a.set_param(p::SLICE_MODE, 1.0);
    a.set_slices(vec![Slice::at(0), Slice { start: 1000, pitch: -3.5, gain_db: 2.0, reverse: true }]);
    let st = a.save_state();
    let mut b = Sampler::with_sample(src.clone(), 60.0);
    b.load_state(&st).unwrap();
    assert_eq!(b.param(p::CUTOFF), 1234.0);
    assert_eq!(b.param(p::LOOP), 2.0);
    assert_eq!(b.slices(), a.slices());
    assert_eq!(b.zones()[0].root, 69.0);
    // a mismatched key map is refused
    let mut c = Sampler::new();
    assert!(c.load_state(&st).is_err());
}

#[test]
fn block_size_does_not_change_the_output() {
    let src = saw_sample(SR, 110.0, 1.0);
    let sc = Script::new().on(10, 45, 0.9, 1).on(5000, 52, 0.7, 2).param(7000, p::CUTOFF, 800.0).off(20000, 45, 1).off(30000, 52, 2);
    let mk = || {
        let mut s = Sampler::with_sample(src.clone(), 45.0);
        s.set_param(p::FILTER, 5.0);
        s.set_param(p::CUTOFF, 3000.0);
        s.set_param(p::FENV_AMT, 24.0);
        s.set_param(p::GLIDE, 30.0);
        s
    };
    let a = render(&mut mk(), SR, 256, 40000, &sc);
    let b = render(&mut mk(), SR, 37, 40000, &sc);
    assert_eq!(a[0], b[0]);
    assert_eq!(a[1], b[1]);
}

#[test]
fn no_nan_or_denormals_at_extremes() {
    let src = saw_sample(SR, 55.0, 0.5);
    for mode in 0..7 {
        let mut s = Sampler::with_sample(src.clone(), 33.0);
        s.set_param(p::FILTER, mode as f64);
        s.set_param(p::RES, 1.0);
        s.set_param(p::DRIVE, 24.0);
        s.set_param(p::CUTOFF, 20000.0);
        s.set_param(p::FENV_AMT, 96.0);
        s.set_param(p::RELEASE, 50.0);
        let sc = Script::new().on(0, 127, 1.0, 1).on(0, 0, 1.0, 2).off(10000, 127, 1).off(10000, 0, 2);
        let out = render(&mut s, SR, 256, 96000, &sc);
        for ch in &out {
            assert!(ch.iter().all(|v| v.is_finite() && !v.is_subnormal()), "mode {mode}");
            // silent once everything has ended
            assert!(ch[60000..].iter().all(|&v| v == 0.0), "mode {mode} keeps sounding");
        }
    }
}
