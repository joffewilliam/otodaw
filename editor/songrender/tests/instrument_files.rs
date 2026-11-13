//! Instrument files in the offline render (docs/instrument_files.md): FLAC and WAV zones, the
//! pitch and level of a rendered note, velocity layers and round robin, the same render twice, a
//! kit's one-shots and choke groups, a song whose instrument isn't installed, and the measured
//! sound the `instruments` search shows.
//!
//! The instruments are made here from sine waves, at -20 dBFS or below.
//!
//! Run: cargo test -p music-songrender --test instrument_files

use engine::clip::AudioData;
use music_model::seams::Plugins;
use music_model::song::Song;
use songrender::samples::{Built, SampleSource};
use songrender::{render_song, RenderConfig, RenderRequest};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const SR: f64 = 48000.0;

struct Nothing;

impl SampleSource for Nothing {
    fn get(&mut self, _: &Song, _: &str) -> Result<Arc<Built>, String> {
        Ok(Arc::new(Built { data: Arc::new(AudioData::silence(480)), slices: vec![] }))
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(Some(60.0))
    }
}

/// A sine of 240 Hz: 200 frames a cycle, so a loop over whole cycles has no click. It sounds at
/// key 58.5063711 (69 + 12 log2(240 / 440)), the zones' `root`.
fn sine(amp: f32, frames: usize) -> Vec<f32> {
    (0..frames).map(|i| amp * (2.0 * std::f64::consts::PI * i as f64 / 200.0).sin() as f32).collect()
}

/// A drum hit: the sine, fading with time constant `tau` seconds.
fn hit(frames: usize, tau: f64) -> Vec<f32> {
    sine(0.1, frames).iter().enumerate().map(|(i, v)| v * (-(i as f64) / (tau * SR)).exp() as f32).collect()
}

fn wav(path: &Path, x: &[f32]) {
    let spec = hound::WavSpec { channels: 1, sample_rate: 48000, bits_per_sample: 24, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for v in x {
        w.write_sample((*v as f64 * 8_388_607.0).round() as i32).unwrap();
    }
    w.finalize().unwrap();
}

fn flac(path: &Path, x: &[f32]) {
    std::fs::write(path, songrender::seam::flac::encode(x, x, 48000, &|| false).unwrap()).unwrap();
}

const KEYS: &str = r#"name = "Test keys"
family = "keys"
kind = "pitched"
words = ["sine"]
range = [48, 72]
licence = "CC0-1.0"
gain_db = -6

[envelope]
attack_ms = 1
release_ms = 30

[[zones]]
file = "soft.wav"
root = 58.5063711
keys = [48, 72]
vel = [1, 63]
loop = [9600, 38400]

[[zones]]
file = "hard_a.flac"
root = 58.5063711
keys = [48, 72]
vel = [64, 127]
rr = 1
loop = [9600, 38400]

[[zones]]
file = "hard_b.wav"
root = 58.5063711
keys = [48, 72]
vel = [64, 127]
rr = 2
loop = [9600, 38400]
"#;

const KIT: &str = r#"name = "Test kit"
family = "drums"
kind = "kit"
licence = "CC0-1.0"

[key_names]
48 = "Open hat"
50 = "Closed hat"
51 = "Kick"

[[zones]]
file = "open.wav"
root = 48
choke = 1

[[zones]]
file = "closed.wav"
root = 50
choke = 1

[[zones]]
file = "kick.wav"
root = 51
"#;

/// One folder of instruments for every test here, written once.
fn folder() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("songrender_instfiles_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let keys = dir.join("test_keys");
        std::fs::create_dir_all(&keys).unwrap();
        std::fs::write(keys.join("instrument.toml"), KEYS).unwrap();
        wav(&keys.join("soft.wav"), &sine(0.025, 48000));
        flac(&keys.join("hard_a.flac"), &sine(0.1, 48000));
        wav(&keys.join("hard_b.wav"), &sine(0.05, 48000));
        let kit = dir.join("test_kit");
        std::fs::create_dir_all(&kit).unwrap();
        std::fs::write(kit.join("instrument.toml"), KIT).unwrap();
        wav(&kit.join("open.wav"), &hit(48000, 0.5));
        wav(&kit.join("closed.wav"), &hit(2400, 0.01));
        wav(&kit.join("kick.wav"), &hit(24000, 0.15));
        // an instrument whose definition says what it sounds like (and not what a test would hear)
        let said = dir.join("said_keys");
        std::fs::create_dir_all(&said).unwrap();
        std::fs::write(said.join("instrument.toml"), KEYS.replace("Test keys", "Told sound").replace("family = \"keys\"", "family = \"other\"").replace("\"sine\"", "\"told\"").replace("\n[envelope]", "\n[sound]\ntone = \"bright\"\nattack_ms = 40\nsustains = false\ndecay_ms = 520\nmean_hz = 2400.0\nlow = 50\nhigh = 70\n\n[envelope]")).unwrap();
        for f in ["soft.wav", "hard_a.flac", "hard_b.wav"] {
            std::fs::copy(keys.join(f), said.join(f)).unwrap();
        }
        std::env::set_var("MUSIC_INSTRUMENT_SOUNDS", dir.join("sounds.json"));
        music_model::instfile::set_folders(Some(vec![dir.clone()]));
        dir
    })
}

fn repo() -> PathBuf {
    std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// A song at 120 bpm in C minor: track `keys` plays `inst` with the values in `params`.
fn song(inst: &str, name: &str, params: &str, notes: &str, more: &str) -> Song {
    folder();
    let text = format!(
        "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 2\n\n[plugins.i1]\nname = \"{name}\"\nid = \"builtin:inst:{inst}\"\nformat = \"builtin\"\n{params}\n{more}[[tracks]]\nname = \"keys\"\ninstrument = \"i1\"\n\n[[clips]]\ntrack = \"keys\"\nbars = [1, 1]\nsample = \"\"\nnotes = \"{notes}\"\noctave = 3\n"
    );
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

/// Velocity sensitivity 0: a note's level is the zone's, whatever its velocity.
const FLAT: &str = "params = [\n  { id = 5, name = \"Velocity sensitivity\", value = 0.0 },\n]\n";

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

const BEAT: usize = 24000;

#[test]
fn flac_and_wav_zones_decode_to_the_same_audio() {
    let dir = folder().join("decode_check");
    std::fs::create_dir_all(&dir).unwrap();
    let x = sine(0.1, 4800);
    wav(&dir.join("a.wav"), &x);
    flac(&dir.join("a.flac"), &x);
    let (w, wr) = songrender::instfile::decode(&dir.join("a.wav")).unwrap();
    let (f, fr) = songrender::instfile::decode(&dir.join("a.flac")).unwrap();
    assert_eq!((wr, fr), (48000.0, 48000.0));
    // the WAV is mono, the FLAC two equal channels
    assert_eq!((w.len(), f.len()), (1, 2));
    // both hold 24 bits
    assert!(w[0].len() == f[0].len() && w[0].iter().zip(&f[0]).all(|(a, b)| (a - b).abs() < 1e-6));
    assert!(f[0] == f[1] && w[0].iter().zip(&x).all(|(a, b)| (a - b).abs() < 1e-6));
    assert!(songrender::instfile::decode(&dir.join("none.wav")).is_err());
    std::fs::write(dir.join("text.wav"), "not audio").unwrap();
    assert!(songrender::instfile::decode(&dir.join("text.wav")).unwrap_err().contains("not a FLAC, WAV or Ogg Vorbis file"));
}

#[test]
fn a_rendered_note_has_the_pitch_of_its_key_and_the_level_of_its_zone() {
    // C3, a whole bar, full velocity: the hard layer's first slot
    let (a, notes) = render(&song("test_keys", "Test keys", FLAT, "1 . . .", ""));
    assert!(notes.is_empty(), "{notes:?}");
    let held = &a[0][BEAT / 2..3 * BEAT];
    // C3 is 130.81 Hz: the 240 Hz file played 10.5 semitones down
    let f = hz(held);
    assert!((f - 130.813).abs() < 0.05, "pitch {f} Hz");
    // the file peaks at 0.1; the instrument's own volume is -6 dB
    let want = 0.1 * 10f32.powf(-6.0 / 20.0);
    let p = peak(held);
    assert!((p / want - 1.0).abs() < 0.02, "peak {p}, expected {want}");
    assert_eq!(a[0], a[1], "a mono file plays the same on both sides");
    // the loop holds the note for the whole bar (the file is 1 s, the bar 2 s), then it ends
    assert!(peak(&a[0][7 * BEAT / 2..4 * BEAT]) > 0.9 * want);
    assert!(peak(&a[0][4 * BEAT + 4800..]) < 1e-5, "the release is 30 ms");
    // an octave up and the Volume value
    let (b, _) = render(&song("test_keys", "Test keys", "params = [\n  { id = 0, name = \"Volume\", value = -12.0 },\n  { id = 5, name = \"Velocity sensitivity\", value = 0.0 },\n]\n", "8 . . .", ""));
    let f = hz(&b[0][BEAT / 2..3 * BEAT]);
    assert!((f - 261.626).abs() < 0.1, "pitch {f} Hz");
    let p = peak(&b[0][BEAT / 2..3 * BEAT]);
    assert!((p / (0.1 * 10f32.powf(-12.0 / 20.0)) - 1.0).abs() < 0.02, "peak {p}");
}

#[test]
fn velocity_picks_the_layer_and_round_robin_takes_turns_the_same_way_every_render() {
    // four hard notes: slots a (0.1), b (0.05), a, b. Then in bar 2 nothing.
    let s = song("test_keys", "Test keys", FLAT, "1 1 1 1", "");
    let (a, notes) = render(&s);
    assert!(notes.is_empty(), "{notes:?}");
    let g = 10f32.powf(-6.0 / 20.0);
    let beats: Vec<f32> = (0..4).map(|i| peak(&a[0][i * BEAT + 2400..(i + 1) * BEAT - 2400]) / g).collect();
    for (got, want) in beats.iter().zip([0.1, 0.05, 0.1, 0.05]) {
        assert!((got / want - 1.0).abs() < 0.03, "round robin: {beats:?}");
    }
    // the same render again is the same to the bit, round robin included
    let (b, _) = render(&s);
    assert!(a[0] == b[0] && a[1] == b[1], "two renders differ");
    // a soft note plays the soft layer (0.025)
    let (c, _) = render(&song("test_keys", "Test keys", FLAT, "1v40 . . .", ""));
    let p = peak(&c[0][BEAT / 2..3 * BEAT]) / g;
    assert!((p / 0.025 - 1.0).abs() < 0.03, "soft layer: {p}");
    // with the velocity sensitivity at its default, a softer note of the same layer is quieter
    let (d, _) = render(&song("test_keys", "Test keys", "", "1v127 - 1v70 -", ""));
    let (loud, soft) = (peak(&d[0][2400..BEAT]), peak(&d[0][2 * BEAT + 2400..3 * BEAT]));
    assert!(soft < 0.8 * loud && soft > 0.0, "velocity: {loud} then {soft}");
}

#[test]
fn a_note_outside_the_range_is_silent_and_the_render_says_so() {
    // C6 (84) is above the instrument's top key, 72
    let (a, notes) = render(&song("test_keys", "Test keys", FLAT, "1 . - -", "").tap(|s| s.clips[0].octave = 6));
    assert!(peak(&a[0]) < 1e-6);
    assert_eq!(notes, ["track keys: Test keys has no samples for C6: those notes are silent (it plays C3-C5)"]);
}

#[test]
fn a_kit_plays_hits_to_their_end_and_a_choke_group_cuts_them() {
    // the kick (Eb3, degree 3) is 0.5 s long; its note is a sixteenth (0.125 s)
    let (a, notes) = render(&song("test_kit", "Test kit", FLAT, "3 - - - - - - - - - - - - - - -", ""));
    assert!(notes.is_empty(), "{notes:?}");
    assert!(peak(&a[0][BEAT / 2..BEAT - 2400]) > 0.015, "the hit plays on after its note ends");
    assert!(peak(&a[0][BEAT + 2400..]) < 1e-5, "and stops at its own end");
    let f = hz(&a[0][2400..BEAT - 2400]);
    assert!((f - 240.0).abs() < 0.05, "a kit's hit plays at its own pitch: {f} Hz");
    // the open hat (C3) is 1 s long: alone it sounds through beat 2
    let after = |x: &[Vec<f32>; 2]| peak(&x[0][BEAT + 4800..2 * BEAT - 2400]);
    let (open, _) = render(&song("test_kit", "Test kit", FLAT, "1 - - -", ""));
    assert!(after(&open) > 0.02, "{}", after(&open));
    // the closed hat (D3, 50 ms) on beat 2 is in its choke group: the open hat stops there
    let (cut, _) = render(&song("test_kit", "Test kit", FLAT, "1 2 - -", ""));
    assert!(peak(&cut[0][2400..BEAT - 2400]) > 0.03);
    assert!(after(&cut) < 1e-4, "the open hat is choked: {}", after(&cut));
    // the kick is in no group: it does not cut the open hat (beat 4 has the hat alone again)
    let (both, _) = render(&song("test_kit", "Test kit", FLAT, "1 3 - -", ""));
    assert!(after(&both) > 0.02, "{}", after(&both));
}

#[test]
fn a_song_with_an_instrument_that_is_not_installed_renders_its_other_tracks() {
    let more = "[plugins.i2]\nname = \"Concert harp\"\nid = \"builtin:inst:concert_harp\"\nformat = \"builtin\"\n\n[[tracks]]\nname = \"harp\"\ninstrument = \"i2\"\n\n[[clips]]\ntrack = \"harp\"\nbars = [1, 1]\nsample = \"\"\nnotes = \"1 . . .\"\noctave = 3\n\n";
    let (a, notes) = render(&song("test_keys", "Test keys", FLAT, "1 . . .", more));
    assert_eq!(notes, ["track harp: Concert harp is not installed; it plays silence"]);
    let want = 0.1 * 10f32.powf(-6.0 / 20.0);
    assert!((peak(&a[0][BEAT / 2..3 * BEAT]) / want - 1.0).abs() < 0.02, "the other track plays as it does alone");
}

#[test]
fn a_zone_whose_file_is_gone_is_named_and_the_rest_plays() {
    let dir = folder().join("half_there");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("instrument.toml"), KEYS.replace("Test keys", "Half there").replace("hard_b.wav", "gone.wav").replace("family = \"keys\"", "family = \"other\"").replace("words = [\"sine\"]", "words = []")).unwrap();
    wav(&dir.join("soft.wav"), &sine(0.025, 48000));
    flac(&dir.join("hard_a.flac"), &sine(0.1, 48000));
    music_model::instfile::look_again();
    let (a, notes) = render(&song("half_there", "Half there", FLAT, "1 1 - -", ""));
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].starts_with("track keys: Half there: ") && notes[0].contains("gone.wav"), "{notes:?}");
    // the first slot plays, the second is silent
    assert!(peak(&a[0][2400..BEAT - 2400]) > 0.04);
    assert!(peak(&a[0][BEAT + 2400..2 * BEAT - 2400]) < 1e-5);
}

#[test]
fn the_sound_is_measured_in_process_and_kept() {
    folder();
    let lib = music_model::instfile::library();
    let def = lib.get("test_keys").unwrap();
    assert!(songrender::instfile::kept_sound(def).is_none() || songrender::instfile::forget_sound("test_keys"));
    let f = songrender::instfile::sound(def).unwrap();
    assert!(f.sounds && f.sustains, "{f:?}");
    assert_eq!((f.low, f.high), (48, 72), "{f:?}");
    assert_eq!((f.pitch.as_str(), f.off_semis), ("follows", 0), "{f:?}");
    assert!(f.attack_ms <= 10, "{f:?}");
    // a sine is as dark as a sound gets
    assert_eq!(f.tone, "dark", "{f:?}");
    // kept: the next call reads it, and the seam the search uses gives the same
    let kept = songrender::instfile::kept_sound(def).expect("the measurement is kept");
    assert_eq!((kept.low, kept.high, kept.tone.as_str(), kept.attack_ms), (f.low, f.high, f.tone.as_str(), f.attack_ms));
    let mut cat = songrender::plugins::Catalog;
    assert!(cat.sound_checked("builtin:inst:test_keys", None));
    let again = cat.kept_sounds(&[("builtin:inst:test_keys".to_string(), None), ("builtin:inst:nope".to_string(), None)]);
    assert!(again[0].is_some() && again[1].is_none());
    // a kit: its hits fade and don't follow the keys
    let kit = songrender::instfile::sound(lib.get("test_kit").unwrap()).unwrap();
    assert!(kit.sounds && !kit.sustains, "{kit:?}");
    assert_eq!((kit.low, kit.high), (48, 51), "{kit:?}");
    // a definition that says what it sounds like is not played: that is what every caller gets
    let said = lib.get("said_keys").unwrap();
    let f = songrender::instfile::sound(said).unwrap();
    assert_eq!((f.tone.as_str(), f.attack_ms, f.sustains, f.decay_ms, f.low, f.high), ("bright", 40, false, 520, 50, 70));
    assert_eq!(songrender::instfile::kept_sound(said), Some(f.clone()));
    assert_eq!(cat.kept_sounds(&[("builtin:inst:said_keys".to_string(), None)]), [Some(f)]);
    assert!(!std::fs::read_to_string(folder().join("sounds.json")).unwrap().contains("said_keys"), "nothing is kept for it");
    // measuring it plays it: the sine is dark and holds
    let m = songrender::instfile::measure(said).unwrap();
    assert_eq!((m.tone.as_str(), m.sustains, m.low, m.high), ("dark", true, 48, 72));
    // a changed definition is measured again
    std::fs::write(folder().join("sounds.json"), std::fs::read_to_string(folder().join("sounds.json")).unwrap().replace("\"key\": \"", "\"key\": \"x")).unwrap();
    assert!(songrender::instfile::kept_sound(def).is_none());
}

/// The plugin host of a computer with no plugins: only the sounds of the built-in instruments,
/// measured by the real `Catalog`.
struct NoPlugins;

impl music_model::seams::Plugins for NoPlugins {
    fn list(&mut self) -> music_model::seams::SR<Vec<music_model::seams::PluginDesc>> {
        Ok(vec![])
    }
    fn params(&mut self, _: &str) -> music_model::seams::SR<Vec<music_model::seams::PluginParamDesc>> {
        Ok(vec![])
    }
    fn presets(&mut self, _: &str) -> music_model::seams::SR<Vec<String>> {
        Ok(vec![])
    }
    fn preset_state(&mut self, _: &str, _: &str) -> music_model::seams::SR<Vec<u8>> {
        Ok(vec![])
    }
    fn check_sound(&mut self, id: &str, preset: Option<&str>) -> music_model::seams::SR<Option<music_model::seams::SoundFacts>> {
        songrender::plugins::Catalog.check_sound(id, preset)
    }
    fn kept_sounds(&mut self, sounds: &[(String, Option<String>)]) -> Vec<Option<music_model::seams::SoundFacts>> {
        songrender::plugins::Catalog.kept_sounds(sounds)
    }
}

#[test]
fn the_search_row_says_what_the_instrument_sounds_like() {
    use music_model::commands::{tokenize, Env, Session};
    use music_model::seams::Backends;
    use music_model::settings::{self, Settings};
    let dir = folder().join("search_session");
    std::fs::create_dir_all(&dir).unwrap();
    let st = Settings {
        tools: dir.join("tools"),
        projects: dir.join("projects"),
        sample_folders: vec![],
        instrument_folders: vec![],
        plugin_folders: vec![],
        song_folders: vec![dir.clone()],
        reports: dir.join("reports"),
        mcp_port: settings::MCP_PORT,
        file: None,
        code: repo(),
    };
    let mut env = Env::new(st);
    env.cache = dir.join("cache");
    let path = dir.join("t.song.toml");
    std::fs::write(&path, "[song]\nname = \"t\"\nbpm = 120\nkey = \"C minor\"\nbars = 4\n\n[[tracks]]\nname = \"keys\"\n").unwrap();
    let mut s = Session::new(&path, Some("claude"), std::rc::Rc::new(env), std::rc::Rc::new(std::cell::RefCell::new(Backends::none()))).unwrap();
    s.plugins = std::rc::Rc::new(std::cell::RefCell::new(Box::new(NoPlugins)));
    let out = s.run(&tokenize("instruments sine keys").unwrap()).unwrap();
    // the file, then the generated drawbar organ (generated_instruments.rs checks its row) and the
    // synth's organ and electric piano: related kinds are listed after it
    assert_eq!(out[0], "Instruments, 4 that fit:", "{out:?}");
    assert_eq!(out[1], "  track set <track> instrument=\"Test keys\" (dark, sustains, attack 1 ms, plays C3-C5)", "{out:?}");
    // the definition that says its sound: the row has that, not what a test note would measure
    let told = s.run(&tokenize("instruments told").unwrap()).unwrap();
    assert_eq!(told[1], "  track set <track> instrument=\"Told sound\" (bright, fades out in 520 ms, attack 40 ms, plays D3-A#4)", "{told:?}");
    // a describing word is compared with the measurement: the sine is dark, not bright
    let dark = s.run(&tokenize("instruments dark keys").unwrap()).unwrap();
    assert!(dark[1].contains("instrument=\"Test keys\""), "{dark:?}");
    // the row's command loads it
    let cmd = out[1].trim().split(" (").next().unwrap().replace("<track>", "keys");
    s.run(&tokenize(&cmd).unwrap()).unwrap();
    assert_eq!(Song::load(&path).unwrap().instrument("keys").unwrap().id, "builtin:inst:test_keys");
}

trait Tap: Sized {
    fn tap(self, f: impl FnOnce(&mut Self)) -> Self;
}

impl Tap for Song {
    fn tap(mut self, f: impl FnOnce(&mut Song)) -> Song {
        f(&mut self);
        self
    }
}
