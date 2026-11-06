//! How long each effect of a track takes on its own: the track's effect chain, one device at a
//! time, on `seconds` of noise through the engine (one node, no threads), against an empty node.
//!
//!     cargo run --release -p music-songrender --example fx_speed -- <song.toml> <seconds> <track> ...

use engine::clip::{AudioClip, AudioData, ClipSet};
use engine::graph::{DeviceSlot, GraphSpec, MasterStage, NodeSpec};
use engine::render::{render, RenderOptions};
use engine::time::TempoMap;
use music_model::song::Song;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

fn run(input: &Arc<AudioData>, tempo: f64, dev: Option<Box<dyn engine::Device>>) -> f64 {
    let sr = 48000.0;
    let mut g = GraphSpec::new(sr, 512, TempoMap::constant(sr, tempo));
    g.master = MasterStage { gain_db: 0.0, ceiling_dbtp: None };
    let mut node = NodeSpec::new(1, "t");
    node.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(0, input.clone())], notes: vec![] });
    if let Some(d) = dev {
        node.inserts.push(DeviceSlot::boxed(2, d));
    }
    g.nodes.push(node);
    g.nodes.push(NodeSpec::master());
    let t = Instant::now();
    render(g, &RenderOptions::frames(0, input.frames() as i64)).unwrap();
    t.elapsed().as_secs_f64()
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 3 {
        eprintln!("usage: fx_speed <song.toml> <seconds> <track> ...");
        std::process::exit(2);
    }
    let song = Song::load(Path::new(&a[0])).unwrap_or_else(|e| panic!("{e}"));
    let n = (a[1].parse::<f64>().unwrap() * 48000.0) as usize;
    // a fixed pseudo-random noise at about -12 dBFS RMS
    let mut s: u64 = 0x9e3779b97f4a7c15;
    let mut noise = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        ((s >> 40) as f32 / (1u64 << 24) as f32 - 0.5) * 0.9
    };
    let l: Vec<f32> = (0..n).map(|_| noise()).collect();
    let r: Vec<f32> = (0..n).map(|_| noise()).collect();
    let input = Arc::new(AudioData::stereo(l, r));
    let base = run(&input, song.tempo(), None);
    println!("{} s of noise; an empty node takes {base:.2} s\n\n| Track | Effect | Seconds over the empty node |\n|---|---|---|", a[1]);
    for name in &a[2..] {
        let t = song.track(name).unwrap_or_else(|e| panic!("{e}"));
        for spec in &t.fx {
            let dev = dsp::spec::parse(spec).unwrap_or_else(|e| panic!("{name}: {e}"));
            println!("| {name} | `{spec}` | {:.2} |", run(&input, song.tempo(), Some(dev)) - base);
        }
    }
}
