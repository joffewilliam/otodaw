//! Render a short, quiet example of each synth preset, a drum pattern and a sliced loop to
//! `reports/instruments/` (git-ignored) as 48 kHz float WAV, peaks at -18 dBFS.
//!
//! Run from `editor/`: cargo run -p music-instruments --release --example render_presets
//! The sample library is read from PAPERWING_MUSIC_TOOLS or D:\New folder\tools\music.

#[path = "shared/phrases.rs"]
mod phrases;

use engine::Device;
use instruments::drums::p as dp;
use instruments::sampler::p as sp;
use instruments::synth::presets;
use instruments::{DetectOptions, Drums, SampleBuf, Sampler, Synth};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use phrases::{play, Note, SR};

const BPM: f64 = 140.0;

fn write(dir: &Path, name: &str, (l, r): (Vec<f32>, Vec<f32>)) {
    let pk = l.iter().chain(&r).fold(0f32, |m, v| m.max(v.abs()));
    assert!(pk > 0.0 && l.iter().chain(&r).all(|v| v.is_finite()), "{name}: silent or not finite");
    let g = 10f32.powf(-18.0 / 20.0) / pk;
    let path = dir.join(format!("{}.wav", name.to_lowercase().replace(' ', "_")));
    let spec = hound::WavSpec { channels: 2, sample_rate: SR as u32, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(&path, spec).unwrap();
    for (a, b) in l.iter().zip(&r) {
        w.write_sample(a * g).unwrap();
        w.write_sample(b * g).unwrap();
    }
    w.finalize().unwrap();
    println!("{:<40} {:.1} s, raw peak {:.1} dBFS", path.display(), l.len() as f64 / SR, 20.0 * pk.log10());
}

fn main() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent().and_then(Path::parent).unwrap().to_path_buf();
    let dir = root.join("reports").join("instruments");
    std::fs::create_dir_all(&dir).unwrap();
    for name in presets::NAMES {
        let mut s = Synth::preset(name).unwrap();
        let ph = phrases::phrase(name);
        write(&dir, &format!("synth {name}"), play(&mut s, &ph.notes, ph.bpm, ph.secs));
    }
    let libs = std::env::var_os("PAPERWING_MUSIC_TOOLS").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"D:\New folder\tools\music")).join("libs");
    let drums_dir = libs.join(r"edmprod\edm_starter\1. Samples\1. Drums");
    let load = |name: &str| Arc::new(SampleBuf::read_wav(&drums_dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}")));
    // drums: kick, clap, closed and open hat (choked together)
    let mut d = Drums::new();
    d.set_pad(0, Some(load("Kick 1.wav")));
    d.set_pad(1, Some(load("Clap 1.wav")));
    d.set_pad(2, Some(load("Hat 1.wav")));
    d.set_pad(3, Some(load("Hat 1.wav")));
    d.set_param(dp::pad(2, dp::DECAY), 60.0);
    d.set_param(dp::pad(3, dp::TUNE), -3.0);
    for pad in [2, 3] {
        d.set_param(dp::pad(pad, dp::CHOKE), 1.0);
        d.set_param(dp::pad(pad, dp::GAIN), -6.0);
    }
    d.set_param(dp::pad(2, dp::PAN), 0.2);
    let mut ph: Vec<Note> = vec![];
    for bar in 0..2 {
        let b = bar as f64 * 4.0;
        for k in [0.0, 2.5] {
            ph.push((b + k, 0.1, 36, 1.0));
        }
        for k in [1.0, 3.0] {
            ph.push((b + k, 0.1, 37, 0.9));
        }
        for i in 0..8 {
            let t = b + i as f64 * 0.5;
            ph.push((t, 0.1, if i == 7 { 39 } else { 38 }, if i % 2 == 1 { 0.9 } else { 0.6 }));
        }
    }
    write(&dir, "drums kit", play(&mut d, &ph, BPM, 3.8));
    // sampler: the lofi loop cut at its transients, slices replayed in a new order
    let lp = load("Lofi Drum Loop 150.wav");
    let mut s = Sampler::with_sample(lp, 60.0);
    let n = s.detect_slices(&DetectOptions::default());
    s.set_param(sp::SLICE_MODE, 1.0);
    let order = [0usize, 1, 2, 3, 0, 1, 6, 7, 8, 9, 2, 3, 12, 13, 4, 5];
    let ph: Vec<Note> = order.iter().enumerate().map(|(i, &o)| (i as f64 * 0.5, 0.5, 60 + (o % n) as u8, 1.0)).collect();
    write(&dir, "sampler sliced loop", play(&mut s, &ph, BPM, 3.8));
}
