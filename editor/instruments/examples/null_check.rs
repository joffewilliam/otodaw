//! Renders fixed note sequences of the Pad and Choir lead presets to 32-bit float WAV files, so
//! the output of two builds can be compared sample by sample (a null test) after a change that
//! must not change the sound. Every file is scaled by the same fixed gain (-34 dB), so the
//! peaks stay at -20 dBFS or below and both builds' files line up.
//!
//! Run from `editor/`: cargo run -p music-instruments --release --example null_check -- <dir>
//! Add `--plain` to render without the AVX2 unison code (it must give the same files).
//! Then compare two folders with `python tools/music/null_compare.py <dir a> <dir b>` (from the repo root).

use engine::{Device, Event, ProcessCtx, Transport};
use instruments::synth::p;
use instruments::Synth;
use std::path::{Path, PathBuf};

const GAIN: f32 = 0.02;

/// (frame, event) pairs, rendered in blocks of `block` frames.
fn render(d: &mut dyn Device, sr: f64, block: usize, frames: usize, events: &[(usize, Event)]) -> (Vec<f32>, Vec<f32>) {
    d.prepare(sr, block);
    let (mut l, mut r) = (vec![0f32; frames], vec![0f32; frames]);
    let z = vec![0f32; block];
    let (mut done, mut k) = (0, 0);
    while done < frames {
        let n = block.min(frames - done);
        let mut evs = vec![];
        while k < events.len() && events[k].0 < done + n {
            let off = (events[k].0 - done) as u32;
            evs.push(match events[k].1 {
                Event::NoteOn { key, velocity, channel, id, .. } => Event::NoteOn { offset: off, key, velocity, channel, id },
                Event::NoteOff { key, channel, id, velocity, .. } => Event::NoteOff { offset: off, key, channel, id, velocity },
                Event::PitchBend { channel, value, .. } => Event::PitchBend { offset: off, channel, value },
                Event::Cc { channel, cc, value, .. } => Event::Cc { offset: off, channel, cc, value },
                e => e,
            });
            k += 1;
        }
        let beat = done as f64 / sr * 2.0;
        let t = Transport { playing: true, frame: done as i64, sample_rate: sr, bpm: 120.0, beat, bar: (beat / 4.0) as i64, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
        d.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [&mut l[done..done + n], &mut r[done..done + n]], sidechain: None, events: &evs, automation: &[], transport: &t });
        done += n;
    }
    (l, r)
}

/// Notes as (start s, length s, key, velocity) at rate `sr`, offs before ons on one frame.
fn notes(sr: f64, list: &[(f64, f64, u8, f32)]) -> Vec<(usize, Event)> {
    let mut ev = vec![];
    for (i, &(t, len, key, velocity)) in list.iter().enumerate() {
        let id = i as u32 + 1;
        ev.push(((t * sr) as usize, Event::NoteOn { offset: 0, key, velocity, channel: 0, id }));
        ev.push((((t + len) * sr) as usize, Event::NoteOff { offset: 0, key, channel: 0, id, velocity: 0.0 }));
    }
    ev.sort_by_key(|(f, e)| (*f, matches!(e, Event::NoteOn { .. })));
    ev
}

fn write(dir: &Path, name: &str, sr: f64, (l, r): (Vec<f32>, Vec<f32>)) {
    let pk = l.iter().chain(&r).fold(0f32, |m, v| m.max(v.abs())) * GAIN;
    assert!(pk > 0.0 && pk <= 0.1 && l.iter().chain(&r).all(|v| v.is_finite()), "{name}: peak {pk} out of range or not finite");
    let spec = hound::WavSpec { channels: 2, sample_rate: sr as u32, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(dir.join(format!("{name}.wav")), spec).unwrap();
    for (a, b) in l.iter().zip(&r) {
        w.write_sample(a * GAIN).unwrap();
        w.write_sample(b * GAIN).unwrap();
    }
    w.finalize().unwrap();
    println!("{name:<28} {:.2} s, peak {:.1} dBFS", l.len() as f64 / sr, 20.0 * pk.log10());
}

fn preset(name: &str, poly: Option<f64>) -> Synth {
    let mut s = Synth::preset(name).unwrap();
    s.set_simd(!std::env::args().any(|a| a == "--plain"));
    if let Some(v) = poly {
        s.set_param(p::MONO, 0.0);
        s.set_param(p::VOICES, v);
    }
    s
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("output folder"));
    std::fs::create_dir_all(&dir).unwrap();
    println!("AVX2 unison code: {}", if preset("Pad", None).set_simd(!std::env::args().any(|a| a == "--plain")) { "on" } else { "off" });
    let v = 0.9;
    // the CPU table's setting: 96 kHz, 256-frame blocks, 32 notes held from key 40, then released
    let held: Vec<(f64, f64, u8, f32)> = (0..32).map(|i| (0.0, 1.5, 40 + i as u8, 0.8)).collect();
    for name in ["Pad", "Choir lead"] {
        let sr = 96000.0;
        let frames = (sr * 3.5) as usize;
        let tag = name.to_lowercase().replace(' ', "_");
        write(&dir, &format!("{tag}_96k_32_held"), sr, render(&mut preset(name, Some(32.0)), sr, 256, frames, &notes(sr, &held)));
    }
    // the preset as shipped at 48 kHz: Pad chords, Choir lead legato line with glide and vibrato
    let sr = 48000.0;
    let pad: Vec<_> = [48u8, 51, 55, 60].iter().map(|&k| (0.0, 2.0, k, 0.7)).chain([44u8, 48, 51, 56].iter().map(|&k| (2.0, 2.0, k, 0.7))).collect();
    write(&dir, "pad_48k_chords", sr, render(&mut preset("Pad", None), sr, 256, (sr * 5.0) as usize, &notes(sr, &pad)));
    let choir = [(0.0, 0.9, 67, v), (0.85, 0.9, 70, v), (1.7, 1.6, 72, v), (3.4, 0.4, 79, v)];
    write(&dir, "choir_lead_48k_line", sr, render(&mut preset("Choir lead", None), sr, 256, (sr * 4.5) as usize, &notes(sr, &choir)));
    // odd block size, 44.1 kHz, more notes than the Pad's 12 voices (stealing), bend and mod wheel
    let sr = 44100.0;
    let mut ev = notes(sr, &(0..16).map(|i| (i as f64 * 0.12, 1.2, 36 + 3 * i as u8, 0.5 + 0.03 * i as f32)).collect::<Vec<_>>());
    ev.push(((0.8 * sr) as usize, Event::PitchBend { offset: 0, channel: 0, value: 0.4 }));
    ev.push(((1.4 * sr) as usize, Event::Cc { offset: 0, channel: 0, cc: 1, value: 0.7 }));
    ev.sort_by_key(|(f, e)| (*f, matches!(e, Event::NoteOn { .. })));
    write(&dir, "pad_44k_steal_bend", sr, render(&mut preset("Pad", None), sr, 333, (sr * 4.5) as usize, &ev));
    write(&dir, "choir_lead_44k_poly_bend", sr, render(&mut preset("Choir lead", Some(8.0)), sr, 333, (sr * 4.5) as usize, &ev));
}
