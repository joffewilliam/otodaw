//! Runs the app's sample library scan headless, for comparisons and checks. No window, no sound.
//!
//!     scan_index <settings.toml> [--libs <folder>]
//!
//! `--libs` reads that folder instead of `<tools>/libs`. The index is written to
//! `<tools>/cache/library_index.json` of the settings file.

use editor_core::{samples_scan, settings};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

fn main() {
    let mut args = std::env::args().skip(1);
    let Some(file) = args.next() else {
        eprintln!("usage: scan_index <settings.toml> [--libs <folder>]");
        std::process::exit(2);
    };
    let libs: Option<PathBuf> = match (args.next().as_deref(), args.next()) {
        (Some("--libs"), Some(p)) => Some(PathBuf::from(p)),
        _ => None,
    };
    let code = settings::code_folder();
    let s = settings::Settings::load_from(Path::new(&file), &code).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(2);
    });
    let print = |l: &str| println!("{l}");
    let r = match libs {
        None => samples_scan::run(&s, &print),
        Some(libs) => {
            let cfg = music_library::index::BuildConfig { libs, ..samples_scan::config(&s) };
            music_library::index::build_index_logged(&cfg, &music_library::Library::index_path(&s.tools), &AtomicBool::new(false), &print)
        }
    };
    match r {
        Ok(r) => println!("measured {} reused {} unreadable {} in {:.1} s", r.stats.measured, r.stats.reused, r.unreadable.len(), r.elapsed.as_secs_f64()),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
