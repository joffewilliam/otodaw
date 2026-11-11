//! The generated instruments (`music_model::builtin::GENERATED`; docs/instruments.md, "Generated
//! instruments") in the offline render: the pitch of a rendered note, a control and a lane that
//! change the sound, a note clip's bend, the song file written and read back, the same render
//! twice, and the measured sound the `instruments` search shows.
//!
//! Run: cargo test -p music-songrender --test generated_instruments

use engine::clip::AudioData;
use instruments::generated::percussion_keys::measure::{centroid, pitch_near};
use music_model::builtin::{self, GENERATED};
use music_model::seams::Plugins;
use music_model::song::Song;
use songrender::builtins::Kept;
use songrender::samples::{Built, SampleSource};
use songrender::{render_song, RenderConfig, RenderRequest};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const SR: f64 = 48000.0;
/// A beat at 120 bpm.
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

/// No instrument files, and a file of this test's own for the kept measurements.
fn folder() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("songrender_generated_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("instruments")).unwrap();
        std::env::set_var("MUSIC_INSTRUMENT_SOUNDS", dir.join("sounds.json"));
        music_model::instfile::set_folders(Some(vec![dir.join("instruments")]));
        dir
    })
}

fn repo() -> PathBuf {
    std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn param(kind: &str, name: &str) -> u32 {
    builtin::params(kind).into_iter().find(|q| q.name == name).unwrap_or_else(|| panic!("{kind} has no {name}")).id
}

/// A song at 120 bpm in C major, two bars: track `keys` plays generated instrument `word` with
/// the values in `set`, and `notes` in bar 1 at `octave`. `more` goes into the clip.
fn song(word: &str, set: &[(&str, f64)], notes: &str, octave: i64, more: &str) -> Song {
    folder();
    let g = builtin::generated_kind(word).unwrap();
    let params: String = set.iter().map(|(n, v)| format!("  {{ id = {}, name = \"{n}\", value = {v:?} }},\n", param(word, n))).collect();
    let params = if params.is_empty() { String::new() } else { format!("params = [\n{params}]\n") };
    let text = format!(
        "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C major\"\nbars = 2\n\n[plugins.i1]\nname = \"{}\"\nid = \"{}\"\nformat = \"builtin\"\n{params}\n[[tracks]]\nname = \"keys\"\ninstrument = \"i1\"\n\n[[clips]]\ntrack = \"keys\"\nbars = [1, 1]\nsample = \"\"\nnotes = \"{notes}\"\noctave = {octave}\n{more}",
        g.name, g.id
    );
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

fn render(s: &Song) -> [Vec<f32>; 2] {
    let _ = songrender::plugins::take_notes();
    let r = render_song(s, &mut Nothing, &RenderConfig::new(&repo()), &RenderRequest { first: 1, last: s.info.bars, stems: false, master: false }).unwrap_or_else(|e| panic!("{e}"));
    let notes = songrender::plugins::take_notes();
    assert!(notes.is_empty(), "{notes:?}");
    r.premaster
}

fn mono(a: &[Vec<f32>; 2]) -> Vec<f32> {
    a[0].iter().zip(&a[1]).map(|(l, r)| 0.5 * (l + r)).collect()
}

fn peak(x: &[f32]) -> f32 {
    x.iter().fold(0f32, |m, v| m.max(v.abs()))
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / x.len() as f64).sqrt()
}

fn key_hz(key: f64) -> f64 {
    440.0 * 2f64.powf((key - 69.0) / 12.0)
}

fn cents(a: f64, b: f64) -> f64 {
    1200.0 * (a / b).log2()
}

/// Each instrument with a clip octave inside its range and the pitch degree 1 (C) sounds there.
/// The organ is heard without its turning speaker, which swings the pitch.
fn cases() -> Vec<(&'static str, i64, f64, Vec<(&'static str, f64)>)> {
    let cowbell = instruments::generated::percussion_keys::kit::COWBELL_HZ as f64;
    vec![("marimba", 4, key_hz(60.0), vec![]), ("xylophone", 6, key_hz(84.0), vec![]), ("vibraphone", 4, key_hz(60.0), vec![]), ("cowbell", 4, cowbell, vec![]), ("drawbar organ", 4, key_hz(60.0), vec![("Rotary speaker", 0.0)])]
}

#[test]
fn a_rendered_note_has_the_pitch_of_its_key() {
    assert_eq!(cases().len(), GENERATED.len());
    for (word, octave, hz, set) in cases() {
        let a = render(&song(word, &set, "1 . . .", octave, ""));
        let x = mono(&a);
        let p = peak(&x);
        assert!(p > 0.01 && p < 1.0, "{word}: peak {p}");
        assert!(x.iter().all(|v| v.is_finite()));
        let off = cents(pitch_near(&x[2400..BEAT], SR, hz), hz);
        assert!(off.abs() <= 3.0, "{word} is {off:.2} cents out");
        // the fifth above, on beat 3
        let a = render(&song(word, &set, "- - 5 .", octave, ""));
        let x = mono(&a);
        assert!(peak(&x[..2 * BEAT - 480]) < 1e-6, "{word}: sound before its note: {} at {:?}", peak(&x[..2 * BEAT - 480]), x.iter().position(|v| v.abs() > 1e-6));
        let want = hz * 2f64.powf(7.0 / 12.0);
        let off = cents(pitch_near(&x[2 * BEAT + 2400..3 * BEAT], SR, want), want);
        assert!(off.abs() <= 3.0, "{word}: the fifth is {off:.2} cents out");
    }
}

#[test]
fn the_values_set_in_the_song_shape_the_sound() {
    // the Tune control moves the pitch: cents on the bars and the organ, semitones on the cowbell
    for (word, octave, hz, set) in cases() {
        let (value, semis) = if word == "cowbell" { (2.0, 2.0) } else { (100.0, 1.0) };
        let mut set = set.clone();
        set.push(("Tune", value));
        let x = mono(&render(&song(word, &set, "1 . . .", octave, "")));
        let want = hz * 2f64.powf(semis / 12.0);
        let off = cents(pitch_near(&x[2400..BEAT], SR, want), want);
        assert!(off.abs() <= 3.0, "{word} tuned up is {off:.2} cents out");
    }
    // a hard mallet is brighter than a soft one
    for word in ["marimba", "xylophone", "vibraphone"] {
        let tone = |hardness: f64| centroid(&mono(&render(&song(word, &[("Mallet hardness", hardness)], "1 . . .", 4, "")))[..BEAT], SR);
        let (soft, hard) = (tone(0.0), tone(1.0));
        assert!(hard > soft * 1.2, "{word}: centroid {soft:.0} Hz soft, {hard:.0} Hz hard");
    }
    // the cowbell rings shorter with less decay
    let ring = |decay: f64| rms(&mono(&render(&song("cowbell", &[("Decay", decay)], "1 . . .", 4, "")))[BEAT / 4..BEAT / 2]);
    assert!(ring(2.0) > 3.0 * ring(0.2), "decay 2: {}, decay 0.2: {}", ring(2.0), ring(0.2));
    // the organ's drawbars: only the 4' pulled sounds an octave up, and nothing at the key's pitch
    let mut bars: Vec<(&str, f64)> = instruments::generated::percussion_keys::organ::DRAWBAR_NAMES.iter().map(|n| (*n, if *n == "Drawbar 4" { 8.0 } else { 0.0 })).collect();
    bars.extend([("Rotary speaker", 0.0), ("Drive", 0.0)]);
    let x = mono(&render(&song("drawbar organ", &bars, "1 . . .", 4, "")));
    let off = cents(pitch_near(&x[2400..BEAT], SR, key_hz(72.0)), key_hz(72.0));
    assert!(off.abs() <= 3.0, "the 4' drawbar is {off:.2} cents out");
    // all drawbars in: silence
    let none: Vec<(&str, f64)> = instruments::generated::percussion_keys::organ::DRAWBAR_NAMES.iter().map(|n| (*n, 0.0)).collect();
    assert!(peak(&mono(&render(&song("drawbar organ", &none, "1 . . .", 4, "")))) < 1e-4);
}

#[test]
fn a_lane_on_a_control_plays_in_the_render() {
    // the organ's Level from -24 dB to 0 dB over bar 1, under a held note
    let lane = |word: &str, name: &str, a: f64, b: f64| format!("\n[[automation]]\ntrack = \"keys\"\nparam = \"{}\"\nfx = \"instrument\"\npoints = [[1.0, {a:?}], [2.0, {b:?}]]\n", param(word, name));
    let x = mono(&render(&song("drawbar organ", &[("Rotary speaker", 0.0)], "1 . . .", 4, &lane("drawbar organ", "Level", -24.0, 0.0))));
    let (early, late) = (rms(&x[2400..7200]), rms(&x[4 * BEAT - 7200..4 * BEAT - 2400]));
    assert!(late > 6.0 * early, "level lane: {early} early, {late} late");
    // a drawbar pulled out over the bar: the octave above comes in
    let mut set: Vec<(&str, f64)> = instruments::generated::percussion_keys::organ::DRAWBAR_NAMES.iter().map(|n| (*n, 0.0)).collect();
    set.extend([("Rotary speaker", 0.0), ("Drive", 0.0)]);
    let x = mono(&render(&song("drawbar organ", &set, "1 . . .", 4, &lane("drawbar organ", "Drawbar 4", 0.0, 8.0))));
    assert!(rms(&x[4 * BEAT - 7200..4 * BEAT - 2400]) > 20.0 * rms(&x[1200..3600]).max(1e-7), "drawbar lane");
    // the marimba's mallet from soft to hard by beat 3: a stroke on beat 4 is brighter than with
    // the soft mallet all the way, and the stroke on beat 1 is the same
    let hard = format!("\n[[automation]]\ntrack = \"keys\"\nparam = \"{}\"\nfx = \"instrument\"\npoints = [[1.0, 0.0], [1.5, 1.0]]\n", param("marimba", "Mallet hardness"));
    let with = mono(&render(&song("marimba", &[], "1 - - 3", 4, &hard)));
    let soft = mono(&render(&song("marimba", &[("Mallet hardness", 0.0)], "1 - - 3", 4, "")));
    let tone = |x: &[f32], beat: usize| centroid(&x[beat * BEAT..beat * BEAT + BEAT / 2], SR);
    assert!((tone(&with, 0) / tone(&soft, 0) - 1.0).abs() < 0.02, "beat 1: {:.0} Hz with the lane, {:.0} Hz soft", tone(&with, 0), tone(&soft, 0));
    assert!(tone(&with, 3) > 1.15 * tone(&soft, 3), "beat 4: {:.0} Hz with the lane, {:.0} Hz soft", tone(&with, 3), tone(&soft, 3));
}

#[test]
fn a_note_clips_bend_moves_the_pitch() {
    // held bend points: 0, +2, -1.5 and +0.5 semitones on the four beats of a held note
    const HELD: &str = "bend = [[0.0, 0.0, \"hold\"], [1.0, 2.0, \"hold\"], [2.0, -1.5, \"hold\"], [3.0, 0.5]]\n";
    for (word, octave, hz, set) in cases() {
        // the bars ring on, so each beat has its own stroke; the organ holds one note
        let notes = if word == "drawbar organ" { "1 . . ." } else { "1 1 1 1" };
        let x = mono(&render(&song(word, &set, notes, octave, HELD)));
        for (k, semis) in [(0usize, 0.0), (1, 2.0), (2, -1.5), (3, 0.5)] {
            let want = hz * 2f64.powf(semis / 12.0);
            let off = cents(pitch_near(&x[k * BEAT + 4800..(k + 1) * BEAT - 1200], SR, want), want);
            assert!(off.abs() <= 4.0, "{word} beat {}: {off:.2} cents from {semis} semitones", k + 1);
        }
    }
}

#[test]
fn the_song_file_reads_back_and_renders_the_same() {
    for (word, octave, _, _) in cases() {
        let first = builtin::params(word)[1].clone();
        let s = song(word, &[(first.name.as_str(), first.min + 0.25 * (first.max - first.min))], "1 3 5 8", octave, "");
        let text = s.dumps();
        let again = Song::loads(&text, None).unwrap();
        assert_eq!(again.dumps(), text, "{word}");
        let p = again.instrument("keys").unwrap();
        assert_eq!((p.id.as_str(), p.params.len()), (builtin::generated_kind(word).unwrap().id, 1));
        let (a, b) = (render(&s), render(&again));
        assert!(a == b, "{word}: the song read back renders differently");
        assert!(a == render(&s), "{word}: two renders differ");
    }
}

/// The plugin host of a computer with no plugins: only the sounds of the built-in instruments,
/// measured by the real `Catalog`.
struct NoPlugins;

impl Plugins for NoPlugins {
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
fn each_is_measured_and_the_search_row_says_how_it_sounds_and_what_can_be_set() {
    use music_model::commands::{tokenize, Env, Session};
    use music_model::seams::Backends;
    use music_model::settings::{self, Settings};
    folder();
    // the measurement: every key of the range sounds, the organ holds and the struck ones fade
    for g in &GENERATED {
        assert!(songrender::builtins::sound(g.id, Kept::Only).unwrap().unwrap().is_none(), "{}: nothing is kept yet", g.word);
        let f = songrender::builtins::sound(g.id, Kept::Use).unwrap().unwrap().unwrap();
        assert!(f.sounds, "{}", g.word);
        assert_eq!((f.low, f.high), (g.range.0 as i64, g.range.1 as i64), "{}", g.word);
        // a held vibraphone bar rings for longer than the test listens: it measures as sustaining
        match g.word {
            "drawbar organ" => assert!(f.sustains, "{f:?}"),
            "vibraphone" => {}
            _ => assert!(!f.sustains && f.decay_ms > 0, "{}: {f:?}", g.word),
        }
        assert!(f.attack_ms <= 30, "{}: attack {} ms", g.word, f.attack_ms);
        // the organ's default drawbars include the 16', the octave below the key
        match g.word {
            "cowbell" => {}
            "drawbar organ" => assert_eq!((f.pitch.as_str(), f.off_semis), ("follows", -12), "{f:?}"),
            _ => assert_eq!((f.pitch.as_str(), f.off_semis), ("follows", 0), "{}: {f:?}", g.word),
        }
        // it is kept, and the kept one is the same
        let kept = songrender::builtins::sound(g.id, Kept::Only).unwrap().unwrap().unwrap();
        assert_eq!((kept.tone.as_str(), kept.attack_ms, kept.decay_ms, kept.fingerprint.as_str()), (f.tone.as_str(), f.attack_ms, f.decay_ms, f.fingerprint.as_str()));
    }
    assert!(songrender::builtins::sound("builtin:synth", Kept::Use).is_none());
    assert!(songrender::builtins::sound("builtin:gen:drum_kit", Kept::Use).is_none(), "the drum kit is not registered");
    // forgetting one drops its kept measurement only
    assert_eq!(songrender::builtins::forget_sound("builtin:gen:cowbell"), Some(1));
    assert!(songrender::builtins::sound("builtin:gen:cowbell", Kept::Only).unwrap().unwrap().is_none());
    assert!(songrender::builtins::sound("builtin:gen:marimba", Kept::Only).unwrap().unwrap().is_some());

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
    std::fs::write(&path, "[song]\nname = \"t\"\nbpm = 120\nkey = \"C major\"\nbars = 4\n\n[[tracks]]\nname = \"keys\"\n").unwrap();
    let mut s = Session::new(&path, Some("claude"), std::rc::Rc::new(env), std::rc::Rc::new(std::cell::RefCell::new(Backends::none()))).unwrap();
    s.plugins = std::rc::Rc::new(std::cell::RefCell::new(Box::new(NoPlugins)));
    let mut row = |words: &str, name: &str| -> String {
        let out = s.run(&tokenize(&format!("instruments {words}")).unwrap()).unwrap();
        assert!(out[0].starts_with("Instruments, "), "{out:?}");
        let cmd = format!("  track set <track> instrument=\"{name}\" (");
        out.iter().find(|l| l.starts_with(&cmd)).unwrap_or_else(|| panic!("no row for {name} in {out:?}")).clone()
    };
    for g in &GENERATED {
        let r = row(g.word, g.name);
        let f = songrender::builtins::sound(g.id, Kept::Use).unwrap().unwrap().unwrap();
        let range = format!("plays {}-{}", music_model::instfile::key_name(g.range.0), music_model::instfile::key_name(g.range.1));
        assert!(r.contains(&format!("({}, ", f.tone)) && r.contains(&format!("attack {} ms", f.attack_ms)) && r.contains(&range), "{r}");
        assert!(r.contains(if f.sustains { ", sustains, " } else { ", fades out in " }), "{r}");
        assert!(r.ends_with(&format!("; set {})", g.set)), "{r}");
        println!("{r}");
    }
    // the row's command loads it
    let r = row("marimba", "Marimba (generated)");
    s.run(&tokenize(&r.trim().split(" (warm").next().unwrap().split(" (bright").next().unwrap().split(" (dark").next().unwrap().replace("<track>", "keys")).unwrap()).unwrap();
    assert_eq!(Song::load(&path).unwrap().instrument("keys").unwrap().id, "builtin:gen:marimba");
}
