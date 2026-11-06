//! Measure every effect of a song on its own: the Rust device (editor/dsp, by its fx.py spec)
//! gets the same input the Python effect got in the song's render (`tools/py_fx.py`), with the
//! song's automation, through the engine; its output is compared with the Python output.
//!
//!     cargo run --release -p music-songrender --example fx_parity -- <song.toml> <py_fx folder>

use engine::clip::{AudioClip, ClipSet};
use engine::graph::{DeviceSlot, GraphSpec, Lane, MasterStage, NodeSpec, Target};
use engine::render::{render, RenderOptions};
use engine::time::TempoMap;
use music_model::song::{fx_index, Song};
use songrender::compare::{band_max_diff, figures, null_db};
use songrender::mapping::curve;
use songrender::samples::load_audio;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 2 {
        eprintln!("usage: fx_parity <song.toml> <py_fx folder>");
        std::process::exit(2);
    }
    let song = Song::load(Path::new(&a[0])).unwrap_or_else(|e| panic!("{e}"));
    let dir = PathBuf::from(&a[1]);
    let index: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("index.json")).unwrap()).unwrap();
    let sr = 48000.0;
    println!("| Track | # | Effect | Python change dB | Level | True peak | Band max | Null dB |\n|---|---|---|---|---|---|---|---|");
    for e in index.as_array().unwrap() {
        let name = e["track"].as_str().unwrap();
        let first = e["first"].as_i64().unwrap();
        let t = song.track(name).unwrap();
        for (i, spec) in t.fx.iter().enumerate() {
            let input = Arc::new(load_audio(&dir.join(name).join(if i == 0 { "in.wav".to_string() } else { format!("{i}.wav") })).unwrap());
            let want = load_audio(&dir.join(name).join(format!("{}.wav", i + 1))).unwrap();
            let n = input.frames();
            let dev = dsp::spec::parse(spec).unwrap_or_else(|err| panic!("{name} fx {}: {err}", i + 1));
            let params = dev.params();
            let mut spec_g = GraphSpec::new(sr, 512, TempoMap::constant(sr, song.tempo()));
            spec_g.master = MasterStage { gain_db: 0.0, ceiling_dbtp: None };
            let mut node = NodeSpec::new(1, name);
            node.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(first, input.clone())], notes: vec![] });
            node.inserts.push(DeviceSlot::boxed(2, dev));
            for au in song.automation.iter().filter(|x| x.track == name) {
                let Some(w) = &au.fx else { continue };
                if fx_index(&t.fx, w, "").ok() != Some(i) {
                    continue;
                }
                let p = params.iter().find(|p| p.name == au.param).unwrap();
                node.automation.push(Lane { target: Target::Param { device: engine::graph::DeviceId(2), param: p.id }, curve: curve(&song, &au.points, sr).unwrap() });
            }
            spec_g.nodes.push(node);
            spec_g.nodes.push(NodeSpec::master());
            let r = render(spec_g, &RenderOptions::frames(first, first + n as i64)).unwrap();
            let o = [&r.audio[0][..n], &r.audio[1][..n]];
            let w = [&want.left()[..n], &want.right()[..n]];
            let fo = figures(o, sr);
            let fw = figures(w, sr);
            let fi = figures([input.left(), input.right()], sr);
            println!(
                "| {name} | {} | `{spec}` | {:+.2} | {:+.2} | {:+.2} | {:+.1} | {:.0} |",
                i + 1,
                fw.rms_db - fi.rms_db,
                fo.rms_db - fw.rms_db,
                fo.true_peak - fw.true_peak,
                band_max_diff(&fo.bands_db, &fw.bands_db),
                null_db(o, w)
            );
        }
    }
}
