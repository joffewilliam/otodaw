//! Build every catalogue case of `tools/py_catalogue.py` with the Rust editor (`resample synth
//! <part> note= beats= seed=`) and compare each with the Python audio: length, peak, RMS, loudness,
//! pitch, tail and how deep the difference nulls. Also times a cold and a warm build.
//!
//!     python -I editor/songrender/tools/py_catalogue.py <py folder>
//!     MUSIC_PLUGHOST_EXE=<music-plughost.exe> cargo run --release -p music-songrender --example catalogue_parity -- <py folder> [--cache <folder>]
//!
//! The tools folder is the one in the settings file, as for `EditConfig::new`.

use music_model::song::Song;
use songrender::analysis::{level, pitch};
use songrender::compare::null_db;
use songrender::edits::{surge::read_npy, EditConfig, Editor};
use songrender::samples::SampleSource;
use std::path::{Path, PathBuf};
use std::time::Instant;

const SR: f64 = 48000.0;

fn note_name(n: i64) -> String {
    let names = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{}", names[n.rem_euclid(12) as usize], n.div_euclid(12) - 1)
}


struct Figures {
    frames: usize,
    peak: f64,
    rms: f64,
    lufs: f64,
    pitch: Option<f64>,
    /// Seconds after the note ends until a 10 ms RMS falls 60 dB under the peak one.
    tail_s: f64,
    /// RMS of the last 0.25 s, dB.
    end_rms: f64,
}

fn figures(ch: [&[f32]; 2], hold_s: f64) -> Figures {
    let n = ch[0].len();
    let win = (0.010 * SR) as usize;
    let env: Vec<f64> = (0..n / win).map(|i| level::rms([&ch[0][i * win..(i + 1) * win], &ch[1][i * win..(i + 1) * win]])).collect();
    let top = env.iter().cloned().fold(0f64, f64::max);
    let off = (hold_s / 0.010) as usize;
    let last = env.iter().rposition(|v| *v > top * 1e-3).unwrap_or(0);
    let tail_s = (last.saturating_sub(off)) as f64 * 0.010;
    let mono = pitch::mono(ch);
    let f = pitch::yin_pitch(&mono, SR, 25.0, 2000.0, 0.12, 0.5, 0.12);
    let e = (0.25 * SR) as usize;
    let end = [&ch[0][n.saturating_sub(e)..], &ch[1][n.saturating_sub(e)..]];
    Figures {
        frames: n,
        peak: level::peak_db(ch),
        rms: level::rms_db(ch),
        lufs: level::short_term_lufs(ch, SR, 3.0),
        pitch: f.map(|f| 69.0 + 12.0 * (f / 440.0).log2()),
        tail_s,
        end_rms: level::rms_db(end),
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.is_empty() {
        eprintln!("usage: catalogue_parity <py folder> [--cache <folder>]");
        std::process::exit(2);
    }
    let py = PathBuf::from(&a[0]);
    let repo = music_model::paths::resolve(&Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(".."));
    let mut cfg = EditConfig::new(&repo).unwrap_or_else(|e| panic!("{e}"));
    if let Some(i) = a.iter().position(|x| x == "--cache") {
        let c = PathBuf::from(&a[i + 1]);
        let _ = std::fs::remove_dir_all(&c);
        cfg = cfg.cache_root(&c);
    }
    let doc: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(py.join("cases.json")).expect("cases.json")).unwrap();
    let bpm = doc["bpm"].as_f64().unwrap();
    let cases = doc["cases"].as_array().unwrap();
    let mut text = format!("[song]\nname=\"t\"\ngenre=\"riddim\"\nbpm={bpm:?}\nkey=\"C minor\"\nbars=1\n");
    for (i, c) in cases.iter().enumerate() {
        text.push_str(&format!(
            "\n[samples.s{i}]\nfrom=\"resample\"\nedits=[\"resample synth {} note={} beats={} seed={}\"]\n",
            c["part"].as_str().unwrap(), note_name(c["note"].as_i64().unwrap()), c["beats"].as_f64().unwrap(), c["seed"]
        ));
    }
    let song = Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}"));
    println!("{:46} {:>6} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7} {:>7}", "case", "frames", "dPeak", "dRMS", "dLUFS", "dPitch", "dTail", "dEnd", "null");
    let mut ed = Editor::new(cfg.clone());
    let mut cold = 0.0;
    let mut worst = (0f64, 0f64, 0f64, 0f64, 0f64);
    for (i, c) in cases.iter().enumerate() {
        let label = c["label"].as_str().unwrap();
        let t = Instant::now();
        let built = match ed.get(&song, &format!("s{i}")) {
            Ok(b) => b,
            Err(e) => {
                println!("{label:46} ERROR {e}");
                continue;
            }
        };
        cold += t.elapsed().as_secs_f64();
        let theirs = read_npy(&py.join(format!("{label}.npy"))).unwrap();
        let hold = c["beats"].as_f64().unwrap() * 60.0 / bpm;
        let (l, r) = (built.data.left().to_vec(), built.data.right().to_vec());
        let fo = figures([&l, &r], hold);
        let ft = figures([&theirs[0], &theirs[1]], hold);
        let nul = null_db([&l, &r], [&theirs[0], &theirs[1]]);
        let dp = match (fo.pitch, ft.pitch) {
            (Some(x), Some(y)) => Some(100.0 * (x - y)),
            _ => None,
        };
        println!(
            "{label:46} {:>6} {:>7.2} {:>7.2} {:>7.2} {:>7} {:>7.2} {:>7.2} {:>7.1}",
            if fo.frames == ft.frames { fo.frames.to_string() } else { format!("{}/{}", fo.frames, ft.frames) },
            fo.peak - ft.peak, fo.rms - ft.rms, fo.lufs - ft.lufs,
            dp.map(|v| format!("{v:.1}c")).unwrap_or_else(|| "n/a".into()),
            fo.tail_s - ft.tail_s, fo.end_rms - ft.end_rms, nul
        );
        worst.0 = worst.0.max((fo.peak - ft.peak).abs());
        worst.1 = worst.1.max((fo.rms - ft.rms).abs());
        worst.2 = worst.2.max((fo.lufs - ft.lufs).abs());
        worst.3 = worst.3.max(dp.unwrap_or(0.0).abs());
        worst.4 = worst.4.max((fo.tail_s - ft.tail_s).abs());
    }
    println!("worst |d|: peak {:.2} dB, rms {:.2} dB, lufs {:.2} LU, pitch {:.1} cents, tail {:.2} s", worst.0, worst.1, worst.2, worst.3, worst.4);
    let built = ed.take_built().len();
    let t = Instant::now();
    let mut warm = Editor::new(cfg);
    for i in 0..cases.len() {
        let _ = warm.get(&song, &format!("s{i}"));
    }
    println!("cold: {built} built, {cold:.1} s; warm: {} built, {:.2} s", warm.take_built().len(), t.elapsed().as_secs_f64());
}
