//! A whole song rendered without the master stage, written as a 32-bit float WAV (48 kHz), so the
//! master can be measured on it (`audit_master -- <premaster.wav>`), by this code and by older
//! code alike.
//!
//!     cargo run --release -p music-songrender --example render_premaster -- <song.toml> <out.wav>

use music_model::song::Song;
use songrender::edits::{EditConfig, Editor};
use songrender::render::{render_song, RenderConfig, RenderRequest};
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() != 2 {
        eprintln!("usage: render_premaster <song.toml> <out.wav>");
        std::process::exit(2);
    }
    let song = Song::load(Path::new(&a[0])).unwrap_or_else(|e| panic!("{e}"));
    let settings = music_model::settings::load(None).unwrap_or_else(|e| panic!("{e}"));
    let repo = settings.code.clone();
    let mut ed = Editor::new(EditConfig::with_tools(&repo, &settings.tools, &settings.plugin_folders));
    let (first, last) = (1, song.info.bars);
    let req = RenderRequest { first, last, stems: false, master: false };
    let r = render_song(&song, &mut ed, &RenderConfig::new(&repo), &req).unwrap_or_else(|e| panic!("{e}"));
    songrender::samples::write_wav(Path::new(&a[1]), [&r.premaster[0], &r.premaster[1]], 32).unwrap_or_else(|e| panic!("{e}"));
    println!("{}: bars {first}-{last}, {:.1} s, {:.2} LUFS before the master", a[0], r.premaster[0].len() as f64 / 48000.0, r.premaster_lufs);
}
