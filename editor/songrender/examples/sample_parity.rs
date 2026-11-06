//! Build every sample of a song with the Rust editor and compare each with the Python editor's
//! (`tools/py_samples.py`): length, peak, RMS, root note, slices, how deep the difference nulls,
//! the largest octave band difference, and whether the cache key is Python's. Also times the build
//! cold (empty caches) and warm (a new editor reading the edit cache files).
//!
//!     cargo run --release -p music-songrender --example sample_parity -- <song.toml> <py out folder>
//!         [--cache <folder>] [--py-cache <folder>] [--out <folder>]
//!
//! --cache: every cache folder (daw_edits, stems, framework_patches) under this folder, emptied
//! first. --py-cache: the cache folder of the Python run; each sample's file there is looked up by
//! the Rust key and read (the shared cache). --out: write the Rust samples as float32 WAVs.

use music_model::seams::SampleBuilder;
use music_model::song::Song;
use songrender::compare::{band_max_diff, bands_db, null_db};
use songrender::edits::{EditConfig, Editor};
use songrender::samples::{load_audio, write_wav};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn arg(a: &[String], k: &str) -> Option<PathBuf> {
    a.iter().position(|x| x == k).map(|i| PathBuf::from(&a[i + 1]))
}

fn f1(v: Option<f64>) -> String {
    v.map(|x| format!("{x:.2}")).unwrap_or_else(|| "none".into())
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 2 {
        eprintln!("usage: sample_parity <song.toml> <py out folder> [--cache <folder>] [--py-cache <folder>] [--out <folder>]");
        std::process::exit(2);
    }
    let song = Song::load(Path::new(&a[0])).unwrap_or_else(|e| panic!("{e}"));
    let py = PathBuf::from(&a[1]);
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let repo = music_model::paths::resolve(&repo);
    let mut cfg = EditConfig::new(&repo).unwrap_or_else(|e| panic!("{e}"));
    if let Some(c) = arg(&a, "--cache") {
        let _ = std::fs::remove_dir_all(&c);
        cfg = cfg.cache_root(&c);
    }
    let pj: serde_json::Value = std::fs::read_to_string(py.join("samples.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(serde_json::Value::Null);
    let names: Vec<String> = song.samples.keys().cloned().collect();

    // cold: empty caches (with --cache); warm: a new editor reading the edit cache files
    let mut ed = Editor::new(cfg.clone());
    let mut errors = std::collections::HashMap::new();
    let mut cold_each = std::collections::HashMap::new();
    let t0 = Instant::now();
    for n in &names {
        let t = Instant::now();
        ed.new_request();
        if let Err(e) = ed.sample(&song, n) {
            errors.insert(n.clone(), e.text().to_string());
        }
        cold_each.insert(n.clone(), t.elapsed().as_secs_f64());
    }
    let cold = t0.elapsed().as_secs_f64();
    let mut warm_ed = Editor::new(cfg.clone());
    let t0 = Instant::now();
    for n in &names {
        warm_ed.new_request();
        let _ = warm_ed.sample(&song, n);
    }
    let warm = t0.elapsed().as_secs_f64();
    let rebuilt = warm_ed.take_built();
    println!("rust: {} samples, cold {cold:.2} s, warm {warm:.2} s (rebuilt while warm: {rebuilt:?})", names.len());
    println!("python: cold {:.2} s, warm {:.2} s", pj["cold_s"].as_f64().unwrap_or(f64::NAN), pj["warm_s"].as_f64().unwrap_or(f64::NAN));

    // --repeat <folder>: the Surge XT samples rendered again from empty caches, against the first
    // Rust render (how far Surge's own randomness moves a render)
    if let Some(c) = arg(&a, "--repeat") {
        let _ = std::fs::remove_dir_all(&c);
        let mut again = Editor::new(cfg.clone().cache_root(&c));
        println!();
        println!("| Surge sample | rust run against rust run, null dB | band diff dB |");
        println!("|---|---|---|");
        for n in &names {
            let first = song.samples[n].edits.first().cloned().unwrap_or_default();
            if !first.starts_with("resample synth") || errors.contains_key(n) {
                continue;
            }
            again.new_request();
            let (Ok(x), Ok(y)) = (ed.sample(&song, n), again.sample(&song, n)) else { continue };
            let (xl, xr, yl, yr) = (x.data.left(), x.data.right(), y.data.left(), y.data.right());
            let k = xl.len().min(yl.len());
            println!(
                "| {n} | {:.0} | {:+.2} |",
                null_db([&yl[..k], &yr[..k]], [&xl[..k], &xr[..k]]),
                band_max_diff(&bands_db([yl, yr], 48000.0), &bands_db([xl, xr], 48000.0))
            );
        }
    }

    // the shared cache: the Python run's files, found by the Rust keys
    let mut shared = Editor::new(match arg(&a, "--py-cache") {
        Some(c) => {
            let mut c2 = cfg.clone().cache_root(&c);
            c2.disk_cache = true;
            c2
        }
        None => cfg.clone(),
    });

    println!();
    println!("| sample | build s rust / py | frames rust / py | peak dB rust / py | RMS dB rust / py | root rust / py | slices rust / py | null dB | band diff dB | same key | reads py file |");
    println!("|---|---|---|---|---|---|---|---|---|---|---|");
    for n in &names {
        let p = &pj["samples"][n];
        let pyb = p["build_s"].as_f64().unwrap_or(f64::NAN);
        if let Some(e) = errors.get(n) {
            println!("| {n} | rust error: {e} | py: {} | | | | | | | | |", p["error"].as_str().unwrap_or("built"));
            continue;
        }
        if let Some(e) = p["error"].as_str() {
            println!("| {n} | python error: {e} | | | | | | | | | |");
            continue;
        }
        let b = ed.sample(&song, n).unwrap();
        if pj.is_null() {
            ed.new_request();
            let root = ed.root_midi(&song, n).unwrap();
            println!("| {n} | {:.2} | {} | {:.2} | {:.2} | {} | {} | | | | |", cold_each[n], b.data.frames(), b.peak_db(), songrender::compare::rms_db([b.data.left(), b.data.right()]), f1(root), b.slices.len());
            continue;
        }
        let (l, r) = (b.data.left(), b.data.right());
        if let Some(o) = arg(&a, "--out") {
            write_wav(&o.join(format!("{n}.wav")), [l, r], 32).unwrap();
        }
        let theirs = load_audio(&py.join("samples").join(format!("{n}.wav"))).unwrap();
        let (tl, tr) = (theirs.left(), theirs.right());
        let rms = |x: [&[f32]; 2]| songrender::compare::rms_db(x);
        ed.new_request();
        let root = ed.root_midi(&song, n).unwrap();
        let py_root = p["root"].as_f64();
        let py_sl: Vec<(usize, usize)> = p["slices"].as_array().unwrap().iter().map(|s| (s[0].as_u64().unwrap() as usize, s[1].as_u64().unwrap() as usize)).collect();
        let sl = if b.slices == py_sl {
            format!("{} / {} same", b.slices.len(), py_sl.len())
        } else {
            let first = b.slices.iter().zip(&py_sl).position(|(x, y)| x != y);
            format!("{} / {} (first differs at {first:?})", b.slices.len(), py_sl.len())
        };
        let k = l.len().min(tl.len());
        let null = null_db([&l[..k], &r[..k]], [&tl[..k], &tr[..k]]);
        let bd = band_max_diff(&bands_db([l, r], 48000.0), &bands_db([tl, tr], 48000.0));
        ed.new_request();
        let key = ed.chain_key(&song, n).map(|k| k == p["key"].as_str().unwrap_or("")).unwrap_or(false);
        shared.new_request();
        let reads = match shared.cache_file(&song, n) {
            Ok(f) if f.is_file() => match songrender::edits::npz::read(&f) {
                Ok(c) => {
                    if c.left == tl && c.right == tr {
                        "yes, same audio"
                    } else {
                        "yes, audio differs"
                    }
                }
                Err(_) => "unreadable",
            },
            Ok(_) => "no file",
            Err(_) => "key error",
        };
        let pk = |x: &[f32], y: &[f32]| 20.0 * (x.iter().chain(y).fold(0f32, |m, v| m.max(v.abs())) as f64).max(1e-12).log10();
        println!(
            "| {n} | {:.2} / {:.2} | {} / {} | {:.2} / {:.2} | {:.2} / {:.2} | {} / {} | {sl} | {:.0} | {:+.2} | {} | {reads} |",
            cold_each[n],
            pyb,
            l.len(),
            tl.len(),
            pk(l, r),
            pk(tl, tr),
            rms([l, r]),
            rms([tl, tr]),
            f1(root),
            f1(py_root),
            null,
            bd,
            if key { "yes" } else { "no" },
        );
    }

    // the shared Surge XT caches: the Surge samples built again (no edit cache) with the Python
    // run's patch and stem folders; equal keys find Python's renders, so nothing new is rendered
    if let Some(pc) = arg(&a, "--py-cache") {
        let stems = |d: &Path| std::fs::read_dir(d.join("stems")).map(|r| r.count()).unwrap_or(0);
        let before = stems(&pc);
        let mut c3 = cfg.clone().cache_root(&pc);
        c3.disk_cache = false;
        let mut e3 = Editor::new(c3);
        println!();
        println!("| Surge sample, from Python's stem cache | null dB against Python |");
        println!("|---|---|");
        for n in &names {
            let first = song.samples[n].edits.first().cloned().unwrap_or_default();
            if !first.starts_with("resample synth") || pj["samples"][n]["error"].is_string() {
                continue;
            }
            e3.new_request();
            match e3.sample(&song, n) {
                Ok(x) => {
                    let t = load_audio(&py.join("samples").join(format!("{n}.wav"))).unwrap();
                    let k = x.data.frames().min(t.frames());
                    println!("| {n} | {:.0} |", null_db([&x.data.left()[..k], &x.data.right()[..k]], [&t.left()[..k], &t.right()[..k]]));
                }
                Err(e) => println!("| {n} | error: {} |", e.text()),
            }
        }
        println!("stems rendered because no Python stem had the key: {}", stems(&pc) - before);
    }

    // the measurements alone, on the same audio (Python's samples): root, chroma key, `chop onsets`
    // points, and the sampler's transient detection (instruments::slices::detect) beside them
    println!();
    println!("| sample | root rust / py | chroma rust / py | onsets rust / py | sampler detect: points, within 10 ms of an onset |");
    println!("|---|---|---|---|---|");
    let names_pc = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    let key_txt = |pc: Option<i64>, mode: &str, corr: f64| match pc {
        Some(p) => format!("{} {mode} {corr:.3}", names_pc[p as usize]),
        None => format!("none {corr:.3}"),
    };
    for n in &names {
        let p = &pj["samples"][n];
        if p["error"].is_string() || pj.is_null() {
            continue;
        }
        let theirs = load_audio(&py.join("samples").join(format!("{n}.wav"))).unwrap();
        let ch = [theirs.left(), theirs.right()];
        let root = songrender::analysis::measure_root(ch, 48000.0);
        let m: Vec<f32> = ch[0].iter().zip(ch[1]).map(|(l, r)| (l + r) / 2.0).collect();
        let k = songrender::analysis::chroma_key(&m, 48000.0);
        let pc = &p["chroma"];
        let on = songrender::analysis::onsets(ch, 48000.0, 9.0, 0.05);
        let py_on: Vec<usize> = p["onsets"].as_array().map(|a| a.iter().map(|v| v.as_u64().unwrap() as usize).collect()).unwrap_or_default();
        let on_txt = if py_on.is_empty() {
            format!("{} / not given", on.len())
        } else if on == py_on {
            format!("{} / {} same", on.len(), py_on.len())
        } else {
            format!("{} / {} differ", on.len(), py_on.len())
        };
        let sb = instruments::sample::SampleBuf::new(vec![ch[0].to_vec(), ch[1].to_vec()], 48000.0);
        let det = instruments::slices::detect(&sb, &instruments::slices::DetectOptions::default());
        let near = det.iter().filter(|d| on.iter().any(|o| (**d as i64 - *o as i64).abs() <= 480)).count();
        println!(
            "| {n} | {} / {} | {} / {} | {on_txt} | {}, {near} |",
            f1(root),
            f1(p["root"].as_f64()),
            key_txt(k.pc, &k.mode, k.corr),
            key_txt(pc["pc"].as_i64(), pc["mode"].as_str().unwrap_or(""), pc["corr"].as_f64().unwrap_or(f64::NAN)),
            det.len(),
        );
    }
}
