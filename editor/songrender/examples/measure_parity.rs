//! The Rust `measure` on renders the Python renderer made (`tools/py_measure.py`), against the
//! lines Python's `measure` printed for the same render. A port that reads the same input must
//! print the same lines.
//!
//!     cargo run --release -p music-songrender --example measure_parity -- <song.toml> <py_measure folder>

use indexmap::IndexMap;
use music_model::song::Song;
use songrender::master::MasterInfo;
use songrender::measure::{measure_lines, ChromaKey, KeySource, MeasureCfg};
use songrender::render::{bar_levels, Rendered};
use songrender::samples::{load_audio, Built, DumpSamples, SampleSource};
use std::path::Path;
use std::sync::Arc;

struct Dump {
    s: DumpSamples,
    info: serde_json::Value,
}

impl SampleSource for Dump {
    fn get(&mut self, song: &Song, name: &str) -> Result<Arc<Built>, String> {
        self.s.get(song, name)
    }
    fn root(&mut self, song: &Song, name: &str) -> Result<Option<f64>, String> {
        self.s.root(song, name)
    }
}

impl KeySource for Dump {
    fn chroma_key(&mut self, _: &Song, name: &str) -> Result<ChromaKey, String> {
        let c = &self.info[name]["chroma"];
        let a = c.as_array().ok_or_else(|| format!("no chroma key dumped for {name}"))?;
        Ok(ChromaKey { pc: a[0].as_i64(), mode: a[1].as_str().unwrap_or("").to_string(), corr: a[2].as_f64().unwrap_or(0.0) })
    }
}

fn stereo(p: &Path) -> [Vec<f32>; 2] {
    let d = load_audio(p).unwrap_or_else(|e| panic!("{e}"));
    [d.left().to_vec(), d.right().to_vec()]
}

/// "rendered in 12.3 s" differs by run.
fn norm(l: &str) -> String {
    match l.find(", rendered in ") {
        Some(i) if l.starts_with("measure bars") => l[..i].to_string(),
        _ => l.to_string(),
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 2 {
        eprintln!("usage: measure_parity <song.toml> <py_measure folder>");
        std::process::exit(2);
    }
    let song = Song::load(Path::new(&a[0])).unwrap_or_else(|e| panic!("{e}"));
    let dir = Path::new(&a[1]);
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let cfg = MeasureCfg::new(&repo);
    let info: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("samples.json")).unwrap()).unwrap();
    let mut samples = Dump { s: DumpSamples::open(dir).unwrap_or_else(|e| panic!("{e}")), info };
    let mut ranges: Vec<_> = std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.join("lines.txt").exists()).collect();
    ranges.sort();
    let (mut same, mut different) = (0, 0);
    for d in ranges {
        let name = d.file_name().unwrap().to_string_lossy().to_string();
        let rep: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("report.json")).unwrap()).unwrap();
        let (first, last) = (rep["first"].as_i64().unwrap(), rep["last"].as_i64().unwrap());
        let m = &rep["master"];
        let audio = stereo(&d.join("master.wav"));
        let mut stems = IndexMap::new();
        for t in &song.tracks {
            let p = d.join("stems").join(format!("{}.wav", t.name));
            if p.exists() {
                stems.insert(t.name.clone(), stereo(&p));
            }
        }
        let res = Rendered {
            premaster: stereo(&d.join("premaster.wav")),
            bars: bar_levels([&audio[0], &audio[1]], song.bar_s(), first),
            audio,
            first,
            last,
            premaster_lufs: rep["premaster_lufs"].as_f64().unwrap(),
            premaster_peak: rep["premaster_peak"].as_f64().unwrap(),
            lufs: rep["lufs"].as_f64().unwrap(),
            true_peak: rep["true_peak"].as_f64().unwrap(),
            master: Some(MasterInfo {
                target_lufs: m["target_lufs"].as_f64().unwrap(),
                gain_db: m["gain_db"].as_f64().unwrap(),
                limiter_gr_db: m["limiter_gr_db"].as_f64().unwrap(),
                clip_over_db: m["clip_over_db"].as_f64().unwrap(),
                clipped_samples_pct: m["clipped_samples_pct"].as_f64().unwrap(),
                clip_dbfs: m["clip_dbfs"].as_f64().unwrap(),
                steps: m["steps"].as_u64().unwrap() as usize,
            }),
            stems,
            seconds: rep["seconds"].as_f64().unwrap(),
            ..Rendered::default()
        };
        let t0 = std::time::Instant::now();
        let ours = measure_lines(&song, first, last, &res, &mut samples, &cfg).unwrap_or_else(|e| panic!("{name}: {e}"));
        let took = t0.elapsed().as_secs_f64();
        let want: Vec<String> = std::fs::read_to_string(d.join("lines.txt")).unwrap().lines().map(norm).collect();
        let got: Vec<String> = ours.iter().map(|l| norm(l)).collect();
        std::fs::write(d.join("lines_rs.txt"), ours.join("\n") + "\n").unwrap();
        if want == got {
            same += 1;
            println!("{name}: identical, {} lines (Rust measure {took:.1} s)", got.len());
        } else {
            different += 1;
            println!("{name}: DIFFERENT (python {} lines, rust {} lines)", want.len(), got.len());
            for i in 0..want.len().max(got.len()) {
                let (w, g) = (want.get(i), got.get(i));
                if w != g {
                    println!("  python: {}", w.map(|s| s.as_str()).unwrap_or("-"));
                    println!("  rust:   {}", g.map(|s| s.as_str()).unwrap_or("-"));
                }
            }
        }
    }
    println!("{same} identical, {different} different");
    if different > 0 {
        std::process::exit(1);
    }
}
