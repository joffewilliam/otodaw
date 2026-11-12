//! The sample editor on its own files: edit chains, the cache files, a changed source, loops and
//! errors. Each test makes its own folder with a generated source WAV.

use music_model::seams::{SampleBuilder, SeamError};
use music_model::song::Song;
use songrender::edits::{EditConfig, Editor};
use songrender::samples::{write_wav, SampleSource};
use std::path::{Path, PathBuf};

fn folder(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("songrender_edits_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A decaying 110 Hz tone with a click every 0.25 s, 1 s long.
fn tone(path: &Path, f: f64) {
    let n = 48000;
    let l: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / 48000.0;
            let click = if i % 12000 < 48 { 0.6 } else { 0.0 };
            (0.4 * (2.0 * std::f64::consts::PI * f * t).sin() * (-t * 2.0).exp() + click * (1.0 - (i % 12000) as f64 / 48.0)) as f32
        })
        .collect();
    let r: Vec<f32> = l.iter().map(|v| v * 0.8).collect();
    write_wav(path, [&l, &r], 32).unwrap();
}

fn setup(tag: &str, samples: &str) -> (PathBuf, Song, Editor) {
    let d = folder(tag);
    tone(&d.join("tone.wav"), 110.0);
    let text = format!("[song]\nname = \"t\"\nbpm = 120.0\nbars = 4\n\n{samples}");
    std::fs::write(d.join("t.song.toml"), &text).unwrap();
    let song = Song::load(&d.join("t.song.toml")).unwrap();
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let cfg = EditConfig::with_tools(&repo, &d.join("tools"), &[]).cache_root(&d.join("cache"));
    (d, song, Editor::new(cfg))
}

#[test]
fn chain_and_cache() {
    let (d, song, mut ed) = setup(
        "chain",
        "[samples.a]\nfrom = \"tone.wav\"\nedits = [\"trim 0 2b\", \"fade out 100ms\", \"chop beats 0.5\", \"normalize -6\"]\n",
    );
    let b = ed.build(&song, "a").unwrap();
    // 2 beats at 120 bpm: the whole 1 s source, then 4 slices of half a beat
    assert_eq!(b.frames, 48000);
    assert_eq!(b.slices, vec![(0, 12000), (12000, 24000), (24000, 36000), (36000, 48000)]);
    assert!((b.peak_db + 6.0).abs() < 1e-4, "{}", b.peak_db);
    assert_eq!(ed.take_built(), vec!["a".to_string()]);
    // the cache file is there and a new editor reads it instead of building
    let f = ed.cache_file(&song, "a").unwrap();
    assert!(f.is_file());
    let mut ed2 = Editor::new(ed.cfg.clone());
    let b2 = ed2.build(&song, "a").unwrap();
    assert_eq!((b2.frames, b2.slices.clone()), (b.frames, b.slices.clone()));
    assert!(ed2.take_built().is_empty());
    // a slice
    let s = ed2.build(&song, "a.2").unwrap();
    assert_eq!(s.frames, 12000);
    assert!(s.slices.is_empty());
    let w = d.join("a.wav");
    ed2.write_wav(&song, "a", &w).unwrap();
    assert!(w.is_file());
}

#[test]
fn changed_source_builds_again() {
    let (d, song, mut ed) = setup("changed", "[samples.a]\nfrom = \"tone.wav\"\nedits = [\"reverse\"]\n");
    let k1 = ed.cache_file(&song, "a").unwrap();
    ed.build(&song, "a").unwrap();
    // a different file (other size) under the same name
    let src = d.join("tone.wav");
    let l = vec![0.1f32; 24000];
    write_wav(&src, [&l, &l], 32).unwrap();
    let k2 = ed.cache_file(&song, "a").unwrap();
    assert_ne!(k1, k2);
    let b = ed.build(&song, "a").unwrap();
    assert_eq!(b.frames, 24000);
    assert_eq!(ed.take_built(), vec!["a".to_string(), "a".to_string()]);
}

#[test]
fn layer_and_loops() {
    let (_d, song, mut ed) = setup(
        "layer",
        "[samples.a]\nfrom = \"tone.wav\"\nedits = [\"trim 0 0.5s\"]\n\n[samples.b]\nfrom = \"tone.wav\"\nedits = [\"layer a -6 -3\"]\n\n\
         [samples.c]\nfrom = \"tone.wav\"\nedits = [\"layer d\"]\n\n[samples.d]\nfrom = \"tone.wav\"\nedits = [\"layer c\"]\n",
    );
    let a = ed.get(&song, "a").unwrap();
    let b = ed.get(&song, "b").unwrap();
    assert_eq!(b.data.frames(), 48000);
    // own * db2a(-3) + a * db2a(-6) over a's length, own alone after it
    let (g_own, g_a) = (10f64.powf(-3.0 / 20.0) as f32, 10f64.powf(-6.0 / 20.0) as f32);
    let src = songrender::samples::load_audio(&_d.join("tone.wav")).unwrap();
    for i in [0usize, 100, 23999, 24000, 47999] {
        let want = src.left()[i] * g_own + if i < 24000 { a.data.left()[i] * g_a } else { 0.0 };
        assert_eq!(b.data.left()[i], want, "frame {i}");
    }
    match ed.build(&song, "c") {
        Err(SeamError::User(m)) => assert!(m.contains("depends on itself"), "{m}"),
        o => panic!("{o:?}"),
    }
}

#[test]
fn errors() {
    let (_d, song, mut ed) = setup(
        "errors",
        "[samples.a]\nfrom = \"nosuch.wav\"\nedits = []\n\n[samples.b]\nfrom = \"tone.wav\"\nedits = [\"trim 2s 3s\"]\n\n\
         [samples.c]\nfrom = \"resample\"\nedits = [\"normalize -1\"]\n\n[samples.e]\nfrom = \"resample\"\nedits = [\"resample synth growl\"]\n\n\
         [samples.f]\nfrom = \"tone.wav\"\nedits = []\n",
    );
    let user = |r: Result<_, SeamError>| match r {
        Err(SeamError::User(m)) => m,
        o => panic!("{o:?}"),
    };
    assert_eq!(user(ed.build(&song, "a")), "sample source 'nosuch.wav' not found (as a path, or as a library id)");
    assert_eq!(user(ed.build(&song, "b")), "samples.b: 'trim 2s 3s' leaves nothing (sample is 1.00 s)");
    assert_eq!(user(ed.build(&song, "c")), "samples.c: from = \"resample\" needs a resample edit first");
    assert_eq!(user(ed.build(&song, "e")), "synth sounds come from the genre's recipes; set the genre first: song genre=riddim");
    assert_eq!(user(ed.build(&song, "f.0")), "sample has no slices (add a chop edit)");
}

#[test]
fn chop_at_stored_points() {
    // seconds, milliseconds and beats (120 BPM: 1b = 0.5 s), out of order, one twice, one past the end
    let (d, song, mut ed) = setup("chopat", "[samples.a]\nfrom = \"tone.wav\"\nedits = [\"chop at 0.75 250ms 1b 0.25 3s\"]\n");
    let b = ed.build(&song, "a").unwrap();
    assert_eq!(b.frames, 48000);
    assert_eq!(b.slices, vec![(0, 12000), (12000, 24000), (24000, 36000), (36000, 48000)]);
    // slice 2 is the source from 0.5 s to 0.75 s, frame for frame
    let src = songrender::samples::load_audio(&d.join("tone.wav")).unwrap();
    let s = ed.get(&song, "a.2").unwrap();
    assert_eq!(s.data.frames(), 12000);
    assert_eq!(s.data.left(), &src.left()[24000..36000]);
    assert_eq!(s.data.right(), &src.right()[24000..36000]);
}

/// The chain the editor froze on (2026-11-11): a sample sliced at 0.22 s and 0.83 s, then
/// trimmed to 0.22-0.83 s. The slices kept their places on the untrimmed audio, so one started at
/// 0.83 s in 0.61 s of audio, and measuring it read past the end.
const SLICED_THEN_TRIMMED: &str = "[samples.a]\nfrom = \"tone.wav\"\nedits = [\"chop at 0.22 0.83\", \"trim 0.22s 0.83s\", \"fade in 3ms\", \"fade out 30ms\"]\n";

#[test]
fn a_trim_after_a_chop_keeps_the_slices_inside_the_sample() {
    let (_d, song, mut ed) = setup("trimchop", SLICED_THEN_TRIMMED);
    let b = ed.build(&song, "a").unwrap();
    assert_eq!(b.frames, 29280);
    assert!(!b.slices.is_empty() && b.slices.iter().all(|&(a, z)| a < z && z <= b.frames), "{:?}", b.slices);
    let facts = ed.slice_facts(&song, "a").unwrap();
    assert_eq!(facts.len(), b.slices.len());
    for (i, &(a, z)) in b.slices.iter().enumerate() {
        assert_eq!(ed.build(&song, &format!("a.{i}")).unwrap().frames, z - a);
    }
}

#[test]
fn cached_slices_past_the_end_are_cut_to_the_sample() {
    let (_d, song, mut ed) = setup("trimchop_cache", SLICED_THEN_TRIMMED);
    ed.build(&song, "a").unwrap();
    // a cache file written before the fix: the slices of the untrimmed audio
    let f = ed.cache_file(&song, "a").unwrap();
    let c = songrender::edits::npz::read(&f).unwrap();
    songrender::edits::npz::write(&f, &c.left, &c.right, &[(0, 10560), (10560, 39840), (39840, 48000)]).unwrap();
    let mut ed2 = Editor::new(ed.cfg.clone());
    let b = ed2.build(&song, "a").unwrap();
    assert_eq!(b.slices, vec![(0, 10560), (10560, 29280)]);
    assert_eq!(ed2.slice_facts(&song, "a").unwrap().len(), 2);
}
