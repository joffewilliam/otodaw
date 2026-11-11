//! Render every synth preset playing a short phrase, dry and at the preset's own level, as
//! 48 kHz 16-bit stereo WAV, and list the files in `demo_list.json`.
//!
//! Run from `editor/`: cargo run -p music-instruments --release --example preset_demos -- <folder>

#[path = "shared/phrases.rs"]
mod phrases;

use instruments::synth::presets;
use instruments::Synth;
use std::path::PathBuf;

/// The file name part for a preset: lower case, anything but letters and digits an underscore.
fn id(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect()
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("usage: preset_demos <folder>"));
    std::fs::create_dir_all(&dir).unwrap();
    let mut list = vec![];
    let mut cut: Vec<String> = vec![];
    for name in presets::NAMES {
        let mut s = Synth::preset(name).unwrap();
        let ph = phrases::phrase(name);
        let (l, r) = phrases::play(&mut s, &ph.notes, ph.bpm, ph.secs);
        let pk = l.iter().chain(&r).fold(0f32, |m, v| m.max(v.abs()));
        assert!(l.iter().chain(&r).all(|v| v.is_finite()), "{name}: not finite");
        assert!(pk > 0.001 && pk < 1.0, "{name}: peak {pk}");
        let end = l[l.len() - 480..].iter().chain(&r[r.len() - 480..]).fold(0f32, |m, v| m.max(v.abs()));
        if end >= 0.003 {
            cut.push(format!("{name} ({:.0} dBFS at its end)", 20.0 * end.log10()));
        }
        let file = format!("{}_phrase.wav", id(name));
        let spec = hound::WavSpec { channels: 2, sample_rate: phrases::SR as u32, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(dir.join(&file), spec).unwrap();
        for (a, b) in l.iter().zip(&r) {
            w.write_sample((a * 32767.0).round() as i16).unwrap();
            w.write_sample((b * 32767.0).round() as i16).unwrap();
        }
        w.finalize().unwrap();
        println!("{file:<36} {:.1} s, peak {:.1} dBFS", l.len() as f64 / phrases::SR, 20.0 * pk.log10());
        list.push(format!("  {{ \"file\": \"{file}\", \"instrument\": \"{name}\", \"what\": \"The phrase at the default settings\" }}"));
    }
    assert!(cut.is_empty(), "cut off while still sounding: {}", cut.join(", "));
    std::fs::write(dir.join("demo_list.json"), format!("[\n{}\n]\n", list.join(",\n"))).unwrap();
    println!("{} files and demo_list.json in {}", list.len(), dir.display());
}
