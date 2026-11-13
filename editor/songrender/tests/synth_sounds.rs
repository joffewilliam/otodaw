//! `resample synth` on the built-in synth and instruments (tools/music/sound_recipes): every
//! riddim recipe makes a sound at the level its test note sets, on the note asked for; a seed
//! always makes the same sound and another seed another; drum pieces and instrument parts play
//! synth presets and instrument files; mistakes are told plainly. Recipe picking by words and
//! the recipe format's checks are unit tests in src/edits/recipe.rs.
//!
//! Run: cargo test -p music-songrender --test synth_sounds

use music_model::seams::{SampleBuilder, SeamError};
use music_model::song::Song;
use songrender::edits::{EditConfig, Editor};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..")
}

fn folder(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("songrender_synth_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A song of `genre` at 120 bpm in F minor with these samples, and an editor with its own cache.
fn setup(tag: &str, genre: &str, samples: &str) -> (PathBuf, Song, Editor) {
    let d = folder(tag);
    let text = format!("[song]\nname = \"t\"\ngenre = \"{genre}\"\nbpm = 120.0\nkey = \"F minor\"\nbars = 4\n\n{samples}");
    std::fs::write(d.join("t.song.toml"), &text).unwrap();
    let song = Song::load(&d.join("t.song.toml")).unwrap();
    let cfg = EditConfig::with_tools(&repo(), &d.join("tools")).cache_root(&d.join("cache"));
    (d, song, Editor::new(cfg))
}

fn sample(name: &str, edit: &str) -> String {
    format!("[samples.{name}]\nfrom = \"resample\"\nedits = [\"{edit}\"]\n\n")
}

fn user(r: Result<music_model::seams::BuiltSample, SeamError>) -> String {
    match r {
        Err(SeamError::User(s)) => s,
        other => panic!("not a user error: {other:?}"),
    }
}

fn note_name(key: i64) -> String {
    let names = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{}", names[(key % 12) as usize], key / 12 - 1)
}

/// The riddim recipes: (part, recipe, test note, played as a chord).
fn riddim() -> Vec<(String, String, i64, bool)> {
    let text = std::fs::read_to_string(repo().join("tools/music/sound_recipes/riddim.toml")).unwrap();
    let doc: toml::Table = toml::from_str(&text).unwrap();
    let mut out = vec![];
    for (part, t) in &doc {
        if part == "drums" || part == "instruments" {
            continue;
        }
        for (name, r) in t.as_table().unwrap() {
            out.push((part.clone(), name.clone(), r["test_note"].as_integer().unwrap(), r.get("test_chord").is_some()));
        }
    }
    out
}

/// Every recipe builds. On its test note held as long as the level test holds it (1 s, two beats
/// at 120 bpm), the peak is the level test's -12 dB; a chord's single note is quieter. The length
/// is the hold and the release's tail.
#[test]
fn every_riddim_recipe_builds_at_its_level() {
    let all = riddim();
    assert_eq!(all.len(), 10, "{all:?}");
    let samples: String = all.iter().map(|(part, r, note, _)| sample(r, &format!("resample synth {part} recipe={r} note={} beats=2", note_name(*note)))).collect();
    let (_d, song, mut ed) = setup("all", "riddim", &samples);
    for (part, r, _, chord) in &all {
        let b = ed.build(&song, r).unwrap_or_else(|e| panic!("{part} {r}: {e:?}"));
        if *chord {
            assert!(b.peak_db < -12.0 && b.peak_db > -24.0, "{r}: peak {}", b.peak_db);
        } else {
            assert!((b.peak_db + 12.0).abs() < 0.06, "{r}: peak {}", b.peak_db);
        }
        assert!(b.frames >= 2 * 48000, "{r}: {} frames", b.frames);
    }
}

/// The sub plays the note asked for: a sine on F1 measures 43.65 Hz.
#[test]
fn the_sub_is_on_its_note() {
    let (_d, song, mut ed) = setup("pitch", "riddim", &sample("s", "resample synth sub recipe=clean_sine_sub note=F1 beats=2"));
    let b = ed.sample(&song, "s").unwrap();
    let m: Vec<f64> = b.data.left().iter().zip(b.data.right()).map(|(l, r)| (*l as f64 + *r as f64) / 2.0).collect();
    let f = songrender::analysis::yin_pitch(&m, 48000.0, 25.0, 4200.0, 0.1, 0.5, 0.12).expect("a pitch");
    let want = 440.0 * 2f64.powf((29.0 - 69.0) / 12.0);
    assert!((1200.0 * (f / want).log2()).abs() < 5.0, "{f} Hz, want {want}");
}

/// The same seed makes the same sound in a new editor with an empty cache; another seed draws
/// other values; the key root in octave 2 is the note when none is given.
#[test]
fn a_seed_always_makes_the_same_sound() {
    let samples = sample("a", "resample synth growl recipe=fold_talker seed=4") + &sample("b", "resample synth growl recipe=fold_talker seed=5") + &sample("c", "resample synth growl recipe=fold_talker seed=4 note=F2");
    let (_d, song, mut ed) = setup("seed", "riddim", &samples);
    let (_e, _, mut again) = setup("seed_again", "riddim", &samples);
    let a = ed.sample(&song, "a").unwrap();
    let a2 = again.sample(&song, "a").unwrap();
    assert!(a.data.left() == a2.data.left() && a.data.right() == a2.data.right(), "the same seed rendered differently");
    let b = ed.sample(&song, "b").unwrap();
    assert!(a.data.left() != b.data.left(), "seeds 4 and 5 made the same sound");
    let c = ed.sample(&song, "c").unwrap();
    assert!(a.data.left() == c.data.left(), "the default note is not F2");
}

const KIT: &str = r#"name = "Test kit"
family = "drums"
kind = "kit"
licence = "CC0-1.0"

[key_names]
51 = "Kick"

[[zones]]
file = "kick.wav"
root = 51
"#;

const KEYS: &str = r#"name = "Test keys"
family = "keys"
kind = "pitched"
range = [48, 72]
licence = "CC0-1.0"

[envelope]
attack_ms = 1
release_ms = 30

[[zones]]
file = "tone.wav"
root = 58.5063711
keys = [48, 72]
loop = [9600, 38400]
"#;

const SOUNDS: &str = r#"[growl.plain]
test_note = 41
[growl.plain.set]
"A shape" = "saw"

[drums.kick]
choices = [{ instrument = "test_kit", note = 51 }]
[drums.snare]
choices = [{ synth = "Synth snare", note = 60 }]

[instruments]
keys = ["test_keys"]
gone = ["not_installed"]
"#;

fn wav(path: &Path, x: &[f32]) {
    let spec = hound::WavSpec { channels: 1, sample_rate: 48000, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for v in x {
        w.write_sample((*v as f64 * 8_388_607.0).round() as i32).unwrap();
    }
    w.finalize().unwrap();
}

/// Drum pieces and instrument parts play their synth preset or instrument file at the test
/// level; a missing instrument, a note it has no samples for and an unknown part are told.
#[test]
fn drums_and_instruments() {
    let d = folder("inst");
    let sine = |amp: f32, n: usize, tau: f64| -> Vec<f32> { (0..n).map(|i| amp * (2.0 * std::f64::consts::PI * i as f64 / 200.0).sin() as f32 * (-(i as f64) / (tau * 48000.0)).exp() as f32).collect() };
    let kit = d.join("instruments/test_kit");
    std::fs::create_dir_all(&kit).unwrap();
    std::fs::write(kit.join("instrument.toml"), KIT).unwrap();
    wav(&kit.join("kick.wav"), &sine(0.3, 24000, 0.15));
    let keys = d.join("instruments/test_keys");
    std::fs::create_dir_all(&keys).unwrap();
    std::fs::write(keys.join("instrument.toml"), KEYS).unwrap();
    wav(&keys.join("tone.wav"), &sine(0.1, 48000, 1e9));
    music_model::instfile::set_folders(Some(vec![d.join("instruments")]));
    std::fs::create_dir_all(d.join("genres")).unwrap();
    std::fs::write(d.join("genres/t.toml"), "[meta]\nid = \"t\"\n").unwrap();
    std::fs::create_dir_all(d.join("sounds")).unwrap();
    std::fs::write(d.join("sounds/t.toml"), SOUNDS).unwrap();

    let samples = [
        sample("kick", "resample synth drums.kick beats=2"),
        sample("snare", "resample synth drums.snare beats=2"),
        sample("keys", "resample synth keys note=C4 beats=2"),
        sample("gone", "resample synth gone"),
        sample("low", "resample synth keys note=C1"),
        sample("flute", "resample synth flute"),
        sample("drums", "resample synth drums"),
        sample("recipe", "resample synth drums.kick recipe=plain"),
    ]
    .concat();
    let text = format!("[song]\nname = \"t\"\ngenre = \"t\"\nbpm = 120.0\nkey = \"F minor\"\nbars = 4\n\n{samples}");
    std::fs::write(d.join("t.song.toml"), &text).unwrap();
    let song = Song::load(&d.join("t.song.toml")).unwrap();
    let mut cfg = EditConfig::with_tools(&repo(), &d.join("tools")).cache_root(&d.join("cache"));
    cfg.genres = d.join("genres");
    cfg.recipes = d.join("sounds");
    let mut ed = Editor::new(cfg);
    for n in ["kick", "snare", "keys"] {
        let b = ed.build(&song, n).unwrap_or_else(|e| panic!("{n}: {e:?}"));
        assert!((b.peak_db + 12.0).abs() < 0.06, "{n}: peak {}", b.peak_db);
    }
    assert_eq!(user(ed.build(&song, "gone")), "the instrument 'not_installed' isn't installed");
    assert!(user(ed.build(&song, "low")).contains("Test keys has no samples for C1"));
    assert_eq!(user(ed.build(&song, "flute")), "no sound for the part 'flute'; parts: growl, drums.kick, drums.snare, keys, gone");
    assert_eq!(user(ed.build(&song, "drums")), "drums are several sounds; use one piece: drums.kick, drums.snare");
    assert!(user(ed.build(&song, "recipe")).starts_with("recipe= is for the synth parts (growl, sub, lead, pad, fx), not drums.kick"));

    // a changed instrument file makes a new sample
    let before = ed.cache_file(&song, "kick").unwrap();
    std::fs::write(kit.join("instrument.toml"), KIT.replace("Test kit", "Test kit 2")).unwrap();
    music_model::instfile::set_folders(Some(vec![d.join("instruments")]));
    assert_ne!(ed.cache_file(&song, "kick").unwrap(), before);
}

/// A genre without sounds says so.
#[test]
fn a_genre_without_sounds() {
    let (_d, song, mut ed) = setup("lofi", "lofi_hip_hop", &sample("g", "resample synth growl"));
    assert_eq!(user(ed.build(&song, "g")), "no synth sounds for the genre 'lofi_hip_hop' yet");
}
