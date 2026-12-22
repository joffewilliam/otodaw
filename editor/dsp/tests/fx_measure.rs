//! The measurements of `tools/music/daw/test_fx.py`, run on the Rust effects: every effect at
//! its default and extreme settings, on a sine, noise and a drum hit, with the same level, tail
//! and noise limits. The settings are the spec strings of that file, built with `dsp::spec`.
//! `transient` is not built here, so its settings are not run.
//!
//! Run: cargo test -p music-dsp --release --test fx_measure -- --nocapture

use dsp::spec;
use dsp::testutil::*;
use engine::device::Device;

const SR: f64 = 48000.0;
const PRE: usize = (0.2 * SR) as usize;
const POST: usize = 3 * 48000;

#[path = "../../test_support/tools.rs"]
mod tools;

const DRUM: &str = "libs/edmprod/edm_starter/1. Samples/1. Drums/big kick.wav";

const CASES: &[(&str, &[&str])] = &[
    (
        "eq",
        &[
            "eq bell 440Hz 0dB",
            "eq bell 440Hz 3dB q=10",
            "eq lowshelf 1kHz 3dB",
            "eq highshelf 200Hz 3dB",
            "eq bell 440Hz -24dB q=0.1",
            "eq lowcut 20kHz slope=48",
            "eq highcut 20Hz slope=12",
        ],
    ),
    ("comp", &["comp", "comp threshold=-60dB ratio=20x attack=0.1ms release=5ms knee=0dB makeup=3dB", "comp threshold=0dB ratio=1 makeup=3dB"]),
    ("clip", &["clip", "clip 24dB", "clip 24dB soft=100%", "clip 0dB trim=-24dB"]),
    ("sat", &["sat", "sat 24dB", "sat 0dB", "sat 24dB mix=50%"]),
    ("drive", &["drive", "drive 24dB", "drive 0dB trim=-24dB"]),
    ("ott", &["ott", "ott 100% time=0.1", "ott 100% time=4 up=10 down=20 up_threshold=-10dB down_threshold=-40dB"]),
    (
        "filter",
        &["filter lp 1kHz", "filter lp 440Hz res=0.4", "filter hp 440Hz res=0.4", "filter bp 440Hz res=0.4", "filter lp12 20kHz res=0.4"],
    ),
    ("chorus", &["chorus", "chorus rate=5Hz depth=100% delay=30ms feedback=50% mix=50%"]),
    ("width", &["width", "width 1.5 above=50Hz mono_low=0", "width 0"]),
    ("delay", &["delay 1/8", "delay 1/16 feedback=60% wet=100% lowcut=20Hz highcut=20kHz", "delay 8 feedback=60% wet=100%"]),
    (
        "reverb",
        &["reverb", "reverb size=85% wet=100% damping=20% predelay=0ms lowcut=80Hz highcut=20kHz", "reverb size=5% wet=100%"],
    ),
    ("gate", &["gate", "gate 0dB", "gate -80dB attack=0.1ms hold=0ms release=1ms floor=0dB"]),
    ("crush", &["crush", "crush 2 rate=1kHz", "crush 16 rate=48kHz mix=50%"]),
    ("gain", &["gain 0dB", "gain 12dB", "gain -60dB"]),
    // not built in the Rust crate: ("transient", ["transient", "transient 4dB 3dB", "transient -12dB -12dB"])
    // the effects the Rust crate adds, same limits
    ("flanger", &["flanger", "flanger rate=5Hz depth=100% delay=10ms feedback=90% mix=100%", "flanger feedback=-90%"]),
    ("phaser", &["phaser", "phaser depth=100% feedback=90% stages=12 mix=100%", "phaser feedback=-90% stages=2"]),
    ("limiter", &["limiter", "limiter gain=24dB", "limiter gain=0dB ceiling=-24dB"]),
    ("pitch", &["pitch 0", "pitch 12", "pitch -24 mix=50%"]),
];

struct Signal {
    name: &'static str,
    x: [Vec<f32>; 2],
    n_in: usize,
}

fn padded(x: [Vec<f32>; 2]) -> [Vec<f32>; 2] {
    let n = x[0].len();
    let mut out = silence(PRE + n + POST);
    for c in 0..2 {
        out[c][PRE..PRE + n].copy_from_slice(&x[c]);
    }
    out
}

fn gauss(r: &mut dsp::common::Rng) -> f64 {
    // two uniforms in (-1, 1) -> Box-Muller
    let u1 = (0.5 + 0.5 * r.next_f32() as f64).clamp(1e-9, 1.0);
    let u2 = 0.5 + 0.5 * r.next_f32() as f64;
    (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
}

fn signals() -> Vec<Signal> {
    let n = SR as usize;
    let mut out = vec![];
    // sine, 440 Hz, -12 dBFS RMS
    let a = 2f32.sqrt() * 10f32.powf(-12.0 / 20.0);
    out.push(Signal { name: "sine", x: padded(sine(440.0, a, SR, n)), n_in: n });
    // pink-ish noise, -18 dBFS RMS: 60% integrated white (brown, high-pass trend removed) + 40% white
    let mut ch = vec![];
    for seed in [3u32, 4] {
        let mut r = dsp::common::Rng::new(seed);
        let w: Vec<f64> = (0..n).map(|_| gauss(&mut r)).collect();
        let mut c = vec![0f64; n];
        let mut acc = 0.0;
        for i in 0..n {
            acc += w[i];
            c[i] = acc;
        }
        let last = c[n - 1];
        for i in 0..n {
            c[i] -= last * i as f64 / n as f64;
        }
        let sd = |v: &[f64]| (v.iter().map(|x| x * x).sum::<f64>() / v.len() as f64).sqrt();
        let (sc, sw) = (sd(&c), sd(&w));
        let mix: Vec<f64> = (0..n).map(|i| 0.6 * c[i] / sc + 0.4 * w[i] / sw).collect();
        ch.push(mix);
    }
    let p = (0..2).map(|c| ch[c].iter().map(|x| x * x).sum::<f64>()).sum::<f64>() / (2 * n) as f64;
    let g = 10f64.powf(-18.0 / 20.0) / p.sqrt();
    let noise_x = [ch[0].iter().map(|v| (v * g) as f32).collect::<Vec<f32>>(), ch[1].iter().map(|v| (v * g) as f32).collect::<Vec<f32>>()];
    out.push(Signal { name: "noise", x: padded(noise_x), n_in: n });
    // a drum hit from the library
    match engine::clip::AudioData::read_wav(&tools::tools_dir().join(DRUM)) {
        Ok((d, sr)) => {
            let d = d.resample_to(sr, SR as u32);
            let l = d.left().to_vec();
            let r = d.right().to_vec();
            let pk = l.iter().chain(r.iter()).fold(0f32, |m, v| m.max(v.abs()));
            let g = 10f32.powf(-1.0 / 20.0) / pk;
            let n = l.len();
            out.push(Signal { name: "drum", x: padded([l.iter().map(|v| v * g).collect(), r.iter().map(|v| v * g).collect()]), n_in: n });
        }
        Err(e) => println!("NOTE: no drum hit ({e}); the drum column is skipped"),
    }
    out
}

/// Run `dev` over x with the latency taken out (the Python effects have none).
fn process(dev: &mut dyn Device, x: &[Vec<f32>; 2]) -> [Vec<f32>; 2] {
    dev.prepare(SR, 4096);
    let lat = dev.latency() as usize;
    let n = x[0].len();
    let mut xp = x.clone();
    for c in 0..2 {
        xp[c].extend(std::iter::repeat(0.0).take(lat));
    }
    // the Python test renders at 140 bpm
    let y = run_with(dev, &xp, SR, &Run { bpm: 140.0, ..Run::default() });
    [y[0][lat..lat + n].to_vec(), y[1][lat..lat + n].to_vec()]
}

struct Row {
    level: f64,
    peak: f64,
    tail: f64,
    pre: f64,
}

fn measure(y: &[Vec<f32>; 2], x: &[Vec<f32>; 2], n_in: usize) -> Row {
    let blk = 480;
    let n = n_in;
    let px: Vec<f64> = (0..n).map(|i| 0.5 * ((x[0][PRE + i] as f64).powi(2) + (x[1][PRE + i] as f64).powi(2))).collect();
    let bm: Vec<f64> = px.chunks(blk).map(|c| c.iter().sum::<f64>() / blk as f64).collect();
    let bmax = bm.iter().cloned().fold(0.0, f64::max);
    let act = |i: usize| bm[i / blk] > bmax * 1e-4;
    let (mut ein, mut eout) = (0.0, 0.0);
    for i in 0..n {
        if act(i) {
            for c in 0..2 {
                ein += (x[c][PRE + i] as f64).powi(2);
                eout += (y[c][PRE + i] as f64).powi(2);
            }
        }
    }
    let e = |s: usize, t: usize| -> f64 { (0..2).map(|c| y[c][s..t].iter().map(|v| (*v as f64).powi(2)).sum::<f64>()).sum() };
    let pk = |s: &[Vec<f32>; 2]| peak(&s[0]).max(peak(&s[1])) as f64;
    Row {
        level: 10.0 * (eout.max(1e-24) / ein).log10(),
        peak: 20.0 * (pk(y).max(1e-12) / pk(x)).log10(),
        tail: 10.0 * (e(PRE + n, y[0].len()).max(1e-24) / ein).log10(),
        pre: 10.0 * (e(0, PRE - (0.02 * SR) as usize).max(1e-24) / ein).log10(),
    }
}

fn value(dev: &dyn Device, name: &str) -> f64 {
    let p = dev.params().into_iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no parameter {name}"));
    dev.param(p.id)
}

fn tail_limit(name: &str, dev: &dyn Device) -> f64 {
    match name {
        "delay" => 10.0 * (value(dev, "wet").powi(2) / (1.0 - value(dev, "feedback").powi(2))).max(1e-12).log10() + 1.0,
        "chorus" => 10.0 * (value(dev, "mix").powi(2) / (1.0 - value(dev, "feedback").powi(2))).max(1e-12).log10() + 1.0,
        "reverb" => 10.0 * value(dev, "wet").powi(2).max(1e-12).log10() + 1.0,
        "filter" => -20.0,
        // the causal crossovers of the multiband compressor delay the sound by their group delay (about 3 ms at
        // 120 Hz), so a sound that stops at once ends that much later: 3 ms of a steady tone is about -28 dB.
        // The Python ott splits with zero-phase filters and has no such delay.
        "ott" => -20.0,
        // a feedback comb rings for as long as its feedback allows; the limit is the same form as the chorus
        "flanger" => 10.0 * (value(dev, "mix").powi(2) / (1.0 - value(dev, "feedback").powi(2))).max(1e-12).log10() + 1.0,
        "phaser" => 10.0 * (value(dev, "mix").powi(2) / (1.0 - value(dev, "feedback").powi(2))).max(1e-12).log10() + 1.0,
        // the pitch shifter holds its own 120 ms of audio; what it outputs after the end is the signal itself, delayed, and is taken out with the latency
        _ => -30.0,
    }
}

#[test]
fn every_effect_at_default_and_extreme_settings_keeps_the_limits() {
    let sig = signals();
    let mut fails: Vec<String> = vec![];
    println!("{:<62} {:<6} {:>6} {:>6} {:>7} {:>9}", "effect setting", "signal", "level", "peak", "tail", "thd/noise");
    let mut count = 0;
    for (name, specs) in CASES {
        for s in *specs {
            count += 1;
            for sg in &sig {
                let mut dev = spec::parse(s).unwrap_or_else(|e| panic!("{s}: {e}"));
                let y = process(dev.as_mut(), &sg.x);
                assert!(all_finite(&y), "{s} on {}: NaN or inf", sg.name);
                let r = measure(&y, &sg.x, sg.n_in);
                let q = if sg.name == "sine" { thd_n_db(&y[0][PRE + (0.4 * SR) as usize..PRE + (0.9 * SR) as usize], 440.0, SR) } else { r.pre };
                println!("{:<62} {:<6} {:>6.1} {:>6.1} {:>7.1} {:>9.1}", &s[..s.len().min(62)], sg.name, r.level, r.peak, r.tail, q);
                let adds = matches!(*name, "drive" | "clip" | "gain");
                // the Rust crate's pitch shift to +12 st moves energy but keeps the level; limiter gain raises it by design
                let adds = adds || (*name == "limiter" && s.contains("gain=24"));
                // a feedback comb or allpass loop can add up to 1 / (1 - |feedback|) at its peaks
                let fbk = if matches!(*name, "flanger" | "phaser") { value(dev.as_ref(), "feedback").abs() } else { 0.0 };
                let level_limit = if fbk > 0.5 { 20.0 * (1.0 / (1.0 - fbk)).log10() } else { 3.05 };
                if !adds && r.level > level_limit {
                    fails.push(format!("{s} on {}: level +{:.1} dB > {:.1} dB", sg.name, r.level, level_limit));
                }
                let lim = tail_limit(name, dev.as_ref());
                if r.tail > lim {
                    fails.push(format!("{s} on {}: tail {:.1} dB > limit {:.1} dB", sg.name, r.tail, lim));
                }
                // the pitch shifter works on 120 ms blocks of spectrum, so it smears a little before an onset
                let pre_limit = if *name == "pitch" { -40.0 } else { -60.0 };
                if sg.name != "sine" && r.pre > pre_limit {
                    fails.push(format!("{s} on {}: noise rise {:.1} dB in the silence before the input", sg.name, r.pre));
                }
            }
        }
    }
    println!("\n{} settings x {} signals", count, sig.len());
    assert!(fails.is_empty(), "limits broken:\n  {}", fails.join("\n  "));
}

#[test]
fn out_of_range_values_are_errors() {
    // the cases of test_fx.py, never clamped
    for bad in ["eq bell 1kHz 20dB", "delay 1/8 feedback=90%", "width 2", "comp makeup=6dB", "reverb size=99%", "filter lp 1kHz res=0.5", "nosuch 1", "sat 3dB bogus=1"] {
        assert!(spec::parse(bad).is_err(), "'{bad}' was accepted");
    }
    for good in ["eq bell 1kHz 3dB", "delay 1/8 feedback=60%", "width 1.5", "comp makeup=3dB", "reverb size=85%", "filter lp 1kHz res=0.4"] {
        assert!(spec::parse(good).is_ok(), "'{good}' was refused: {:?}", spec::parse(good).err());
    }
}

#[test]
fn a_fast_filter_sweep_stays_stable() {
    // filter lp 1kHz res=0.4 with the cutoff swept 200 Hz - 12.8 kHz at 8 Hz, on noise
    let n = SR as usize;
    let x = noise(0.1, 3, n);
    let mut dev = spec::parse("filter lp 1kHz res=0.4").unwrap();
    dev.prepare(SR, 4096);
    let cut: Vec<f32> = (0..n).map(|i| (200.0 * 2f64.powf(6.0 * (0.5 + 0.5 * (2.0 * std::f64::consts::PI * 8.0 * i as f64 / SR).sin()))) as f32).collect();
    let id = dev.params().iter().find(|p| p.name == "cutoff").unwrap().id;
    let y = run_with(dev.as_mut(), &x, SR, &Run { lanes: &[(id, cut)], ..Run::default() });
    let pk = 20.0 * (peak(&y[0]).max(peak(&y[1])) as f64 / peak(&x[0]).max(peak(&x[1])) as f64).log10();
    println!("filter lp res 0.4 swept 200 Hz-12.8 kHz at 8 Hz on noise: peak change {pk:+.1} dB");
    assert!(all_finite(&y) && pk <= 6.0, "{pk}");
}
