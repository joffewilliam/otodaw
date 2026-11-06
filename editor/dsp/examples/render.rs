//! Render a WAV file through a chain of effects, with the latency taken out and a tail added.
//!
//!     cargo run --release -p music-dsp --example render -- <in.wav> <out.wav> <bpm> <tail seconds> "<effect spec>" ["<effect spec>" ...]
//!
//! The effect specs are the ones of `tools/music/daw/fx.py` (see `dsp::spec`), for example
//! `"eq lowcut 80Hz slope=24"` or `"comp threshold=-18dB ratio=4"`. The input must be at 48000 Hz
//! (the comparison script resamples before it calls this). The output is 32-bit float stereo,
//! `in length + tail` seconds long.

use dsp::testutil::*;
use engine::clip::AudioData;
use engine::device::Device;
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 6 {
        eprintln!("usage: render <in.wav> <out.wav> <bpm> <tail seconds> <effect spec>...");
        std::process::exit(2);
    }
    let (input, output) = (&a[1], &a[2]);
    let bpm: f64 = a[3].parse().expect("bpm");
    let tail: f64 = a[4].parse().expect("tail seconds");
    let (data, sr) = AudioData::read_wav(Path::new(input)).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1)
    });
    if sr != 48000 {
        eprintln!("the input must be 48000 Hz, it is {sr}");
        std::process::exit(1);
    }
    let n = data.frames() + (tail * 48000.0) as usize;
    let mut x = [data.left().to_vec(), data.right().to_vec()];
    for c in 0..2 {
        x[c].resize(n, 0.0);
    }
    let mut lat_total = 0usize;
    let mut devs: Vec<Box<dyn Device>> = vec![];
    for spec in &a[5..] {
        let mut d = dsp::spec::parse(spec).unwrap_or_else(|e| {
            eprintln!("{spec}: {e}");
            std::process::exit(1)
        });
        d.prepare(48000.0, 4096);
        lat_total += d.latency() as usize;
        devs.push(d);
    }
    // each effect's latency is taken out right after it, so the next one sees an aligned signal
    for mut d in devs {
        let lat = d.latency() as usize;
        let mut xp = x.clone();
        for c in 0..2 {
            xp[c].extend(std::iter::repeat(0.0).take(lat));
        }
        let y = run_with(d.as_mut(), &xp, 48000.0, &Run { bpm, block: 512, ..Run::default() });
        x = [y[0][lat..lat + n].to_vec(), y[1][lat..lat + n].to_vec()];
    }
    let spec = hound::WavSpec { channels: 2, sample_rate: 48000, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut w = hound::WavWriter::create(output, spec).expect("create output");
    for i in 0..n {
        w.write_sample(x[0][i]).unwrap();
        w.write_sample(x[1][i]).unwrap();
    }
    w.finalize().unwrap();
    println!("latency removed: {lat_total} frames");
}
