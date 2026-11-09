//! The `words` command with a fake bank: nothing here needs Python, a model or audio.

use music_model::commands::{Env, Session};
use music_model::seams::{set_word_bank, Backends, WordBank, WordSource, WordTake, SR};
use music_model::settings::Settings;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

fn tmp(tag: &str) -> PathBuf {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("wb_cmd_{tag}_{}_{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Three words, some with two takes, one hidden, one wav file shared by all of them.
struct Fake {
    wav: PathBuf,
}

fn take(id: &str, text: &str, conf: f64, pitch: Option<f64>) -> WordTake {
    WordTake { id: id.into(), source: "src".into(), text: text.into(), time: 1.0, length: 0.2, confidence: conf, pitch, clean: true }
}

impl WordBank for Fake {
    fn add(&mut self, target: &str, raw: bool) -> SR<Vec<String>> {
        Ok(vec![format!("queued {target} raw={raw}")])
    }
    fn remove(&mut self, _: &str) -> SR<()> {
        Ok(())
    }
    fn sources(&mut self) -> SR<Vec<WordSource>> {
        Ok(vec![WordSource { name: "src".into(), status: "ready".into(), words: 5, error: String::new(), progress: 0.0 }, WordSource { name: "next".into(), status: "separating".into(), words: 0, error: String::new(), progress: 0.0 }])
    }
    fn takes(&mut self, _: Option<&str>) -> SR<Vec<WordTake>> {
        Ok(vec![take("w1", "Hello,", 0.9, Some(61.4)), take("w2", "hello", 0.8, None), take("w3", "world", 0.95, Some(60.0)), take("w4", "quiet", 0.3, None), take("w5", "there", 0.7, None)])
    }
    fn wav(&mut self, _: &WordTake) -> SR<PathBuf> {
        Ok(self.wav.clone())
    }
}

fn fake_bank(_: &Path) -> Box<dyn WordBank> {
    let wav = std::env::temp_dir().join("wb_cmd_shared.wav");
    if !wav.is_file() {
        std::fs::write(&wav, b"RIFF").unwrap();
    }
    Box::new(Fake { wav })
}

/// A session on a new song, with or without the Python folder.
fn session(tag: &str, venv: bool) -> (Session, PathBuf) {
    set_word_bank(fake_bank);
    let d = tmp(tag);
    if venv {
        std::fs::create_dir_all(d.join("tools").join("word_bank_venv")).unwrap();
    }
    let settings = Settings {
        tools: d.join("tools"),
        projects: d.join("projects"),
        sample_folders: vec![],
        plugin_folders: vec![],
        song_folders: vec![],
        reports: d.join("reports"),
        mcp_port: 0,
        file: None,
        code: d.clone(),
    };
    let song = d.join("t.song.toml");
    let mut s = Session::new(&song, Some("test"), Rc::new(Env::new(settings)), Rc::new(RefCell::new(Backends::none()))).unwrap();
    run(&mut s, "new key=\"C major\" bpm=120 bars=4").unwrap();
    run(&mut s, "track add vox").unwrap();
    (s, d)
}

fn run(s: &mut Session, line: &str) -> Result<Vec<String>, String> {
    s.run(&music_model::commands::tokenize(line).map_err(|_| "bad line".to_string())?)
}

#[test]
fn words_does_not_exist_without_the_python_folder() {
    let (mut s, _) = session("off", false);
    let e = run(&mut s, "words").unwrap_err();
    assert!(e.contains("unknown command 'words'"), "{e}");
    assert!(!run(&mut s, "help").unwrap().join("\n").contains("words add"));
    assert!(run(&mut s, "help words").unwrap_err().contains("no command"));
    assert!(run(&mut s, "words place vox 1 \"hello\"").is_err());
    assert!(s.need().unwrap().clips.is_empty());
}

#[test]
fn words_shows_in_help_with_the_python_folder() {
    let (mut s, _) = session("on", true);
    let h = run(&mut s, "help").unwrap().join("\n");
    assert!(h.contains("words add"), "{h}");
    assert!(run(&mut s, "help words").unwrap().join("\n").contains("words place"));
}

#[test]
fn words_lists_status_and_adds() {
    let (mut s, _) = session("list", true);
    let out = run(&mut s, "words").unwrap();
    assert_eq!(out, ["src: ready, 5 words", "next: separating"]);
    assert_eq!(run(&mut s, "words add \"https://youtu.be/x\"").unwrap(), ["queued https://youtu.be/x raw=false"]);
    assert_eq!(run(&mut s, "words add \"C:/a b.mp3\" raw").unwrap(), ["queued C:/a b.mp3 raw=true"]);
}

#[test]
fn words_vocab_counts_takes_and_hides_low_confidence() {
    let (mut s, _) = session("vocab", true);
    let out = run(&mut s, "words vocab").unwrap();
    assert_eq!(out[0], "3 words, 4 takes (word:takes)");
    assert!(out[1].contains("Hello:") || out[1].contains("hello:2"), "{out:?}");
    assert!(!out[1].contains("quiet"));
    assert!(run(&mut s, "words vocab all").unwrap()[1].contains("quiet:1"));
    assert_eq!(run(&mut s, "words vocab wo").unwrap()[0], "1 words, 1 takes (word:takes)");
}

#[test]
fn words_find_lists_takes_best_first() {
    let (mut s, _) = session("find", true);
    let out = run(&mut s, "words find HELLO").unwrap();
    assert_eq!(out[0], "HELLO: 2 takes");
    assert!(out[1].starts_with("#1 w1 src at 1.00 s, 0.20 s, pitch C#4, confidence 0.90"), "{}", out[1]);
    assert!(out[2].starts_with("#2 w2") && out[2].contains("pitch -"), "{}", out[2]);
    assert_eq!(run(&mut s, "words find hello n=1").unwrap().len(), 2);
    assert!(run(&mut s, "words find quiet").unwrap_err().contains("no takes"));
    assert!(run(&mut s, "words find quiet all").is_ok());
}

#[test]
fn words_place_makes_clips_and_undo_takes_them_back() {
    let (mut s, d) = session("place", true);
    let out = run(&mut s, "words place vox 2 \"hello - world hello\" step=1/4").unwrap();
    assert!(out[0].contains("placed 3 words on vox from bar 2 beat 1; the line ends at bar 3 beat 1"), "{out:?}");
    assert_eq!(out[1], "takes: hello#1 - world#1 hello#2");
    let song = s.need().unwrap();
    assert_eq!(song.clips.len(), 3);
    let at: Vec<(i64, f64)> = song.clips.iter().map(|c| (c.bars[0], c.beat.v)).collect();
    assert_eq!(at, [(2, 1.0), (2, 3.0), (2, 4.0)]);
    assert_eq!(song.clips[0].name, "Hello");
    // about 0.2 s at 120 bpm
    assert!((song.clips[0].beats.unwrap().v - 0.4).abs() < 1e-3);
    assert_ne!(song.clips[0].sample, song.clips[2].sample, "a repeat uses another take");
    assert_eq!(song.samples.len(), 3);
    assert!(d.join("t.words").read_dir().unwrap().count() == 3, "the cuts are copied beside the song");
    run(&mut s, "undo").unwrap();
    assert!(s.need().unwrap().clips.is_empty());
    assert!(s.need().unwrap().samples.is_empty());
    run(&mut s, "redo").unwrap();
    assert_eq!(s.need().unwrap().clips.len(), 3);
}

#[test]
fn words_place_is_one_undo_step() {
    let (mut s, _) = session("undo", true);
    let before = s.history().len();
    run(&mut s, "words place vox 1 \"hello world there\"").unwrap();
    assert_eq!(s.history().len(), before + 1);
}

#[test]
fn words_take_numbers_choose_the_take() {
    let (mut s, _) = session("num", true);
    let out = run(&mut s, "words place vox 1 \"hello#2\"").unwrap();
    assert_eq!(out[1], "takes: hello#2");
    assert!(s.need().unwrap().clips[0].sample.ends_with("w2"));
    let e = run(&mut s, "words place vox 1 \"hello#9\"").unwrap_err();
    assert!(e.contains("no such take: hello#9 (hello has 2 takes)"), "{e}");
}

#[test]
fn words_missing_words_change_nothing_and_name_close_matches() {
    let (mut s, d) = session("missing", true);
    let text = std::fs::read_to_string(&s.path).unwrap();
    let e = run(&mut s, "words place vox 1 \"hello wurld zzzzqq\"").unwrap_err();
    assert!(e.contains("no takes of: wurld (close: world), zzzzqq"), "{e}");
    assert!(s.need().unwrap().clips.is_empty());
    assert_eq!(std::fs::read_to_string(&s.path).unwrap(), text);
    assert!(!d.join("t.words").exists(), "no files either");
}

#[test]
fn words_a_long_line_runs_on_and_says_where_it_ended() {
    let (mut s, _) = session("long", true);
    let line = vec!["hello"; 9].join(" ");
    let out = run(&mut s, &format!("words place vox 4 \"{line}\" step=1/2")).unwrap();
    assert!(out[0].contains("the line ends at bar 8 beat 3"), "{out:?}");
    assert!(out.iter().any(|l| l == "the song is now 8 bars"), "{out:?}");
    assert_eq!(s.need().unwrap().info.bars, 8);
    run(&mut s, "undo").unwrap();
    assert_eq!(s.need().unwrap().info.bars, 4, "undo takes the extra bars back");
}

#[test]
fn words_tune_transposes_pitched_words_only() {
    let (mut s, _) = session("tune", true);
    let out = run(&mut s, "words place vox 1 \"hello there\" tune").unwrap();
    assert!(out.iter().any(|l| l.contains("tuned 1 word to C major")), "{out:?}");
    let song = s.need().unwrap();
    // 61.4 is nearest 62 in C major
    assert_eq!(song.clips[0].transpose.v, 0.6);
    assert_eq!(song.clips[1].transpose.v, 0.0);
}

#[test]
fn words_seed_changes_the_takes_and_repeats_exactly() {
    let (mut s, _) = session("seed", true);
    let a = run(&mut s, "words place vox 1 \"hello\" seed=3").unwrap()[1].clone();
    run(&mut s, "undo").unwrap();
    let b = run(&mut s, "words place vox 1 \"hello\" seed=3").unwrap()[1].clone();
    assert_eq!(a, b);
}

#[test]
fn words_place_refuses_bad_requests() {
    let (mut s, _) = session("refuse", true);
    assert!(run(&mut s, "words place nope 1 \"hello\"").is_err());
    assert!(run(&mut s, "words place vox 1 \"- -\"").unwrap_err().contains("no words"));
    assert!(run(&mut s, "words place vox 1 \"hello\" step=2").unwrap_err().contains("step="));
    assert!(run(&mut s, "words place vox 1 \"hello\" source=none").unwrap_err().contains("no source"));
    assert!(run(&mut s, "words frob").unwrap_err().contains("use add"));
}
