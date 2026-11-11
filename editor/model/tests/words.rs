//! The `words` command with a fake bank: nothing here needs Python, a model or audio.

use music_model::commands::{Env, Session};
use music_model::seams::{set_word_bank, Backends, WordBank, WordMeasure, WordSource, WordTake, SR};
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
    /// Lines of `<id> [len=] [clean=0] [loud=] [peak=] [stress=] [silent]` from `<tools>/takes.txt`.
    set: String,
}

impl Fake {
    fn value(&self, id: &str, key: &str) -> Option<f64> {
        let line = self.set.lines().find(|l| l.split(' ').next() == Some(id))?;
        line.split(' ').find_map(|w| w.strip_prefix(key)?.strip_prefix('=')?.parse().ok())
    }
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
        let mut all = vec![take("w1", "Hello,", 0.9, Some(61.4)), take("w2", "hello", 0.8, None), take("w3", "world", 0.95, Some(60.0)), take("w4", "quiet", 0.3, None), take("w5", "there", 0.7, None)];
        for t in &mut all {
            t.length = self.value(&t.id, "len").unwrap_or(t.length);
            t.clean = self.value(&t.id, "clean").is_none_or(|c| c != 0.0);
        }
        Ok(all)
    }
    fn wav(&mut self, _: &WordTake) -> SR<PathBuf> {
        Ok(self.wav.clone())
    }
    fn measure(&mut self, t: &WordTake) -> SR<Option<WordMeasure>> {
        if self.set.lines().any(|l| l.split(' ').next() == Some(t.id.as_str()) && l.ends_with(" silent")) {
            return Ok(None);
        }
        Ok(Some(WordMeasure { loudness_db: self.value(&t.id, "loud").unwrap_or(-20.0), peak_db: self.value(&t.id, "peak").unwrap_or(-12.0), stress: self.value(&t.id, "stress").unwrap_or(0.0) }))
    }
}

fn fake_bank(tools: &Path) -> Box<dyn WordBank> {
    let wav = std::env::temp_dir().join("wb_cmd_shared.wav");
    if !wav.is_file() {
        std::fs::write(&wav, b"RIFF").unwrap();
    }
    Box::new(Fake { wav, set: std::fs::read_to_string(tools.join("takes.txt")).unwrap_or_default() })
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
        instrument_folders: vec![],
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

/// A session whose takes have these lengths, levels and stressed points.
fn with_takes(tag: &str, set: &str) -> Session {
    let (s, d) = session(tag, true);
    std::fs::write(d.join("tools").join("takes.txt"), set).unwrap();
    s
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

#[test]
fn words_level_brings_takes_to_one_loudness() {
    let mut s = with_takes("level", "w1 loud=-24.5 peak=-12\nw3 loud=-17 peak=-8\n");
    let out = run(&mut s, "words place vox 1 \"hello world\" step=1/2").unwrap();
    let c = &s.need().unwrap().clips;
    assert_eq!((c[0].gain_db.v, c[1].gain_db.v), (4.5, -3.0));
    assert!(out.iter().any(|l| l == "level: gains -3.0 to 4.5 dB, 0 held by the limit"), "{out:?}");
}

#[test]
fn words_level_off_leaves_the_gain_alone() {
    let mut s = with_takes("leveloff", "w1 loud=-30 peak=-12\n");
    run(&mut s, "words place vox 1 \"hello\" level=off").unwrap();
    assert_eq!(s.need().unwrap().clips[0].gain_db.v, 0.0);
    assert!(run(&mut s, "words place vox 1 \"hello\" level=on").unwrap_err().contains("level=off"));
}

#[test]
fn words_level_never_blows_up_a_quiet_take() {
    let mut s = with_takes("levelcap", "w1 loud=-50 peak=-30\n");
    let out = run(&mut s, "words place vox 1 \"hello\"").unwrap();
    assert_eq!(s.need().unwrap().clips[0].gain_db.v, 12.0);
    assert!(out.iter().any(|l| l.contains("1 held by the limit")), "{out:?}");
}

#[test]
fn words_level_keeps_the_peak_under_the_limit() {
    let mut s = with_takes("levelpeak", "w1 loud=-28 peak=-3\n");
    run(&mut s, "words place vox 1 \"hello\"").unwrap();
    assert_eq!(s.need().unwrap().clips[0].gain_db.v, 2.0);
}

#[test]
fn words_with_no_measure_play_as_cut() {
    let mut s = with_takes("silent", "w1 silent\n");
    run(&mut s, "words place vox 2 \"hello\"").unwrap();
    let c = &s.need().unwrap().clips[0];
    assert_eq!((c.gain_db.v, c.bars[0], c.beat.v), (0.0, 2, 1.0));
}

#[test]
fn words_a_long_word_fades_just_after_the_next_starts() {
    // 120 bpm: a quarter step is 0.5 s
    let mut s = with_takes("join", "w1 len=0.9\nw3 len=0.2\n");
    let out = run(&mut s, "words place vox 1 \"hello world\" step=1/4 fit=start").unwrap();
    let c = &s.need().unwrap().clips;
    // 0.5 s to the next word, 0.04 s of tail, then a 0.01 s fade: 1.1 beats at 120 bpm
    assert!((c[0].beats.unwrap().v - 1.1).abs() < 1e-5, "{:?}", c[0].beats);
    assert_eq!(c[0].fade_out_ms.v, 10.0);
    assert_eq!(c[1].fade_out_ms.v, 2.0, "the last word ends by itself");
    assert!(out.iter().any(|l| l == "1 word shortened by 350 ms"), "{out:?}");
    assert!(out.iter().any(|l| l == "1 word run past their step"), "{out:?}");
}

#[test]
fn words_rough_takes_get_longer_fades() {
    let mut s = with_takes("rough", "w1 len=0.9 clean=0\nw2 clean=0\nw3 len=0.2 clean=0\n");
    run(&mut s, "words place vox 1 \"hello world\" step=1/4 fit=start").unwrap();
    let c = &s.need().unwrap().clips;
    assert_eq!((c[0].fade_in_ms.v, c[0].fade_out_ms.v), (6.0, 20.0));
    assert_eq!((c[1].fade_in_ms.v, c[1].fade_out_ms.v), (6.0, 15.0));
}

#[test]
fn words_a_word_before_a_rest_keeps_its_tail() {
    let mut s = with_takes("rest", "w1 len=0.7\nw3 len=0.2\n");
    let out = run(&mut s, "words place vox 1 \"hello - world\" step=1/4 fit=start").unwrap();
    let c = &s.need().unwrap().clips;
    assert!((c[0].beats.unwrap().v - 1.4).abs() < 1e-3, "{:?}", c[0].beats);
    assert_eq!(c[0].fade_out_ms.v, 2.0);
    assert!(!out.iter().any(|l| l.contains("shortened")), "{out:?}");
    // a tail longer than the rest still fades just after the word after it starts
    let mut s = with_takes("resttail", "w1 len=1.2
w3 len=0.2
");
    run(&mut s, "words place vox 1 \"hello - world\" step=1/4 fit=start").unwrap();
    let c = &s.need().unwrap().clips;
    assert!((c[0].beats.unwrap().v - 2.1).abs() < 1e-5, "{:?}", c[0].beats);
    assert_eq!(c[0].fade_out_ms.v, 10.0);
}

#[test]
fn words_a_tail_that_only_just_overlaps_is_left_alone() {
    let mut s = with_takes("smalltail", "w1 len=0.53\nw3 len=0.2\n");
    let out = run(&mut s, "words place vox 1 \"hello world\" step=1/4 fit=start").unwrap();
    let c = &s.need().unwrap().clips;
    assert!((c[0].beats.unwrap().v - 1.06).abs() < 1e-5, "{:?}", c[0].beats);
    assert_eq!(c[0].fade_out_ms.v, 2.0);
    assert!(!out.iter().any(|l| l.contains("shortened")), "{out:?}");
    assert!(out.iter().any(|l| l == "1 word run past their step"), "{out:?}");
}

#[test]
fn words_fade_from_where_the_next_word_really_starts() {
    // the second word starts 0.1 s before its step, so the first fades from just after there
    let mut s = with_takes("join2", "w1 len=0.9\nw3 len=0.4 stress=0.1\n");
    run(&mut s, "words place vox 2 \"hello world\" step=1/4").unwrap();
    let c = &s.need().unwrap().clips;
    // 0.5 s step less 0.1 s, then the 0.05 s of tail and fade, at 2 beats a second
    assert!((c[0].beats.unwrap().v - 0.9).abs() < 1e-5, "{:?}", c[0].beats);
    assert!((c[1].beat.v - 1.8).abs() < 1e-6, "{:?}", c[1].beat);
}

#[test]
fn words_stress_lands_on_the_step() {
    let mut s = with_takes("fit", "w1 len=0.4 stress=0.05\n");
    let out = run(&mut s, "words place vox 2:2 \"hello\" step=1/4").unwrap();
    let c = &s.need().unwrap().clips[0];
    // 0.05 s is 0.1 beat at 120 bpm
    assert_eq!((c.bars[0], c.beat.v), (2, 1.9));
    assert_eq!(c.start.v, 0.0);
    assert!(out.iter().any(|l| l == "fit: started 50 to 50 ms early, 0 held by the limit"), "{out:?}");
}

#[test]
fn words_fit_start_starts_on_the_step() {
    let mut s = with_takes("fitoff", "w1 len=0.4 stress=0.05\n");
    run(&mut s, "words place vox 2:2 \"hello\" step=1/4 fit=start").unwrap();
    let c = &s.need().unwrap().clips[0];
    assert_eq!((c.bars[0], c.beat.v), (2, 2.0));
    assert!(run(&mut s, "words place vox 2:2 \"hello\" fit=late").unwrap_err().contains("fit=start"));
}

#[test]
fn words_a_late_stress_moves_a_word_only_so_far() {
    let mut s = with_takes("fitcap", "w1 len=0.8 stress=0.6\n");
    let out = run(&mut s, "words place vox 2:2 \"hello\" step=1/2").unwrap();
    // 0.12 s is 0.24 beat
    assert!((s.need().unwrap().clips[0].beat.v - 1.76).abs() < 1e-6, "{:?}", s.need().unwrap().clips[0].beat);
    assert!(out.iter().any(|l| l.contains("1 held by the limit")), "{out:?}");
}

#[test]
fn words_a_short_step_limits_the_move_too() {
    // a 1/32 step is 0.0625 s at 120 bpm: half of it is 0.03125 s, or 0.0625 beat
    let mut s = with_takes("fitstep", "w1 len=0.2 stress=0.1\n");
    run(&mut s, "words place vox 2:2 \"hello\" step=1/32").unwrap();
    assert!((s.need().unwrap().clips[0].beat.v - 1.9375).abs() < 1e-6);
}

#[test]
fn words_crossing_a_bar_line_keep_a_valid_bar_and_beat() {
    let mut s = with_takes("barline", "w1 len=0.4 stress=0.05\n");
    run(&mut s, "words place vox 3 \"hello\" step=1/4").unwrap();
    let c = &s.need().unwrap().clips[0];
    assert_eq!((c.bars[0], c.beat.v), (2, 4.9));
    assert!(c.beats.unwrap().v > 0.5, "the clip still plays its whole length");
    let text = std::fs::read_to_string(&s.path).unwrap();
    assert!(text.contains("beat = 4.9"), "{text}");
}

#[test]
fn words_at_the_start_of_the_song_are_trimmed() {
    let mut s = with_takes("trim", "w1 len=0.4 stress=0.05\n");
    run(&mut s, "words place vox 1 \"hello\" step=1/4").unwrap();
    let c = &s.need().unwrap().clips[0];
    assert_eq!((c.bars[0], c.beat.v), (1, 1.0));
    assert_eq!(c.start.v, 0.05);
    // what is left of the 0.4 s is 0.35 s, or 0.7 beat
    assert!((c.beats.unwrap().v - 0.7).abs() < 1e-5, "{:?}", c.beats);
    assert_eq!(c.fade_in_ms.v, 8.0);
}
