//! Render a short, quiet example of each synth preset, a drum pattern and a sliced loop to
//! `reports/instruments/` (git-ignored) as 48 kHz float WAV, peaks at -18 dBFS.
//!
//! Run from `editor/`: cargo run -p music-instruments --release --example render_presets
//! The sample library is read from PAPERWING_MUSIC_TOOLS or D:\New folder\tools\music.

use engine::{Device, Event, ProcessCtx, Transport};
use instruments::drums::p as dp;
use instruments::sampler::p as sp;
use instruments::synth::presets;
use instruments::{DetectOptions, Drums, SampleBuf, Sampler, Synth};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SR: f64 = 48000.0;
const BPM: f64 = 140.0;
const BLOCK: usize = 256;

/// (start beat, length in beats, key, velocity)
type Phrase = Vec<(f64, f64, u8, f32)>;

fn play(d: &mut dyn Device, phrase: &Phrase, secs: f64) -> (Vec<f32>, Vec<f32>) {
    d.prepare(SR, BLOCK);
    let spb = SR * 60.0 / BPM;
    let mut ev: Vec<(usize, Event)> = vec![];
    for (i, &(b, len, key, vel)) in phrase.iter().enumerate() {
        let id = i as u32 + 1;
        ev.push(((b * spb) as usize, Event::NoteOn { offset: 0, key, velocity: vel, channel: 0, id }));
        ev.push((((b + len) * spb) as usize, Event::NoteOff { offset: 0, key, channel: 0, id, velocity: 0.0 }));
    }
    // offs before ons on the same frame, so legato overlaps stay legato only when they overlap
    ev.sort_by_key(|(f, e)| (*f, matches!(e, Event::NoteOn { .. })));
    let frames = (secs * SR) as usize;
    let (mut l, mut r) = (vec![0f32; frames], vec![0f32; frames]);
    let z = vec![0f32; BLOCK];
    let mut done = 0;
    let mut k = 0;
    while done < frames {
        let n = BLOCK.min(frames - done);
        let mut evs = vec![];
        while k < ev.len() && ev[k].0 < done + n {
            let off = (ev[k].0 - done) as u32;
            evs.push(match ev[k].1 {
                Event::NoteOn { key, velocity, channel, id, .. } => Event::NoteOn { offset: off, key, velocity, channel, id },
                Event::NoteOff { key, channel, id, velocity, .. } => Event::NoteOff { offset: off, key, channel, id, velocity },
                e => e,
            });
            k += 1;
        }
        let t = Transport { playing: true, frame: done as i64, sample_rate: SR, bpm: BPM, beat: done as f64 / spb, bar: (done as f64 / spb / 4.0) as i64, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
        d.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [&mut l[done..done + n], &mut r[done..done + n]], sidechain: None, events: &evs, automation: &[], transport: &t });
        done += n;
    }
    // drop the device latency so the first note starts at 0
    let lat = d.latency() as usize;
    (l[lat..].to_vec(), r[lat..].to_vec())
}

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

fn phrase(name: &str) -> (Phrase, f64) {
    let v = 0.9;
    match name {
        "Sub" => (vec![(0.0, 1.5, 36, v), (1.75, 0.25, 36, v), (2.0, 1.0, 39, v), (3.0, 1.0, 34, v), (4.0, 1.5, 36, v), (5.75, 0.25, 48, v), (6.0, 2.0, 31, v)], 4.0),
        // overlapping notes: legato glides
        "Reese" => (vec![(0.0, 4.1, 36, v), (4.0, 2.1, 34, v), (6.0, 2.0, 39, v)], 4.2),
        "Growl" => {
            let keys = [36u8, 36, 48, 36, 39, 36, 46, 36, 36, 36, 48, 36, 43, 41, 39, 36];
            (keys.iter().enumerate().map(|(i, &k)| (i as f64 * 0.5, 0.45, k, v)).collect(), 4.0)
        }
        "Pad" => (
            [48u8, 51, 55, 60].iter().map(|&k| (0.0, 4.0, k, 0.7)).chain([44u8, 48, 51, 56].iter().map(|&k| (4.0, 4.0, k, 0.7))).collect(),
            5.5,
        ),
        "Pluck" => {
            let keys = [60u8, 63, 67, 70, 72, 70, 67, 63, 58, 62, 65, 70, 74, 70, 65, 62];
            (keys.iter().enumerate().map(|(i, &k)| (i as f64 * 0.5, 0.4, k, 0.6 + 0.4 * ((i % 4 == 0) as u8 as f32))).collect(), 4.2)
        }
        "Lead" => (vec![(0.0, 1.05, 72, v), (1.0, 0.55, 75, v), (1.5, 0.55, 77, v), (2.0, 2.05, 79, v), (4.0, 1.0, 77, v), (5.0, 1.0, 75, v), (6.0, 2.0, 72, v)], 4.2),
        "Choir lead" => (vec![(0.0, 2.05, 67, v), (2.0, 2.05, 70, v), (4.0, 4.0, 72, v)], 4.4),
        "Noise riser" => (vec![(0.0, 8.0, 60, v)], 4.2),
        _ => unreachable!(),
    }
}

fn main() {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let root = manifest.parent().and_then(Path::parent).unwrap().to_path_buf();
    let dir = root.join("reports").join("instruments");
    std::fs::create_dir_all(&dir).unwrap();
    for name in presets::NAMES {
        let mut s = Synth::preset(name).unwrap();
        let (ph, secs) = phrase(name);
        write(&dir, &format!("synth {name}"), play(&mut s, &ph, secs));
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
    let mut ph: Phrase = vec![];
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
    write(&dir, "drums kit", play(&mut d, &ph, 3.8));
    // sampler: the lofi loop cut at its transients, slices replayed in a new order
    let lp = load("Lofi Drum Loop 150.wav");
    let mut s = Sampler::with_sample(lp, 60.0);
    let n = s.detect_slices(&DetectOptions::default());
    s.set_param(sp::SLICE_MODE, 1.0);
    let order = [0usize, 1, 2, 3, 0, 1, 6, 7, 8, 9, 2, 3, 12, 13, 4, 5];
    let ph: Phrase = order.iter().enumerate().map(|(i, &o)| (i as f64 * 0.5, 0.5, 60 + (o % n) as u8, 1.0)).collect();
    write(&dir, "sampler sliced loop", play(&mut s, &ph, 3.8));
}
