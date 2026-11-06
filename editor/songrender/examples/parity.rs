//! Render a song with the Rust renderer from the samples the Python editor built, and compare it
//! with the Python render (`tools/py_dump.py`): per track, the mix before the master, and the
//! master. Also runs the Rust master stage on the Python mix, which checks the master port alone.
//!
//!     cargo run --release -p music-songrender --example parity -- <song.toml> <py dump folder> <out folder> [--retouch <track>]

use music_model::song::Song;
use songrender::compare::{band_max_diff, figures, null_db};
use songrender::master::master_stage;
use songrender::render::{render_song, RenderConfig, RenderRequest, Stereo};
use songrender::samples::{load_audio, write_wav, DumpSamples};
use std::path::{Path, PathBuf};
use std::time::Instant;

fn read(p: &Path) -> Option<Stereo> {
    load_audio(p).ok().map(|d| [d.left().to_vec(), d.right().to_vec()])
}

fn row(name: &str, ours: &Stereo, theirs: &Stereo) -> String {
    let n = ours[0].len().min(theirs[0].len());
    let o = [&ours[0][..n], &ours[1][..n]];
    let t = [&theirs[0][..n], &theirs[1][..n]];
    let fo = figures(o, 48000.0);
    let ft = figures(t, 48000.0);
    if ft.rms_db < -150.0 && fo.rms_db < -150.0 {
        return format!("| {name} | silent | silent | | | | |");
    }
    let d = |a: f64, b: f64| if a.is_finite() && b.is_finite() { format!("{:+.2}", a - b) } else { format!("{a:.1} / {b:.1}") };
    format!(
        "| {name} | {:.1} | {} | {} | {} | {:+.1} | {:.0} |",
        ft.rms_db,
        d(fo.rms_db, ft.rms_db),
        d(fo.lufs, ft.lufs),
        d(fo.true_peak, ft.true_peak),
        band_max_diff(&fo.bands_db, &ft.bands_db),
        null_db(o, t)
    )
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 3 {
        eprintln!("usage: parity <song.toml> <py dump folder> <out folder> [--retouch <track>]");
        std::process::exit(2);
    }
    let song = Song::load(Path::new(&a[0])).unwrap_or_else(|e| panic!("{e}"));
    let py = PathBuf::from(&a[1]);
    let out = PathBuf::from(&a[2]);
    let retouch = a.iter().position(|x| x == "--retouch").map(|i| a[i + 1].clone());
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let cfg = RenderConfig::new(&repo);
    let mut samples = DumpSamples::open(&py).unwrap_or_else(|e| panic!("{e}"));
    let rep: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(py.join("report.json")).unwrap()).unwrap();
    let (first, last) = (rep["first"].as_i64().unwrap(), rep["last"].as_i64().unwrap());
    let req = RenderRequest { first, last, stems: true, master: true };
    // first pass loads the samples; the timed one is the second (samples in memory, as Python's were)
    let t0 = Instant::now();
    let _ = render_song(&song, &mut samples, &cfg, &RenderRequest { first, last: first, stems: false, master: false });
    let load_s = t0.elapsed().as_secs_f64();
    let r = render_song(&song, &mut samples, &cfg, &req).unwrap_or_else(|e| panic!("{e}"));
    println!("rust render: {:.2} s total (graph {:.2} s, engine {:.2} s, master {:.2} s); sample loading before it {:.2} s", r.seconds, r.map_s, r.engine_s, r.master_s, load_s);
    println!("python render: {:.2} s", rep["render_s"].as_f64().unwrap_or(f64::NAN));
    write_wav(&out.join("master.wav"), [&r.audio[0], &r.audio[1]], 32).unwrap();
    write_wav(&out.join("premaster.wav"), [&r.premaster[0], &r.premaster[1]], 32).unwrap();
    for (k, v) in &r.stems {
        write_wav(&out.join("stems").join(format!("{k}.wav")), [&v[0], &v[1]], 32).unwrap();
    }
    let m = r.master.clone().unwrap_or_default();
    let pm = &rep["master"];
    println!(
        "figures, rust | python: premaster LUFS {:.2} | {:.2}, premaster peak {:.2} | {:.2}, gain {:+.2} | {:+.2}, limiter {:.2} | {:.2}, clip over {:.2} | {:.2}, clipped {:.3}% | {:.3}%, LUFS {:.2} | {:.2}, true peak {:.2} | {:.2}",
        r.premaster_lufs,
        rep["premaster_lufs"].as_f64().unwrap(),
        r.premaster_peak,
        rep["premaster_peak"].as_f64().unwrap(),
        m.gain_db,
        pm["gain_db"].as_f64().unwrap(),
        m.limiter_gr_db,
        pm["limiter_gr_db"].as_f64().unwrap(),
        m.clip_over_db,
        pm["clip_over_db"].as_f64().unwrap(),
        m.clipped_samples_pct,
        pm["clipped_samples_pct"].as_f64().unwrap(),
        r.lufs,
        rep["lufs"].as_f64().unwrap(),
        r.true_peak,
        rep["true_peak"].as_f64().unwrap()
    );
    println!("\n| Part | Python level dB | Level | LUFS | True peak | Band max | Null dB |\n|---|---|---|---|---|---|---|");
    let pmix = read(&py.join("premaster.wav")).unwrap();
    let pmaster = read(&py.join("master.wav")).unwrap();
    println!("{}", row("master", &r.audio, &pmaster));
    println!("{}", row("mix before the master", &r.premaster, &pmix));
    // the master port alone: our master stage on the Python mix
    let t1 = Instant::now();
    let (y, info) = master_stage([&pmix[0], &pmix[1]], pm["target_lufs"].as_f64().unwrap());
    println!("{}", row("master stage on the Python mix", &y, &pmaster));
    println!("(master stage alone: {:.2} s; gain {:+.2}, limiter {:.2}, steps {})", t1.elapsed().as_secs_f64(), info.gain_db, info.limiter_gr_db, info.steps);
    for t in &song.tracks {
        let Some(ours) = r.stems.get(&t.name) else { continue };
        let Some(theirs) = read(&py.join("stems").join(format!("{}.wav", t.name))) else { continue };
        println!("{}", row(&format!("{} ({})", t.name, t.kind), ours, &theirs));
    }
    if let Some(tn) = retouch {
        let mut s2 = song.clone();
        let v = s2.track(&tn).unwrap().volume_db.v;
        s2.set_track(&tn, |t| t.volume_db = music_model::song::Num::f(v - 1.0)).unwrap();
        let r2 = render_song(&s2, &mut samples, &cfg, &RenderRequest { first, last, stems: false, master: true }).unwrap();
        println!(
            "\nafter {tn} volume -1 dB: rust {:.2} s (engine {:.2} s, master {:.2} s); python {:.2} s",
            r2.seconds,
            r2.engine_s,
            r2.master_s,
            rep["retouch_s"].as_f64().unwrap_or(f64::NAN)
        );
    }
}
