//! SFZ files in the offline render (docs/sfz.md): the sample a key and a velocity pick, its pitch
//! and level, round robin, a sound when a key is let go, loops (the file's and a WAV file's own),
//! WAV, FLAC and Ogg Vorbis samples, and what a render says about a missing file or sample.
//!
//! The SFZ files are in `tests/sfz` (written for these tests); the samples are sine waves of
//! 240 Hz written here, at -20 dBFS or below.
//!
//! Run: cargo test -p music-songrender --test sfz_files

use engine::clip::AudioData;
use music_model::song::Song;
use songrender::samples::{Built, SampleSource};
use songrender::{render_song, RenderConfig, RenderRequest};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const SR: f64 = 48000.0;
const BEAT: usize = 24000;

struct Nothing;

impl SampleSource for Nothing {
    fn get(&mut self, _: &Song, _: &str) -> Result<Arc<Built>, String> {
        Ok(Arc::new(Built { data: Arc::new(AudioData::silence(480)), slices: vec![] }))
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(Some(60.0))
    }
}

/// A sine of 240 Hz: 200 frames a cycle, so a loop over whole cycles has no click.
fn sine(amp: f32, frames: usize) -> Vec<f32> {
    (0..frames).map(|i| amp * (2.0 * std::f64::consts::PI * i as f64 / 200.0).sin() as f32).collect()
}

/// A 24-bit mono WAV file; with `smpl_loop`, a sampler chunk holding that loop (its last frame
/// included, as the chunk has it).
fn wav(path: &Path, x: &[f32], smpl_loop: Option<(u32, u32)>) {
    let spec = hound::WavSpec { channels: 1, sample_rate: 48000, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for v in x {
        w.write_sample((*v as f64 * 8_388_607.0).round() as i32).unwrap();
    }
    w.finalize().unwrap();
    if let Some((start, end)) = smpl_loop {
        let mut b = std::fs::read(path).unwrap();
        let mut c = vec![0u32; 9];
        c[7] = 1; // one loop
        let lp = [0u32, 0, start, end, 0, 0];
        b.extend_from_slice(b"smpl");
        b.extend_from_slice(&60u32.to_le_bytes());
        for v in c.iter().chain(&lp) {
            b.extend_from_slice(&v.to_le_bytes());
        }
        let riff = (b.len() - 8) as u32;
        b[4..8].copy_from_slice(&riff.to_le_bytes());
        std::fs::write(path, b).unwrap();
    }
}

/// The folder with `keys.sfz`, the file it includes and its samples, written once.
fn folder() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("songrender_sfz_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let samples = dir.join("samples");
        std::fs::create_dir_all(&samples).unwrap();
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sfz");
        for f in ["keys.sfz", "common.sfzh"] {
            std::fs::copy(fixtures.join(f), dir.join(f)).unwrap();
        }
        wav(&samples.join("soft.wav"), &sine(0.025, 48000), None);
        wav(&samples.join("hard_a.wav"), &sine(0.1, 48000), None);
        let b = sine(0.05, 48000);
        std::fs::write(samples.join("hard_b.flac"), songrender::seam::flac::encode(&b, &b, 48000, &|| false).unwrap()).unwrap();
        let h = sine(0.08, 48000);
        std::fs::write(samples.join("high.ogg"), songrender::seam::ogg::encode(&h, &h, 48000, &|| false).unwrap()).unwrap();
        // half a second, its sampler chunk looping all of it
        wav(&samples.join("looped.wav"), &sine(0.04, 24000), Some((0, 23999)));
        // a quarter of a second
        wav(&samples.join("rel.wav"), &sine(0.06, 12000), None);
        dir
    })
}

fn repo() -> PathBuf {
    std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// Volume 0 dB: a note's level is its sample's.
const FLAT: &str = "params = [\n  { id = 0, name = \"Volume\", value = 0.0 },\n]\n";

/// A song at 120 bpm in C minor: track `keys` plays the SFZ file at `path` with the values in
/// `params`, the notes in octave `octave`.
fn song(path: &Path, params: &str, notes: &str, octave: u8) -> Song {
    let path = path.to_string_lossy().replace('\\', "/");
    let text = format!(
        "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 2\n\n[plugins.sfz_keys]\nname = \"Test keys\"\nid = \"builtin:sfz:{path}\"\nformat = \"builtin\"\n{params}\n[[tracks]]\nname = \"keys\"\ninstrument = \"sfz_keys\"\n\n[[clips]]\ntrack = \"keys\"\nbars = [1, 1]\nsample = \"\"\nnotes = \"{notes}\"\noctave = {octave}\n"
    );
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

fn keys(notes: &str, octave: u8) -> Song {
    song(&folder().join("keys.sfz"), FLAT, notes, octave)
}

fn render(s: &Song) -> ([Vec<f32>; 2], Vec<String>) {
    let _ = songrender::plugins::take_notes();
    let r = render_song(s, &mut Nothing, &RenderConfig::new(&repo()), &RenderRequest { first: 1, last: s.info.bars, stems: false, master: false }).unwrap_or_else(|e| panic!("{e}"));
    (r.premaster, songrender::plugins::take_notes())
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0f32, |m, v| m.max(v.abs()))
}

/// The frequency of a steady tone, from its rising zero crossings.
fn hz(x: &[f32]) -> f64 {
    let ups: Vec<f64> = (1..x.len()).filter(|&i| x[i - 1] < 0.0 && x[i] >= 0.0).map(|i| i as f64 - 1.0 + (-x[i - 1] / (x[i] - x[i - 1])) as f64).collect();
    (ups.len() - 1) as f64 * SR / (ups[ups.len() - 1] - ups[0])
}

/// The pitch key `key` plays from a 240 Hz sample whose `pitch_keycenter` is `center`.
fn want_hz(key: i32, center: i32) -> f64 {
    240.0 * 2f64.powf((key - center) as f64 / 12.0)
}

fn near(got: f32, want: f32, share: f32) -> bool {
    (got / want - 1.0).abs() < share
}

#[test]
fn each_key_plays_its_region_at_the_pitch_of_the_key_and_the_level_of_the_sample() {
    // C3 (48), a whole bar, full velocity: the hard layer's first sample, looped by the file
    let (a, notes) = render(&keys("1 . . .", 3));
    assert!(notes.is_empty(), "{notes:?}");
    let held = &a[0][BEAT / 2..3 * BEAT];
    let f = hz(held);
    assert!((f - want_hz(48, 58)).abs() < 0.05, "C3: {f} Hz");
    let p = peak(held);
    assert!(near(p, 0.1, 0.02), "C3 peak {p}");
    assert_eq!(a[0], a[1], "a mono file plays the same on both sides");
    // the loop holds it past the sample's end (1 s) to the end of the bar (2 s), then the
    // release (30 ms) ends it
    assert!(peak(&a[0][7 * BEAT / 2..4 * BEAT]) > 0.09);
    assert!(peak(&a[0][4 * BEAT + 4800..]) < 1e-5, "after the release");

    // C4 (60): the Ogg Vorbis sample, centred on E4 (64)
    let (b, notes) = render(&keys("1 . . .", 4));
    assert!(notes.is_empty(), "{notes:?}");
    let held = &b[0][BEAT / 2..3 * BEAT];
    let f = hz(held);
    assert!((f - want_hz(60, 64)).abs() < 0.05, "C4: {f} Hz");
    assert!(near(peak(held), 0.08, 0.05), "C4 peak {}", peak(held));
    assert!(peak(&b[0][7 * BEAT / 2..4 * BEAT]) > 0.07, "the Ogg sample's loop");

    // G4 (67): the WAV file with its own loop (half a second long), centred on Bb4 (70)
    let (c, notes) = render(&keys("5 . . .", 4));
    assert!(notes.is_empty(), "{notes:?}");
    let f = hz(&c[0][BEAT / 2..3 * BEAT]);
    assert!((f - want_hz(67, 70)).abs() < 0.05, "G4: {f} Hz");
    assert!(near(peak(&c[0][7 * BEAT / 2..4 * BEAT]), 0.04, 0.02), "the file's own loop holds the note: {}", peak(&c[0][7 * BEAT / 2..4 * BEAT]));
    assert!(peak(&c[0][4 * BEAT + 4800..]) < 1e-5, "after the release");
}

#[test]
fn velocity_picks_the_layer_and_round_robin_takes_turns_the_same_way_every_render() {
    let s = keys("1 1 1 1", 3);
    let (a, notes) = render(&s);
    assert!(notes.is_empty(), "{notes:?}");
    let beats: Vec<f32> = (0..4).map(|i| peak(&a[0][i * BEAT + 2400..(i + 1) * BEAT - 2400])).collect();
    for (got, want) in beats.iter().zip([0.1, 0.05, 0.1, 0.05]) {
        assert!(near(*got, want, 0.03), "round robin: {beats:?}");
    }
    let (b, _) = render(&s);
    assert!(a[0] == b[0] && a[1] == b[1], "two renders differ");
    // a soft note plays the soft layer; amp_veltrack=0, so only the layer sets its level
    let (c, _) = render(&keys("1v40 . . .", 3));
    let p = peak(&c[0][BEAT / 2..BEAT * 3 / 2]);
    assert!(near(p, 0.025, 0.03), "soft layer: {p}");
    let (d, _) = render(&keys("1v63 - 1v64 -", 3));
    let (lo, hi) = (peak(&d[0][2400..BEAT - 2400]), peak(&d[0][2 * BEAT + 2400..3 * BEAT - 2400]));
    assert!(near(lo, 0.025, 0.03) && near(hi, 0.1, 0.03), "the layers part at velocity 64: {lo}, {hi}");
}

#[test]
fn letting_go_of_a_key_plays_its_release_region() {
    // D3 (50), one beat: the hard sample, then rel.wav (a quarter of a second) when it ends
    let (a, notes) = render(&keys("2 - - -", 3));
    assert!(notes.is_empty(), "{notes:?}");
    assert!(near(peak(&a[0][2400..BEAT - 2400]), 0.1, 0.02), "the held note alone");
    let rel = &a[0][BEAT + 4800..BEAT + 9600];
    assert!(near(peak(rel), 0.06, 0.03), "the release sample: {}", peak(rel));
    let f = hz(rel);
    assert!((f - want_hz(50, 58)).abs() < 0.1, "the release sample's pitch: {f} Hz");
    // it plays once to its end and doesn't loop: 12000 frames played slower, at 50 not 58
    let end = BEAT + (12000.0 * 240.0 / want_hz(50, 58)).ceil() as usize;
    assert!(peak(&a[0][end - 2400..end - 1200]) > 0.05, "the release sample to its end");
    assert!(peak(&a[0][end + 4800..]) < 1e-5, "after the release sample");
    // C3 has no release region
    let (b, _) = render(&keys("1 - - -", 3));
    assert!(peak(&b[0][BEAT + 4800..]) < 1e-5);
}

#[test]
fn a_missing_file_or_sample_is_named_and_the_rest_plays() {
    let dir = folder().join("half");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("half.sfz"), "<control> default_path=../samples/\n<global> pitch_keycenter=58 cutoff=500\n<region> sample=hard_a.wav key=48\n<region> sample=gone.wav key=50\n").unwrap();
    let (a, notes) = render(&song(&dir.join("half.sfz"), FLAT, "1 2 - -", 3));
    assert!(notes.iter().any(|n| n.contains("half uses what isn't supported: cutoff")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("half is missing 1 sample, first") && n.contains("gone.wav")), "{notes:?}");
    assert!(near(peak(&a[0][2400..BEAT - 2400]), 0.1, 0.02), "the sample that is there plays");
    assert!(peak(&a[0][BEAT + 4800..2 * BEAT]) < 1e-5, "the missing one is silent");
    // a song whose SFZ file is gone renders, silent, and says so
    let (b, notes) = render(&song(&dir.join("none.sfz"), FLAT, "1 . . .", 3));
    assert!(peak(&b[0]) < 1e-6);
    assert!(notes.iter().any(|n| n.contains("not found") && n.contains("none.sfz")), "{notes:?}");
}

#[test]
fn a_wav_files_sampler_chunk_is_read() {
    let (_, _, l) = songrender::instfile::decode_with_loop(&folder().join("samples/looped.wav")).unwrap();
    assert_eq!(l, Some((0, 24000)));
    let (_, _, l) = songrender::instfile::decode_with_loop(&folder().join("samples/hard_a.wav")).unwrap();
    assert_eq!(l, None);
    // a PCM format chunk of 20 bytes (some recorders write it): read as one of 16
    let short = folder().join("samples/fmt16.wav");
    {
        let spec = hound::WavSpec { channels: 1, sample_rate: 48000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&short, spec).unwrap();
        for v in sine(0.1, 4800) {
            w.write_sample((v * 32767.0).round() as i16).unwrap();
        }
        w.finalize().unwrap();
    }
    let mut b = std::fs::read(&short).unwrap();
    assert_eq!(&b[12..20], b"fmt \x10\0\0\0");
    b[16] = 20;
    b.splice(36..36, [0u8; 4]);
    let riff = (b.len() - 8) as u32;
    b[4..8].copy_from_slice(&riff.to_le_bytes());
    let long = folder().join("samples/long_fmt.wav");
    std::fs::write(&long, &b).unwrap();
    let (c, r, _) = songrender::instfile::decode_with_loop(&long).unwrap();
    let (want, _) = songrender::instfile::decode(&short).unwrap();
    assert_eq!((c, r), (want, 48000.0));
    // Ogg Vorbis: the same length, 240 Hz
    let (c, r, _) = songrender::instfile::decode_with_loop(&folder().join("samples/high.ogg")).unwrap();
    assert_eq!((c.len(), c[0].len(), r), (2, 48000, 48000.0));
}

/// Real SFZ libraries on this computer: every `.sfz` file in the folder `SFZ_CHECK_DIR` loads with
/// all its samples there, and a held C near the middle of its range renders, written to
/// `SFZ_CHECK_OUT/<name>.wav` for a pitch check. Not run by default: it needs the libraries.
///
/// Run: SFZ_CHECK_DIR=<folder> SFZ_CHECK_OUT=<folder> cargo test -p music-songrender --test sfz_files -- --ignored
#[test]
#[ignore]
fn real_sfz_libraries_load_and_play() {
    let dir = PathBuf::from(std::env::var("SFZ_CHECK_DIR").expect("SFZ_CHECK_DIR"));
    let out = PathBuf::from(std::env::var("SFZ_CHECK_OUT").expect("SFZ_CHECK_OUT"));
    std::fs::create_dir_all(&out).unwrap();
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "sfz")).collect();
    files.sort();
    let mut bad = vec![];
    for f in &files {
        let sfz = match music_model::sfz::load(f) {
            Ok(s) => s,
            Err(e) => {
                bad.push(format!("{}: {e}", f.display()));
                continue;
            }
        };
        let (lo, hi) = sfz.range();
        let mid = (lo as u32 + hi as u32) / 2;
        // the C nearest the middle that the file plays
        let mut c = mid - mid % 12;
        if c < lo as u32 {
            c += 12;
        }
        let octave = (c / 12) as u8 - 1;
        let (a, notes) = render(&song(f, "", "1 . . .", octave));
        let p = peak(&a[0]).max(peak(&a[1]));
        let stem = f.file_stem().unwrap().to_string_lossy().to_string();
        println!("{stem}\tkey {}\tregions {}\tpeak {p:.4}\t{notes:?}", c, sfz.regions.len());
        if sfz.missing.is_some() || p < 1e-3 || notes.iter().any(|n| n.contains("missing") || n.contains("not found") || n.contains("can't")) {
            bad.push(format!("{stem}: peak {p}, {notes:?}"));
        }
        let spec = hound::WavSpec { channels: 2, sample_rate: 48000, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
        let mut w = hound::WavWriter::create(out.join(format!("{stem}_{c}.wav")), spec).unwrap();
        for i in 0..a[0].len() {
            w.write_sample(a[0][i]).unwrap();
            w.write_sample(a[1][i]).unwrap();
        }
        w.finalize().unwrap();
    }
    assert!(!files.is_empty(), "no .sfz files in {}", dir.display());
    assert!(bad.is_empty(), "{bad:#?}");
}
