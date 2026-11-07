//! How long a render takes with the per-track cache against a full render, for a whole song:
//! the full render, the first cached render (it records every track), the same song again, and
//! one-track changes. Each cached render is checked against a full render of the same song, bit
//! for bit.
//!
//!     cargo run --release -p music-songrender --example cache_speed -- <song.toml> <rust cache root> [<track> ...]
//!
//! The cache root holds the Rust editor's built samples (song_parity fills it); the tracks are
//! the ones to change (default: the first plain track with clips).

use music_model::song::{Num, Song};
use songrender::edits::{EditConfig, Editor};
use songrender::render::{render_song, render_song_cached, RenderConfig, RenderRequest, Rendered};
use songrender::RenderCache;
use std::path::{Path, PathBuf};

fn bits(x: &[Vec<f32>; 2]) -> Vec<u32> {
    x.iter().flat_map(|c| c.iter().map(|v| v.to_bits())).collect()
}

fn same(a: &Rendered, b: &Rendered) -> bool {
    bits(&a.audio) == bits(&b.audio) && bits(&a.premaster) == bits(&b.premaster) && a.stems.iter().all(|(n, s)| b.stems.get(n).is_some_and(|t| bits(s) == bits(t)))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 2 {
        eprintln!("usage: cache_speed <song.toml> <rust cache root> [<track> ...]");
        std::process::exit(2);
    }
    let song = Song::load(Path::new(&a[0])).unwrap_or_else(|e| panic!("{e}"));
    let root = PathBuf::from(&a[1]);
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let cfg = RenderConfig::new(&repo);
    let req = RenderRequest { first: 1, last: song.info.bars, stems: true, master: true };
    let ecfg = EditConfig::new(&repo).unwrap_or_else(|e| panic!("{e}")).cache_root(&root);
    let mut ed = Editor::new(ecfg);
    for name in song.samples.keys() {
        ed.new_request();
        ed.sample(&song, name).unwrap_or_else(|e| panic!("sample {name}: {}", e.text()));
    }
    let tracks: Vec<String> = if a.len() > 2 {
        a[2..].to_vec()
    } else {
        song.tracks.iter().find(|t| t.kind == "track" && song.clips.iter().any(|c| c.track == t.name)).map(|t| vec![t.name.clone()]).unwrap_or_default()
    };
    println!("{}: {} tracks, bars 1-{}, {} engine threads", song.info.name, song.tracks.len(), song.info.bars, cfg.threads);
    println!("\n| Render | Seconds | Engine s | Tracks rendered | Same as full |\n|---|---|---|---|---|");
    let row = |what: &str, r: &Rendered, check: Option<&Rendered>| {
        let n = song.tracks.len() - r.cached.len();
        let ok = check.map(|f| if same(f, r) { "yes" } else { "NO" }).unwrap_or("-");
        println!("| {what} | {:.2} | {:.2} | {n} of {} | {ok} |", r.seconds, r.engine_s, song.tracks.len());
    };
    // one render result at a time besides the full one: each holds every stem
    let full = render_song(&song, &mut ed, &cfg, &req).unwrap();
    row("full, no cache", &full, None);
    let mut cache = RenderCache::new();
    let r = render_song_cached(&song, &mut ed, &cfg, &req, &mut cache).unwrap();
    row("cached, cold (records every track)", &r, Some(&full));
    drop(r);
    let r = render_song_cached(&song, &mut ed, &cfg, &req, &mut cache).unwrap();
    row("cached, nothing changed", &r, Some(&full));
    drop(r);
    println!("\ncache: {} tracks, {:.0} MB of audio\n", cache.len(), cache.bytes() as f64 / 1e6);    let changes: Vec<(String, Box<dyn Fn(&mut Song)>)> = tracks
        .iter()
        .flat_map(|n| {
            let (n1, n2, n3) = (n.clone(), n.clone(), n.clone());
            let v: Vec<(String, Box<dyn Fn(&mut Song)>)> = vec![
                (format!("{n} volume -1 dB"), Box::new(move |s: &mut Song| s.tracks.iter_mut().find(|t| t.name == n1).unwrap().volume_db.v -= 1.0)),
                (
                    format!("{n} first clip gain -1 dB"),
                    Box::new(move |s: &mut Song| {
                        let c = s.clips.iter_mut().find(|c| c.track == n2).unwrap();
                        c.gain_db = Num::f(c.gain_db.v - 1.0);
                    }),
                ),
                (format!("{n} effect added"), Box::new(move |s: &mut Song| s.tracks.iter_mut().find(|t| t.name == n3).unwrap().fx.push("eq lowcut 25Hz".into()))),
            ];
            v
        })
        .collect();
    for (what, change) in &changes {
        let mut s = song.clone();
        change(&mut s);
        let f = render_song(&s, &mut ed, &cfg, &req).unwrap();
        row(&format!("full: {what}"), &f, None);
        // from the base song's cache, as an editor would
        let r = render_song_cached(&s, &mut ed, &cfg, &req, &mut cache).unwrap();
        row(&format!("cached: {what}"), &r, Some(&f));
        drop((f, r));
        // and back (undo), which puts the cache back to the base song
        let r = render_song_cached(&song, &mut ed, &cfg, &req, &mut cache).unwrap();
        row(&format!("cached: {what}, undone"), &r, Some(&full));
    }
}