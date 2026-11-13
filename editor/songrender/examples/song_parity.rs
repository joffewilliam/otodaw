//! A whole-song render with no Python: the samples built by the Rust editor (`edits::Editor`,
//! from empty caches) and rendered by the Rust renderer, compared with the Python render
//! (`tools/py_dump.py`). To say where each difference comes from, the song is also rendered by
//! the Rust renderer from Python's samples, so every figure is split in two:
//!
//! - samples: Rust render from Rust samples against Rust render from Python samples (the sample
//!   editor alone);
//! - renderer: Rust render from Python samples against the Python render (the renderer alone);
//! - total: Rust render from Rust samples against the Python render.
//!
//! Figures: LUFS, true peak, RMS, the level of each bar, the level in 10 octave bands, and per
//! track the stem RMS and the largest band difference.
//!
//!     cargo run --release -p music-songrender --example song_parity -- <song.toml> <py dump folder> <rust cache root> [--out <folder> [--stems <a,b>]]
//!
//! The cache root gets the Rust editor's built samples (`daw_edits`); give an empty folder for a
//! cold build. `resample synth` samples differ from Python's: Python renders them with Surge XT,
//! Rust with the built-in synth.

use music_model::song::Song;
use songrender::compare::{bands_db, figures, null_db, Figures, BANDS};
use songrender::edits::{EditConfig, Editor};
use songrender::render::{bar_levels, render_song, RenderConfig, RenderRequest, Rendered, Stereo};
use songrender::samples::{load_audio, write_wav, DumpSamples};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn read(p: &Path) -> Option<Stereo> {
    load_audio(p).ok().map(|d| [d.left().to_vec(), d.right().to_vec()])
}

fn cut(x: &Stereo, n: usize) -> [&[f32]; 2] {
    [&x[0][..n.min(x[0].len())], &x[1][..n.min(x[1].len())]]
}

fn d(a: f64, b: f64) -> String {
    if a.is_finite() && b.is_finite() && a > -150.0 && b > -150.0 {
        format!("{:+.2}", a - b)
    } else {
        format!("{a:.1} / {b:.1}")
    }
}

/// The band (centre Hz) with the largest difference, over bands within 50 dB of the loudest.
fn band_max(o: &[f64], t: &[f64]) -> (f64, f64) {
    let top = t.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
    let mut best = (0.0f64, 0.0f64);
    for (i, (a, b)) in o.iter().zip(t).enumerate() {
        if *b > top - 50.0 && (a - b).abs() > best.1.abs() {
            best = (BANDS[i], a - b);
        }
    }
    best
}

struct Three {
    rr: Figures,
    rp: Figures,
    pp: Figures,
    null_total: f64,
    null_samples: f64,
    null_renderer: f64,
}

fn three(rr: &Stereo, rp: &Stereo, pp: &Stereo) -> Three {
    let n = rr[0].len().min(rp[0].len()).min(pp[0].len());
    let (a, b, c) = (cut(rr, n), cut(rp, n), cut(pp, n));
    Three { rr: figures(a, 48000.0), rp: figures(b, 48000.0), pp: figures(c, 48000.0), null_total: null_db(a, c), null_samples: null_db(a, b), null_renderer: null_db(b, c) }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 3 {
        eprintln!("usage: song_parity <song.toml> <py dump folder> <rust cache root> [--out <folder> [--stems <a,b>]]");
        std::process::exit(2);
    }
    let song = Song::load(Path::new(&a[0])).unwrap_or_else(|e| panic!("{e}"));
    let py = PathBuf::from(&a[1]);
    let root = PathBuf::from(&a[2]);
    let out = a.iter().position(|x| x == "--out").map(|i| PathBuf::from(&a[i + 1]));
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let cfg = RenderConfig::new(&repo);
    let rep: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(py.join("report.json")).unwrap()).unwrap();
    let (first, last) = (rep["first"].as_i64().unwrap(), rep["last"].as_i64().unwrap());
    let req = RenderRequest { first, last, stems: true, master: true };

    // the Rust editor, every sample from the cache root (empty: built here)
    let ecfg = EditConfig::new(&repo).unwrap_or_else(|e| panic!("{e}")).cache_root(&root);
    let mut ed = Editor::new(ecfg);
    let t0 = Instant::now();
    for name in song.samples.keys() {
        ed.new_request();
        if let Err(e) = ed.sample(&song, name) {
            panic!("sample {name}: {}", e.text());
        }
    }
    let built = ed.take_built();
    println!("rust samples: {} built, {} from the cache root, {:.2} s", built.len(), song.samples.len() - built.len(), t0.elapsed().as_secs_f64());
    let rr: Rendered = render_song(&song, &mut ed, &cfg, &req).unwrap_or_else(|e| panic!("{e}"));
    println!("rust render from rust samples: {:.2} s (engine {:.2} s, master {:.2} s)", rr.seconds, rr.engine_s, rr.master_s);
    if let Some(o) = &out {
        write_wav(&o.join("master.wav"), [&rr.audio[0], &rr.audio[1]], 32).unwrap();
        write_wav(&o.join("premaster.wav"), [&rr.premaster[0], &rr.premaster[1]], 32).unwrap();
    }
    drop(ed);
    let mut dump = DumpSamples::open(&py).unwrap_or_else(|e| panic!("{e}"));
    let rp: Rendered = render_song(&song, &mut dump, &cfg, &req).unwrap_or_else(|e| panic!("{e}"));
    println!("rust render from python samples: {:.2} s", rp.seconds);
    // --stems a,b: also write those stems of both Rust renders (rust_samples/, python_samples/)
    if let (Some(o), Some(i)) = (&out, a.iter().position(|x| x == "--stems")) {
        for name in a[i + 1].split(',') {
            for (dir, r) in [("rust_samples", &rr), ("python_samples", &rp)] {
                if let Some(s) = r.stems.get(name) {
                    std::fs::create_dir_all(o.join(dir)).unwrap();
                    write_wav(&o.join(dir).join(format!("{name}.wav")), [&s[0], &s[1]], 32).unwrap();
                }
            }
        }
    }
    let pmaster = read(&py.join("master.wav")).unwrap();
    let pmix = read(&py.join("premaster.wav")).unwrap();

    let mr = rr.master.clone().unwrap_or_default();
    let mp = rp.master.clone().unwrap_or_default();
    let pm = &rep["master"];
    println!("\nMaster figures, rust samples | python samples (rust renderer) | python render:");
    println!("  mix before the master {:.2} | {:.2} | {:.2} LUFS, peak {:.2} | {:.2} | {:.2} dBFS", rr.premaster_lufs, rp.premaster_lufs, rep["premaster_lufs"].as_f64().unwrap(), rr.premaster_peak, rp.premaster_peak, rep["premaster_peak"].as_f64().unwrap());
    println!("  master gain {:+.2} | {:+.2} | {:+.2} dB, limiter {:.2} | {:.2} | {:.2} dB, clipped {:.3} | {:.3} | {:.3} %", mr.gain_db, mp.gain_db, pm["gain_db"].as_f64().unwrap(), mr.limiter_gr_db, mp.limiter_gr_db, pm["limiter_gr_db"].as_f64().unwrap(), mr.clipped_samples_pct, mp.clipped_samples_pct, pm["clipped_samples_pct"].as_f64().unwrap());
    println!("  final {:.2} | {:.2} | {:.2} LUFS, {:.2} | {:.2} | {:.2} dBTP", rr.lufs, rp.lufs, rep["lufs"].as_f64().unwrap(), rr.true_peak, rp.true_peak, rep["true_peak"].as_f64().unwrap());

    println!("\nDifferences (rust minus python). total = rust samples and renderer against Python; samples = rust samples against python samples, both in the Rust renderer; renderer = the Rust renderer against Python's, both from python samples.\n");
    println!("| Part | Python RMS dB | RMS total / samples / renderer | LUFS total / samples / renderer | True peak total / samples / renderer | Band max total (Hz) | Null total / samples / renderer |");
    println!("|---|---|---|---|---|---|---|");
    let line = |name: &str, t: &Three| {
        let (bf, bd) = band_max(&t.rr.bands_db, &t.pp.bands_db);
        if t.pp.rms_db < -150.0 && t.rr.rms_db < -150.0 {
            return format!("| {name} | silent | | | | | |");
        }
        format!(
            "| {name} | {:.1} | {} / {} / {} | {} / {} / {} | {} / {} / {} | {:+.2} ({}) | {:.0} / {:.0} / {:.0} |",
            t.pp.rms_db,
            d(t.rr.rms_db, t.pp.rms_db),
            d(t.rr.rms_db, t.rp.rms_db),
            d(t.rp.rms_db, t.pp.rms_db),
            d(t.rr.lufs, t.pp.lufs),
            d(t.rr.lufs, t.rp.lufs),
            d(t.rp.lufs, t.pp.lufs),
            d(t.rr.true_peak, t.pp.true_peak),
            d(t.rr.true_peak, t.rp.true_peak),
            d(t.rp.true_peak, t.pp.true_peak),
            bd,
            bf,
            t.null_total,
            t.null_samples,
            t.null_renderer
        )
    };
    let master3 = three(&rr.audio, &rp.audio, &pmaster);
    let mix3 = three(&rr.premaster, &rp.premaster, &pmix);
    println!("{}", line("master", &master3));
    println!("{}", line("mix before the master", &mix3));
    let mut stem_rows = vec![];
    for t in &song.tracks {
        let (Some(o), Some(p)) = (rr.stems.get(&t.name), rp.stems.get(&t.name)) else { continue };
        let Some(theirs) = read(&py.join("stems").join(format!("{}.wav", t.name))) else { continue };
        let th = three(o, p, &theirs);
        println!("{}", line(&format!("{} ({})", t.name, t.kind), &th));
        let per = |x: &Stereo| bar_levels([&x[0], &x[1]], song.bar_s(), first).iter().map(|b| b.rms_db).collect::<Vec<f64>>();
        stem_rows.push((t.name.clone(), per(o), per(p), per(&theirs)));
    }

    // spectrum per octave
    println!("\nOctave bands, rust minus python dB (total / samples / renderer):\n");
    println!("| Band Hz | Master | Mix before the master |\n|---|---|---|");
    for (i, f) in BANDS.iter().enumerate() {
        let m = &master3;
        let x = &mix3;
        println!(
            "| {f} | {:+.2} / {:+.2} / {:+.2} | {:+.2} / {:+.2} / {:+.2} |",
            m.rr.bands_db[i] - m.pp.bands_db[i],
            m.rr.bands_db[i] - m.rp.bands_db[i],
            m.rp.bands_db[i] - m.pp.bands_db[i],
            x.rr.bands_db[i] - x.pp.bands_db[i],
            x.rr.bands_db[i] - x.rp.bands_db[i],
            x.rp.bands_db[i] - x.pp.bands_db[i]
        );
    }
    let _ = bands_db;

    // per bar
    let bar_s = song.bar_s();
    let bp = bar_levels([&pmaster[0], &pmaster[1]], bar_s, first);
    let bm = bar_levels([&pmix[0], &pmix[1]], bar_s, first);
    let rrm = bar_levels([&rr.premaster[0], &rr.premaster[1]], bar_s, first);
    let rpm = bar_levels([&rp.premaster[0], &rp.premaster[1]], bar_s, first);
    let mut over = vec![];
    let (mut worst, mut worst_mix) = (0f64, 0f64);
    println!("\nBars where the master or the mix before it is over 0.5 dB off (RMS, rust minus python, total / samples / renderer):\n");
    println!("| Bar | Python master dB | Master | Python mix dB | Mix |\n|---|---|---|---|---|");
    for (k, b) in bp.iter().enumerate() {
        let (Some(r1), Some(r2), Some(m1), Some(m2), Some(mm)) = (rr.bars.get(k), rp.bars.get(k), rrm.get(k), rpm.get(k), bm.get(k)) else { continue };
        let dt = r1.rms_db - b.rms_db;
        let dm = m1.rms_db - mm.rms_db;
        worst = if dt.abs() > worst.abs() { dt } else { worst };
        worst_mix = if dm.abs() > worst_mix.abs() { dm } else { worst_mix };
        if dt.abs() > 0.5 || dm.abs() > 0.5 {
            over.push(b.bar);
            println!(
                "| {} | {:.1} | {:+.2} / {:+.2} / {:+.2} | {:.1} | {:+.2} / {:+.2} / {:+.2} |",
                b.bar,
                b.rms_db,
                dt,
                r1.rms_db - r2.rms_db,
                r2.rms_db - b.rms_db,
                mm.rms_db,
                dm,
                m1.rms_db - m2.rms_db,
                m2.rms_db - mm.rms_db
            );
        }
    }
    println!("\nbars: {} compared, {} over 0.5 dB; largest master {:+.2} dB, largest mix {:+.2} dB", bp.len(), over.len(), worst, worst_mix);
    // per-bar stem levels: for the worst bars, which stems moved most
    if !over.is_empty() {
        println!("\nStems that moved most in those bars (RMS dB over -60 dB; samples = rust samples minus python samples, both in the Rust renderer; renderer = the Rust renderer minus Python's, both from python samples):");
        for b in &over {
            let k = (*b - first) as usize;
            let (mut sm, mut rm): (Vec<(String, f64)>, Vec<(String, f64)>) = (vec![], vec![]);
            for (name, o, p, t) in &stem_rows {
                let (Some(a1), Some(a2), Some(a3)) = (o.get(k), p.get(k), t.get(k)) else { continue };
                if *a1 > -60.0 || *a2 > -60.0 || *a3 > -60.0 {
                    sm.push((name.clone(), a1 - a2));
                    rm.push((name.clone(), a2 - a3));
                }
            }
            sm.sort_by(|x, y| y.1.abs().partial_cmp(&x.1.abs()).unwrap());
            rm.sort_by(|x, y| y.1.abs().partial_cmp(&x.1.abs()).unwrap());
            let top = |v: &[(String, f64)]| v.iter().take(4).map(|(n, x)| format!("{n} {x:+.1}")).collect::<Vec<_>>().join(", ");
            println!("  bar {b}: samples: {}; renderer: {}", top(&sm), top(&rm));
        }
    }
}
