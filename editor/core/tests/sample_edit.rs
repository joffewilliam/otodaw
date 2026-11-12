//! The sample edits `gain`, `silence` and `part`, and `apply`: each edit does what it says to the
//! frames it names, the live player and the offline render play a song with them to the sample,
//! and `apply` writes a file that is the edited render, never touching the original.
//! Levels are -20 dBFS or quieter and nothing is played aloud.
//!
//! Run: cargo test --release -p music-editor-core --test sample_edit

mod common;
use common::live::*;
use editor_core::session::{model_settings, Audio, Sessions};
use editor_core::settings::Settings;
use music_model::song::Song;
use std::fs;
use std::path::{Path, PathBuf};

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];
const BACK: char = char::from_u32(92).unwrap();

fn read(path: &Path) -> (Vec<f32>, Vec<f32>) {
    let mut r = hound::WavReader::open(path).unwrap();
    let spec = r.spec();
    assert_eq!(spec.channels, 2, "{}", path.display());
    assert_eq!(spec.sample_format, hound::SampleFormat::Float, "the applied file is 32-bit float");
    let all: Vec<f32> = r.samples::<f32>().map(|v| v.unwrap()).collect();
    (all.iter().step_by(2).copied().collect(), all.iter().skip(1).step_by(2).copied().collect())
}

/// A session on a song of one 1 s tone at -20 dBFS (220 Hz) and a track with one clip of it.
struct Bench {
    dir: PathBuf,
    path: PathBuf,
    settings: Settings,
    sessions: Sessions,
}

impl Bench {
    fn new(tag: &str) -> Bench {
        let dir = folder(tag);
        let mut settings = Settings::from_text(None, &dir.join("settings.toml"), &repo()).unwrap();
        settings.reports = dir.join("reports");
        settings.projects = dir.join("projects");
        let path = dir.join("se.song.toml");
        let sessions = Sessions::start(model_settings(&settings, &dir.join("settings.toml")), Audio::rust(&settings), None).unwrap();
        let b = Bench { dir, path, settings, sessions };
        let tone = b.dir.join("tone.wav").to_string_lossy().replace(BACK, "/");
        b.run(&format!("new bpm=120 bars=4\nsample tone \"{tone}\"\ntrack add a\nclip a 1 tone beats=2"));
        b
    }
    fn run(&self, lines: &str) -> Vec<String> {
        let (out, ok) = self.sessions.batch(&self.path, "user", lines).wait();
        assert!(ok, "{lines}: {out:?}");
        out
    }
    fn fails(&self, lines: &str, want: &str) {
        let (out, ok) = self.sessions.batch(&self.path, "user", lines).wait();
        assert!(!ok && out.join("\n").contains(want), "{lines}: {out:?}");
    }
    fn song(&self) -> Song {
        Song::loads(&fs::read_to_string(&self.path).unwrap(), Some(&self.path)).unwrap()
    }
    /// The built sample `name`, as the engine builds it.
    fn built(&self, name: &str) -> (Vec<f32>, Vec<f32>) {
        let mut audio = Audio::rust(&self.settings)();
        let f = self.dir.join(format!("built_{name}.wav"));
        audio.backends.samples.write_wav32(&self.song(), name, &f).unwrap();
        read(&f)
    }
}

#[test]
fn each_edit_touches_the_frames_it_names() {
    let b = Bench::new("se_edits");
    let (plain, _) = b.built("tone");
    assert_eq!(plain.len(), 48000);
    // 1 s of tone: 0.25 s is frame 12000, 0.5 s is 24000
    b.run(
        "sample s_sil tone silence 0.25 0.5\nsample s_gain tone gain -6\nsample s_rev tone part 0 0.5 reverse\nsample s_out tone part 0.5 end fade out\nsample s_in tone part 0 0.5 fade in\nsample s_norm tone part 0 0.5 normalize -26\nsample s_pg tone part 0.25 0.5 gain -12\nsample s_b tone silence 1b 2b",
    );
    let (x, y) = b.built("s_sil");
    assert!(x[..12000] == plain[..12000] && x[24000..] == plain[24000..] && x[12000..24000].iter().all(|v| *v == 0.0) && y[12000..24000].iter().all(|v| *v == 0.0));
    let (x, _) = b.built("s_gain");
    let k = 10f64.powf(-6.0 / 20.0) as f32;
    assert!(x.iter().zip(&plain).all(|(a, p)| (a - p * k).abs() < 1e-7));
    let (x, _) = b.built("s_rev");
    assert!(x[24000..] == plain[24000..] && (0..24000).all(|i| x[i] == plain[23999 - i]));
    let (x, _) = b.built("s_out");
    assert!(x[..24000] == plain[..24000] && x[47999].abs() < 1e-4 && x[36000].abs() <= plain[36000].abs());
    let (x, _) = b.built("s_in");
    assert!(x[24000..] == plain[24000..] && x[0] == 0.0 && x[12000..23000].iter().zip(&plain[12000..23000]).all(|(a, p)| a.abs() <= p.abs() + 1e-9));
    let (x, _) = b.built("s_norm");
    let pk = x[..24000].iter().fold(0f32, |m, v| m.max(v.abs())) as f64;
    assert!((pk - 10f64.powf(-26.0 / 20.0)).abs() < 1e-6, "{pk}");
    assert!(x[24000..] == plain[24000..]);
    let (x, _) = b.built("s_pg");
    let k = 10f64.powf(-12.0 / 20.0) as f32;
    assert!(x[..12000] == plain[..12000] && x[24000..] == plain[24000..] && (12000..24000).all(|i| (x[i] - plain[i] * k).abs() < 1e-7));
    // beats count at the song tempo: 1b to 2b at 120 bpm is 0.5 s to 1 s
    let (x, _) = b.built("s_b");
    assert!(x[..24000] == plain[..24000] && x[24000..].iter().all(|v| *v == 0.0));
    // errors name the edit
    b.fails("sample bad tone silence 2 3\naudition bad", "covers nothing");
    b.fails("sample bad tone gain 40", "gain is -96..24 dB");
    b.fails("sample bad tone part 0 1 wobble", "part <from> <to> reverse");
}

#[test]
fn apply_writes_the_edited_render_to_a_new_file() {
    let b = Bench::new("se_apply");
    b.run("sample ed tone part 0 0.5 reverse silence 0.6 0.7 gain -6 part 0.5 end fade out");
    let source = fs::read(b.dir.join("tone.wav")).unwrap();
    let out = b.run("apply ed ed_final");
    assert!(out.iter().any(|l| l.contains("applied ed into ed_final")), "{out:?}");
    let s = b.song();
    // a new sample that plays the new file with no edits; the original is as it was
    assert!(s.samples["ed_final"].edits.is_empty() && s.samples["ed_final"].from.contains("applied"), "{:?}", s.samples["ed_final"]);
    assert_eq!(s.samples["ed"].edits.len(), 4);
    assert_eq!(s.samples["ed"].from, s.samples["tone"].from);
    assert_eq!(fs::read(b.dir.join("tone.wav")).unwrap(), source, "the source file is never written");
    // the new file is the edited render: sample for sample
    let (el, er) = b.built("ed");
    let (nl, nr) = b.built("ed_final");
    assert_eq!(el.len(), nl.len());
    assert!(el == nl && er == nr, "the applied sample differs from the edited render");
    assert!(el.iter().any(|v| *v != 0.0));
    // the file on disk is the same samples
    let file = fs::read_dir(b.dir.join("se.applied")).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "wav")).unwrap();
    let (fl, fr) = read(&file);
    assert!(fl == el && fr == er);
    // a clip points at it
    b.run("clip set a 1 sample=ed_final");
    assert_eq!(b.song().clips[0].sample, "ed_final");
    // errors: a taken name is never replaced, a sample with no edits, a slice
    b.fails("apply ed ed_final", "already a sample named ed_final");
    b.fails("apply ed tone", "already a sample named tone");
    b.fails("apply tone", "no edits to apply");
    b.fails("apply ed.1", "whole sample");
    // the same sound twice shares the file
    let out = b.run("apply ed");
    assert!(out[0].contains("ed_applied"), "{out:?}");
    assert_eq!(fs::read_dir(b.dir.join("se.applied")).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "wav")).count(), 1);
}

#[test]
fn apply_keeps_the_slices() {
    let b = Bench::new("se_apply_slices");
    b.run("sample ed tone gain -6 chop at 0.25 0.5\nslice ed set 1 gain=-3");
    b.run("apply ed ed_final");
    let s = b.song();
    assert_eq!(s.samples["ed_final"].edits, vec!["chop at 0.25 0.5".to_string()]);
    assert_eq!(s.samples["ed_final"].slices.len(), 1);
    assert_eq!(b.built("ed").0, b.built("ed_final").0);
}

fn song(edits: &str) -> String {
    format!(
        r#"[song]
name = "se"
bpm = 120.0
key = "C minor"
bars = 4

[samples.t]
from = "tone.wav"
edits = [{edits}]

[[tracks]]
name = "a"

[[clips]]
track = "a"
bars = [1, 4]
sample = "t"
loop = true
"#
    )
}

/// The live player against the offline render of `text`, to the sample.
fn nulls(tag: &str, text: &str) {
    let mut r = Rig::new(tag, text);
    r.ready(1);
    let after = render(&r.song(text), &mut r.editor(), true).audio;
    r.player.set_loop(0, 0);
    r.player.seek(0);
    r.player.play();
    let lat = r.latency();
    let out = r.run(after[0].len() + lat, SIZES);
    let (worst, first, frames) = compare(&out, lat, &after);
    println!("{tag}: {frames} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(frames > 2 * 48000, "only {frames} frames compared");
    assert!(rms(&after[0]) > 1e-4, "the render is silent");
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
}

#[test]
fn sample_edits_play_live_as_offline() {
    nulls("se_live_gain", &song(r#""gain -6", "silence 0.25 0.4""#));
    nulls("se_live_part", &song(r#""part 0 0.5 reverse", "part 0.5 end fade out", "part 0 0.25 fade in", "part 0.1 0.9 normalize -26""#));
}

#[test]
fn a_song_with_none_of_the_new_keys_saves_as_it_was() {
    let text = song(r#""fade out 20ms""#);
    let s = Song::loads(&text, None).unwrap();
    let out = s.dumps();
    let clip = out.split("[[clips]]").nth(1).unwrap();
    assert!(!clip.contains("name =") && !clip.contains("color ="), "{out}");
    assert!(out.contains("edits = [
  \"fade out 20ms\",
]"), "{out}");
    assert_eq!(Song::loads(&out, None).unwrap().dumps(), out);
}

/// The batch that froze the editor on 2026-11-11, as the agent sent it: vocal chops cut from a
/// sample it had just sliced at 0.22 s and 0.83 s, trimmed to exactly those points. The new
/// sample kept a slice that started past its end; listing the slices read past the audio, and the
/// panic stopped every song command until the editor restarted.
#[test]
fn chops_trimmed_from_a_sliced_sample_keep_the_commands_running() {
    let b = Bench::new("se_trim_sliced");
    b.run("sample vox tone chop at 0.22 0.83");
    let agent = "agent:claude";
    let t = b.sessions.batch(&b.path, agent, "sample vchop vox trim 0.22s 0.83s fade in 3ms fade out 30ms\nsample vchop2 vox trim 0.83s end fade in 3ms fade out 60ms");
    let run = t.run.clone();
    let (out, ok) = t.wait();
    assert!(ok, "{out:?}");
    assert_eq!(run.state().ok, Some(true));
    assert!(out.iter().any(|l| l.starts_with("1: vchop: 0.61 s")), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("2: vchop2: 0.17 s")), "{out:?}");
    // every slice the listing names plays
    let song = b.song();
    for name in ["vchop", "vchop2"] {
        let mut audio = Audio::rust(&b.settings)();
        let whole = audio.backends.samples.build(&song, name).unwrap();
        assert!(whole.slices.iter().all(|&(a, z)| a < z && z <= whole.frames), "{name}: {:?}", whole.slices);
        for i in 0..whole.slices.len() {
            audio.backends.samples.build(&song, &format!("{name}.{i}")).unwrap();
        }
    }
    // the next batch runs
    let (out, ok) = b.sessions.batch(&b.path, agent, "track add after_chops").wait();
    assert!(ok, "{out:?}");
}
