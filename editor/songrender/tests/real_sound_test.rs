//! The sound test with the installed Surge XT and sfizz (opt-in).
//!
//! Build the host first (`cargo build -p music-plughost`), then:
//! `cargo test -p music-songrender --test real_sound_test -- --ignored --test-threads 1 --nocapture`
//!
//! The settings, plugin list and kept results are in a scratch folder. Its tools folder links to
//! the real one's sample libraries and plugins (`MUSIC_TOOLS_DIR`, default `D:\New folder\tools\music`)
//! but has its own `cache`, so the user's kept results are not read or written.
#![cfg(windows)]

use music_model::seams::{Plugins, SoundFacts};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

struct Setup {
    surge: String,
    sfizz: String,
}

fn real_tools() -> PathBuf {
    PathBuf::from(std::env::var("MUSIC_TOOLS_DIR").unwrap_or_else(|_| r"D:\New folder\tools\music".into()))
}

/// A directory junction `link` to `target`: it needs no rights a test doesn't have.
fn link_folder(link: &Path, target: &Path) {
    if link.exists() {
        return;
    }
    let ok = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(link).arg(target).output().map(|o| o.status.success()).unwrap_or(false);
    assert!(ok, "couldn't link {} to {}", link.display(), target.display());
}

/// Scratch settings, plugin list and kept results; Surge XT and sfizz scanned. Once per run.
fn setup() -> &'static Setup {
    static S: OnceLock<Setup> = OnceLock::new();
    S.get_or_init(|| {
        let host = songrender::edits::surge::host_exe();
        assert!(host.is_file(), "build the host first: cargo build -p music-plughost ({})", host.display());
        let real = real_tools();
        let dir = std::env::temp_dir().join("music-sound-test");
        let tools = dir.join("tools");
        std::fs::create_dir_all(tools.join("cache")).unwrap();
        // every folder of the real tools folder but its cache
        for e in std::fs::read_dir(&real).unwrap().flatten() {
            let name = e.file_name();
            if e.path().is_dir() && name != "cache" {
                link_folder(&tools.join(&name), &e.path());
            }
        }
        let _ = std::fs::remove_file(tools.join("cache").join("sound_checks.json"));
        let settings = dir.join("settings.toml");
        std::fs::write(&settings, format!("tools = \"{}\"\n", tools.to_string_lossy().replace('\\', "/"))).unwrap();
        std::env::set_var("MUSIC_SETTINGS", &settings);
        std::env::set_var("LOCALAPPDATA", dir.join("local"));
        let scan_file = dir.join("scan.json");
        let _ = std::fs::remove_file(&scan_file);
        std::env::set_var("MUSIC_PLUGIN_SCAN", &scan_file);
        let opts = plughost::scan::ScanOptions { exe: host, ..Default::default() };
        let mut cache = plughost::scan::ScanCache::load(&scan_file);
        let mut ids = vec![];
        for (file, name) in [(real.join("surge-xt").join("Surge Synth Team").join("Surge XT.vst3"), "Surge XT"), (real.join("sfizz_x").join("commoncf").join("VST3").join("sfizz.vst3"), "sfizz")] {
            let file = std::env::var(format!("{}_VST3", name.split(' ').next().unwrap().to_uppercase())).unwrap_or_else(|_| file.to_string_lossy().to_string());
            let scan = plughost::scan::scan_one(&file, plughost::Format::Vst3, 0, 0, &opts);
            assert_eq!(scan.status, plughost::scan::ScanStatus::Ok, "scan of {file}: {:?}", scan.error);
            let entry = plugdev::PluginRegistry::from_scan(&[scan.clone()]).entries.into_iter().find(|e| e.name == name).unwrap_or_else(|| panic!("{name} in {file}"));
            ids.push(entry.id);
            cache.entries.push(scan);
        }
        // other plugins to look at with `named_sounds`: MORE_VST3=<file>;<file>
        for file in std::env::var("MORE_VST3").unwrap_or_default().split(';').filter(|f| !f.is_empty()) {
            let scan = plughost::scan::scan_one(file, plughost::Format::Vst3, 0, 0, &opts);
            assert_eq!(scan.status, plughost::scan::ScanStatus::Ok, "scan of {file}: {:?}", scan.error);
            cache.entries.push(scan);
        }
        cache.save(&scan_file).unwrap();
        music_model::seams::set_plugins(songrender::plugins::catalog);
        Setup { surge: ids[0].clone(), sfizz: ids[1].clone() }
    })
}

fn check(p: &mut dyn Plugins, id: &str, preset: &str) -> (SoundFacts, f64) {
    let t0 = std::time::Instant::now();
    let f = p.check_sound(id, Some(preset)).unwrap_or_else(|e| panic!("{preset}: {e:?}")).expect("this program tests sounds");
    (f, t0.elapsed().as_secs_f64())
}

/// The sound tested now, whatever is kept.
fn test(p: &mut dyn Plugins, id: &str, preset: &str) -> SoundFacts {
    p.test_sound(id, Some(preset)).unwrap_or_else(|e| panic!("{preset}: {e:?}")).expect("this program tests sounds")
}

/// The lowest and highest key of a sampled instrument in the catalogue (`"36 38 42"` or `"16-71"`).
fn catalogue_range(p: &mut dyn Plugins, name: &str) -> (i64, i64) {
    let d = p.sampled().unwrap().into_iter().find(|d| d.name == name).unwrap_or_else(|| panic!("{name} is not in the catalogue"));
    let keys: Vec<i64> =d.keys.split([' ', '-']).filter_map(|k| k.parse().ok()).collect();
    (*keys.iter().min().expect("catalogue keys"), *keys.iter().max().unwrap())
}

/// The six sampled instruments that were kept as silent: each sounds, on its catalogue keys.
#[test]
#[ignore = "requires installed Surge XT, sfizz and music-plughost (cargo build -p music-plughost)"]
fn the_drum_instruments_sound_on_their_keys() {
    let s = setup();
    let mut p = music_model::seams::make_plugins();
    for name in ["drumkit", "swirly_cajon", "swirly_cowbell", "swirly_bongos", "swirly_djembe", "swirly_darbouka"] {
        let (lo, hi) = catalogue_range(p.as_mut(), name);
        let f = test(p.as_mut(), &s.sfizz, name);
        println!("{name}: catalogue {lo}-{hi}, test {}-{}, pitch {:?}, noise {}, fade {} ms, loaded in {} ms", f.low, f.high, f.pitch, f.noise, f.decay_ms, f.load_ms);
        assert!(f.sounds && !f.not_loaded, "{name}: {f:?}");
        assert_eq!((f.low, f.high), (lo, hi), "{name}: {f:?}");
    }
}

/// The lowest and highest key that play are the catalogue's, for instruments with a long fade
/// (pianos), a short one (xylophone) and a narrow range (bass).
#[test]
#[ignore = "requires installed Surge XT, sfizz and music-plughost (cargo build -p music-plughost)"]
fn sampled_ranges_match_the_catalogue() {
    let s = setup();
    let mut p = music_model::seams::make_plugins();
    for name in ["upright_piano", "grand_piano", "upright_bass", "xylophone", "glockenspiel"] {
        let (lo, hi) = catalogue_range(p.as_mut(), name);
        let f = test(p.as_mut(), &s.sfizz, name);
        println!("{name}: catalogue {lo}-{hi}, test {}-{}, pitch {:?} {:+} semitones {:+} cents", f.low, f.high, f.pitch, f.off_semis, f.off_cents);
        assert!(f.sounds, "{name}: {f:?}");
        assert!(f.low.abs_diff(lo) <= 2 && f.high.abs_diff(hi) <= 2, "{name}: catalogue {lo}-{hi}, {f:?}");
    }
}

/// Surge XT factory patches whose pitch is known from their settings. A patch whose sound
/// moves on its own clock differs from run to run: its pitch may be left open, never wrong.
#[test]
#[ignore = "requires installed Surge XT, sfizz and music-plughost (cargo build -p music-plughost)"]
fn surge_patches_get_their_pitch() {
    let s = setup();
    let mut p = music_model::seams::make_plugins();
    // name, pitch, semitones from the key, the same every run
    let wanted: [(&str, &str, i64, bool); 11] = [
        // oscillator 1 an octave down, its sub oscillator (another octave down) at full level
        ("Basses/Attacky", "follows", -24, true),
        // the scene an octave down, oscillator 2 another one
        ("Basses/FM Bass 1", "follows", -24, true),
        // the sub oscillator at half level
        ("Leads/Cray", "follows", -12, true),
        // the scene an octave down
        ("Leads/Resofest 1", "follows", -12, false),
        // the scene an octave up, oscillator 2 an octave down
        ("Brass/Buggy Brass", "follows", 0, true),
        ("Polysynths/Ruler", "follows", 0, false),
        ("Keys/EP 1", "follows", 0, true),
        // chords on one key
        ("Chords/Minor 7", "many", 0, true),
        ("Chords/Maj-Min Saw", "many", 0, true),
        // its noise differs from run to run
        ("Chords/Tek Stab", "many", 0, false),
        // a sequence of pitches on one key
        ("Sequences/Bell Seq", "many", 0, false),
    ];
    let mut wrong = vec![];
    for (name, kind, semis, steady) in wanted {
        let f = test(p.as_mut(), &s.surge, name);
        println!("{name}: {:?} {:+} semitones {:+} cents, keys {}-{}", f.pitch, f.off_semis, f.off_cents, f.low, f.high);
        let right = (f.pitch.as_str(), f.off_semis) == (kind, semis) && f.off_cents.abs() <= 15.0;
        if !(right || (!steady && f.pitch.is_empty())) {
            wrong.push(format!("{name}: wants {kind} {semis}, got {f:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The sounds named in `SOUNDS` (`surge:<preset>`, `sfizz:<instrument>`, or `<start of a plugin's
/// name>:<preset>` for a plugin in `MORE_VST3`; `;` between them), tested now whatever is kept:
/// for looking at one sound.
#[test]
#[ignore = "requires installed Surge XT, sfizz and music-plughost (cargo build -p music-plughost)"]
fn named_sounds() {
    let s = setup();
    let mut p = music_model::seams::make_plugins();
    let list = p.list().unwrap();
    for one in std::env::var("SOUNDS").unwrap_or_default().split(';').filter(|x| !x.is_empty()) {
        let (plugin, preset) = one.split_once(':').expect("surge:<preset> or sfizz:<instrument>");
        let id = match plugin {
            "sfizz" => s.sfizz.clone(),
            "surge" => s.surge.clone(),
            name => list.iter().find(|d| d.kind == "instrument" && d.name.to_lowercase().starts_with(&name.to_lowercase())).unwrap_or_else(|| panic!("no instrument plugin '{name}'")).id.clone(),
        };
        let t0 = std::time::Instant::now();
        let f = p.test_sound(&id, Some(preset)).unwrap_or_else(|e| panic!("{preset}: {e:?}")).unwrap();
        println!("{:6.2} s  {one}: {f:?}", t0.elapsed().as_secs_f64());
    }
}

#[test]
#[ignore = "requires installed Surge XT, sfizz and music-plughost (cargo build -p music-plughost)"]
fn time_per_sound() {
    let s = setup();
    let mut p = music_model::seams::make_plugins();
    let surge = p.presets(&s.surge).unwrap();
    let every: usize = std::env::var("EVERY").ok().and_then(|v| v.parse().ok()).unwrap_or(20);
    let mut total = 0.0;
    let mut n = 0;
    for name in surge.iter().step_by(every) {
        let (f, t) = check(p.as_mut(), &s.surge, name);
        println!("{t:6.2} s  {name}: {f:?}");
        total += t;
        n += 1;
    }
    println!("Surge XT: {n} sounds, {:.2} s each", total / n as f64);
    let (mut total, mut n) = (0.0, 0);
    for d in p.sampled().unwrap() {
        let (f, t) = check(p.as_mut(), &s.sfizz, &d.name);
        println!("{t:6.2} s  {} [{}]: {f:?}", d.name, d.keys);
        total += t;
        n += 1;
    }
    println!("sfizz: {n} sounds, {:.2} s each", total / n as f64);
}
