//! The queue: one job at a time, each through its stages, each finished stage noted so a restart
//! carries on after it. A failure ends that job only.

use super::cut::{self, cut_words, parse_transcript};
use super::runner::Runner;
use super::{link, read_status, source_dirs, write_status, REST, TRANSCRIPT, VOCALS, WORDS_JSON};
use crate::samples::load_audio;
use music_model::seams::{WordSource, WordTake};
use serde_json::{json, Value};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};

const LOCK: &str = "worker.lock";

fn lock_file(bank: &Path) -> std::io::Result<File> {
    std::fs::create_dir_all(bank)?;
    std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(bank.join(LOCK))
}

/// A background process holds the queue. The lock ends with its process, even a crashed one.
pub(crate) fn worker_running(bank: &Path) -> bool {
    match lock_file(bank).map(|f| f.try_lock()) {
        Ok(Ok(())) => false,
        Ok(Err(TryLockError::WouldBlock)) => true,
        _ => false,
    }
}

fn runnable(state: &str) -> bool {
    !matches!(state, "ready" | "failed")
}

/// Bump when cutting changes: sources cut by an older version are cut again from what they have.
const CUT_VERSION: u64 = 2;

/// Does this source want the worker? Unfinished, or ready from an older way of cutting.
fn wants_work(st: &Value) -> bool {
    let state = st["state"].as_str().unwrap_or("queued");
    runnable(state) || (state == "ready" && st["cut_version"].as_u64().unwrap_or(1) < CUT_VERSION)
}

pub(crate) fn has_work(bank: &Path) -> bool {
    source_dirs(bank).iter().any(|d| wants_work(&read_status(d)))
}

/// The sources, oldest first.
pub fn source_order(bank: &Path) -> Vec<PathBuf> {
    let mut v: Vec<(u64, PathBuf)> = source_dirs(bank).into_iter().map(|d| (read_status(&d)["added"].as_u64().unwrap_or(0), d)).collect();
    v.sort();
    v.into_iter().map(|x| x.1).collect()
}

/// The file the scripts write how far their stage is to; a new stage starts without it.
const PROGRESS: &str = "progress.txt";

/// One source as the `words` command shows it.
pub fn status_of(dir: &Path) -> WordSource {
    let st = read_status(dir);
    WordSource {
        name: dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        status: st["state"].as_str().unwrap_or("failed").to_string(),
        words: st["words"].as_u64().unwrap_or(0) as usize,
        error: st["error"].as_str().unwrap_or("").to_string(),
        progress: std::fs::read_to_string(dir.join(PROGRESS)).ok().and_then(|t| t.trim().parse::<f64>().ok()).unwrap_or(0.0).clamp(0.0, 1.0),
    }
}

/// Take the queue if no other process has it, run it, and exit the loop when it is empty. A job
/// added just as the queue emptied is picked up after the lock is let go.
pub fn run_queue_locked(bank: &Path, runner: &dyn Runner) {
    loop {
        let Ok(file) = lock_file(bank) else { return };
        if file.try_lock().is_err() {
            return;
        }
        run_queue(bank, runner);
        drop(file);
        if !has_work(bank) {
            return;
        }
    }
}

/// How many times a job may start before it counts as failed.
const MAX_TRIES: u64 = 3;

/// Run every waiting job, oldest first, until none is left. Jobs added meanwhile are seen.
pub fn run_queue(bank: &Path, runner: &dyn Runner) {
    while let Some(dir) = source_order(bank).into_iter().find(|d| wants_work(&read_status(d))) {
        // a worker killed mid-job leaves it in its stage; it gets a few more tries, not endless ones
        let mut st = read_status(&dir);
        let tries = st["tries"].as_u64().unwrap_or(0);
        st["tries"] = json!(tries + 1);
        if tries >= MAX_TRIES {
            st["state"] = json!("failed");
            st["error"] = json!("The job crashed.");
        }
        if write_status(&dir, &st).is_err() {
            let _ = std::fs::remove_file(dir.join("status.json"));
            continue;
        }
        if tries >= MAX_TRIES {
            continue;
        }
        let at = dir.clone();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_job(bank, &at, runner)));
        let error = match r {
            Ok(Ok(())) => continue,
            Ok(Err((d, e))) => (d, e),
            Err(_) => (dir, "The job crashed.".to_string()),
        };
        let mut st = read_status(&error.0);
        st["state"] = json!("failed");
        st["error"] = json!(error.1);
        if write_status(&error.0, &st).is_err() {
            // a job that can't be marked would run forever
            let _ = std::fs::remove_file(error.0.join("status.json"));
        }
    }
}

fn done(st: &Value, stage: &str) -> bool {
    st["done"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(stage)))
}

fn set_state(dir: &Path, st: &mut Value, state: &str) -> Result<(), String> {
    let _ = std::fs::remove_file(dir.join(PROGRESS));
    st["state"] = json!(state);
    st["started"] = json!(super::now_ms());
    write_status(dir, st)
}

fn finish_stage(dir: &Path, st: &mut Value, stage: &str) -> Result<(), String> {
    if let Some(t) = st["started"].as_u64() {
        st["seconds"][stage] = json!((super::now_ms().saturating_sub(t) as f64 / 100.0).round() / 10.0);
    }
    match st["done"].as_array_mut() {
        Some(a) => a.push(json!(stage)),
        None => st["done"] = json!([stage]),
    }
    write_status(dir, st)
}

/// The job's stages. An error comes back with the folder the job is in by then.
fn run_job(bank: &Path, dir: &Path, runner: &dyn Runner) -> Result<(), (PathBuf, String)> {
    let mut st = read_status(dir);
    st["error"] = json!("");
    let mut dir = dir.to_path_buf();
    if !done(&st, "downloading") {
        set_state(&dir, &mut st, "downloading").map_err(|e| (dir.clone(), e))?;
        dir = download(bank, &dir, &mut st, runner).map_err(|e| e)?;
    }
    stages_after_download(&dir, &mut st, runner).map_err(|e| (dir.clone(), e))
}

/// Run the download, name the folder after the title, and return the folder.
fn download(bank: &Path, dir: &Path, st: &mut Value, runner: &dyn Runner) -> Result<PathBuf, (PathBuf, String)> {
    let url = st["url"].as_str().unwrap_or("").to_string();
    let got = runner.fetch(&url, dir).map_err(|e| (dir.to_path_buf(), e))?;
    if !got.file.is_file() {
        return Err((dir.to_path_buf(), "No audio came back for that link.".into()));
    }
    let name = got.file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    st["audio"] = json!(name);
    st["title"] = json!(got.title);
    // the id is the name until the title is known
    let mut base = link::slug(&got.title);
    if base.is_empty() {
        base = format!("video_{}", st["video_id"].as_str().unwrap_or("x").to_ascii_lowercase());
    }
    let free = if !bank.join(&base).exists() { base.clone() } else { (2..).map(|k| format!("{base}_{k}")).find(|n| !bank.join(n).exists()).unwrap() };
    let target = bank.join(&free);
    let moved = std::fs::rename(dir, &target).is_ok();
    let at = if moved { target } else { dir.to_path_buf() };
    finish_stage(&at, st, "downloading").map_err(|e| (at.clone(), e))?;
    Ok(at)
}

fn stages_after_download(dir: &Path, st: &mut Value, runner: &dyn Runner) -> Result<(), String> {
    let audio = dir.join(st["audio"].as_str().ok_or("The source audio is missing.")?);
    if !audio.is_file() {
        return Err("The source audio is missing.".into());
    }
    if !done(st, "separating") {
        if st["raw"].as_bool().unwrap_or(false) {
            st["vocal"] = json!("original");
        } else {
            set_state(dir, st, "separating")?;
            runner.separate(&audio, dir)?;
            let keep = keep_original(&audio, &dir.join(REST), dir)?;
            st["vocal"] = json!(if keep.0 { "original" } else { "separated" });
            st["rest_db"] = json!((keep.1 * 10.0).round() / 10.0);
        }
        finish_stage(dir, st, "separating")?;
    }
    let vocal = if st["vocal"].as_str() == Some("separated") { dir.join(VOCALS) } else { audio.clone() };
    if !vocal.is_file() {
        return Err("The vocal stem is missing.".into());
    }
    let transcript = dir.join(TRANSCRIPT);
    if !done(st, "transcribing") {
        set_state(dir, st, "transcribing")?;
        runner.transcribe(&vocal, &transcript)?;
        finish_stage(dir, st, "transcribing")?;
    }
    set_state(dir, st, "cutting")?;
    let text = std::fs::read_to_string(&transcript).map_err(|e| format!("transcript: {e}"))?;
    let words = parse_transcript(&text)?;
    let data = load_audio(&vocal)?;
    let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let words_dir = dir.join("words");
    let _ = std::fs::remove_dir_all(&words_dir);
    let takes = cut_words(data.left(), data.right(), &words, &name, &words_dir)?;
    write_words(dir, &name, &takes)?;
    st["words"] = json!(takes.len());
    st["cut_version"] = json!(CUT_VERSION);
    st["tries"] = json!(0);
    finish_stage(dir, st, "cutting")?;
    set_state(dir, st, "ready")
}

/// Was the source already an acapella? Reads the stem left after separation, and removes it: only
/// the vocal stem is kept. When the original is kept, the vocal stem goes too. Returns the decision
/// and how far below the original the rest is, in dB.
fn keep_original(audio: &Path, rest: &Path, dir: &Path) -> Result<(bool, f64), String> {
    let original = load_audio(audio)?;
    let other = load_audio(rest)?;
    let keep = cut::is_acapella([original.left(), original.right()], [other.left(), other.right()]);
    let below = cut::rms_db([original.left(), original.right()]) - cut::rms_db([other.left(), other.right()]);
    drop(other);
    let _ = std::fs::remove_file(rest);
    if keep {
        let _ = std::fs::remove_file(dir.join(VOCALS));
    }
    Ok((keep, below))
}

fn write_words(dir: &Path, source: &str, takes: &[WordTake]) -> Result<(), String> {
    let list: Vec<Value> = takes
        .iter()
        .map(|t| json!({"id": t.id, "source": t.source, "text": t.text, "time": t.time, "length": t.length, "confidence": t.confidence, "pitch": t.pitch, "clean": t.clean}))
        .collect();
    let text = serde_json::to_string(&json!({"source": source, "words": list})).map_err(|e| e.to_string())?;
    let tmp = dir.join("words.json.tmp");
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join(WORDS_JSON)).map_err(|e| e.to_string())
}

/// `words.json` back into takes.
pub(crate) fn parse_words(text: &str) -> Result<Vec<WordTake>, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let list = v["words"].as_array().ok_or("no words list")?;
    list.iter()
        .map(|w| {
            let s = |k: &str| w[k].as_str().map(str::to_string).ok_or(format!("word has no {k}"));
            let n = |k: &str| w[k].as_f64().ok_or(format!("word has no {k}"));
            Ok(WordTake { id: s("id")?, source: s("source")?, text: s("text")?, time: n("time")?, length: n("length")?, confidence: n("confidence")?, pitch: w["pitch"].as_f64(), clean: w["clean"].as_bool().unwrap_or(false) })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Bank, Fetched};
    use super::*;
    use crate::samples::write_wav;
    use music_model::seams::WordBank;
    use std::cell::RefCell;

    /// A temp folder that goes away with the test.
    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Tmp {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let p = std::env::temp_dir().join(format!("wb_jobs_{tag}_{}_{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn tone(gain: f32) -> Vec<f32> {
        (0..48000).map(|i| gain * (i as f32 / 48000.0 * 300.0 * std::f32::consts::TAU).sin()).collect()
    }

    fn wav(path: &Path, gain: f32) {
        let x = tone(gain);
        write_wav(path, [&x, &x], 24).unwrap();
    }

    const WORDS: &str = r#"{"words":[{"start":0.1,"end":0.4,"text":"hello","confidence":0.9},{"start":0.5,"end":0.8,"text":"there","confidence":0.3}]}"#;

    /// Records the stages and fails the ones named in `fail`.
    #[derive(Default)]
    struct Fake {
        log: RefCell<Vec<String>>,
        fail: RefCell<Vec<String>>,
        rest_gain: f32,
        title: String,
    }

    impl Fake {
        fn new(rest_gain: f32) -> Fake {
            Fake { rest_gain, title: "My Video: Title!".into(), ..Default::default() }
        }
        fn hit(&self, stage: &str, who: &Path) -> Result<(), String> {
            let name = who.file_stem().unwrap_or_default().to_string_lossy().to_string();
            self.log.borrow_mut().push(stage.to_string());
            if self.fail.borrow().iter().any(|f| f == stage || f == &name) {
                return Err(format!("{stage} went wrong"));
            }
            Ok(())
        }
    }

    impl Runner for Fake {
        fn fetch(&self, _: &str, dir: &Path) -> Result<Fetched, String> {
            self.hit("fetch", dir)?;
            let f = dir.join("source.wav");
            wav(&f, 0.5);
            Ok(Fetched { file: f, title: self.title.clone() })
        }
        fn separate(&self, audio: &Path, dir: &Path) -> Result<(), String> {
            self.hit("separate", audio)?;
            wav(&dir.join("vocals.wav"), 0.4);
            wav(&dir.join("no_vocals.wav"), self.rest_gain);
            Ok(())
        }
        fn transcribe(&self, audio: &Path, out: &Path) -> Result<(), String> {
            self.hit("transcribe", audio)?;
            let base = audio.file_name().unwrap().to_string_lossy().to_string();
            self.log.borrow_mut().push(format!("on {base}"));
            std::fs::write(out, WORDS).unwrap();
            Ok(())
        }
    }

    fn source_file(t: &Tmp, name: &str) -> PathBuf {
        let f = t.0.join(name);
        wav(&f, 0.5);
        f
    }

    fn state(bank: &Bank, name: &str) -> String {
        bank.sources_now().iter().find(|s| s.name == name).unwrap_or_else(|| panic!("{name}")).status.clone()
    }

    #[test]
    fn words_stages_run_in_order_and_cut_from_the_vocal_stem() {
        let t = Tmp::new("order");
        let bank = Bank::quiet(&t.0.join("bank"));
        let fake = Fake::new(0.3);
        let f = source_file(&t, "Song One.wav");
        assert_eq!(bank.add_files(&[f], false).unwrap(), ["queued song_one"]);
        assert_eq!(state(&bank, "song_one"), "queued");
        run_queue(&bank.root, &fake);
        assert_eq!(*fake.log.borrow(), ["separate", "transcribe", "on vocals.wav"]);
        let s = &bank.sources_now()[0];
        assert_eq!((s.status.as_str(), s.words), ("ready", 2));
        let d = bank.root.join("song_one");
        assert!(d.join("words").join("w00001.wav").is_file() && d.join("vocals.wav").is_file());
        let st = read_status(&d);
        assert!(st["seconds"]["separating"].is_f64() && st["seconds"]["cutting"].is_f64(), "{st}");
        assert!(!d.join("no_vocals.wav").exists(), "only the vocal stem is kept");
    }

    #[test]
    fn words_an_acapella_keeps_the_original_audio() {
        let t = Tmp::new("acap");
        let bank = Bank::quiet(&t.0.join("bank"));
        let fake = Fake::new(0.001);
        bank.add_files(&[source_file(&t, "a.wav")], false).unwrap();
        run_queue(&bank.root, &fake);
        assert_eq!(*fake.log.borrow(), ["separate", "transcribe", "on source.wav"]);
        assert!(!bank.root.join("a").join("vocals.wav").exists());
    }

    #[test]
    fn words_raw_skips_separation() {
        let t = Tmp::new("raw");
        let bank = Bank::quiet(&t.0.join("bank"));
        let fake = Fake::new(0.3);
        bank.add_files(&[source_file(&t, "a.wav")], true).unwrap();
        run_queue(&bank.root, &fake);
        assert_eq!(*fake.log.borrow(), ["transcribe", "on source.wav"]);
    }

    #[test]
    fn words_a_ready_source_from_older_cutting_is_cut_again_without_the_slow_stages() {
        let t = Tmp::new("recut");
        let bank = Bank::quiet(&t.0.join("bank"));
        let fake = Fake::new(0.3);
        bank.add_files(&[source_file(&t, "a.wav")], false).unwrap();
        run_queue(&bank.root, &fake);
        assert!(!has_work(&bank.root), "this version's cuts stay");
        let d = bank.root.join("a");
        let mut st = read_status(&d);
        st.as_object_mut().unwrap().remove("cut_version");
        st["tries"] = json!(2);
        write_status(&d, &st).unwrap();
        std::fs::remove_file(d.join("words").join("w00001.wav")).unwrap();
        fake.log.borrow_mut().clear();
        assert!(has_work(&bank.root));
        run_queue(&bank.root, &fake);
        assert!(fake.log.borrow().is_empty(), "{:?}", fake.log.borrow());
        assert_eq!(state(&bank, "a"), "ready");
        assert!(d.join("words").join("w00001.wav").is_file());
        assert_eq!(read_status(&d)["tries"], json!(0));
        assert!(!has_work(&bank.root));
    }

    #[test]
    fn words_a_restart_resumes_after_the_last_finished_stage() {
        let t = Tmp::new("resume");
        let bank = Bank::quiet(&t.0.join("bank"));
        let fake = Fake::new(0.3);
        bank.add_files(&[source_file(&t, "a.wav")], false).unwrap();
        // the first run dies in transcribing, after separation
        fake.fail.borrow_mut().push("transcribe".into());
        run_queue(&bank.root, &fake);
        assert_eq!(state(&bank, "a"), "failed");
        // as a killed process leaves it: mid-stage, not failed
        let d = bank.root.join("a");
        let mut st = read_status(&d);
        st["state"] = json!("transcribing");
        write_status(&d, &st).unwrap();
        fake.fail.borrow_mut().clear();
        fake.log.borrow_mut().clear();
        assert!(has_work(&bank.root));
        run_queue(&bank.root, &fake);
        assert_eq!(*fake.log.borrow(), ["transcribe", "on vocals.wav"], "separation isn't repeated");
        assert_eq!(state(&bank, "a"), "ready");
    }

    #[test]
    fn words_progress_comes_from_the_stage_and_a_new_stage_starts_at_nothing() {
        let t = Tmp::new("progress");
        let dir = t.0.join("song");
        std::fs::create_dir_all(&dir).unwrap();
        write_status(&dir, &json!({"state": "separating"})).unwrap();
        std::fs::write(dir.join(PROGRESS), "0.420").unwrap();
        assert_eq!(status_of(&dir).progress, 0.42);
        set_state(&dir, &mut json!({}), "transcribing").unwrap();
        assert_eq!(status_of(&dir).progress, 0.0);
    }

    #[test]
    fn words_a_job_that_keeps_killing_the_worker_stops_being_tried() {
        struct Counts(std::cell::Cell<u32>);
        impl Runner for Counts {
            fn fetch(&self, _: &str, _: &Path) -> Result<Fetched, String> {
                self.0.set(self.0.get() + 1);
                Err("no".into())
            }
            fn separate(&self, _: &Path, _: &Path) -> Result<(), String> {
                self.0.set(self.0.get() + 1);
                Err("no".into())
            }
            fn transcribe(&self, _: &Path, _: &Path) -> Result<(), String> {
                self.0.set(self.0.get() + 1);
                Err("no".into())
            }
        }
        let t = Tmp::new("tries");
        let dir = t.0.join("song");
        std::fs::create_dir_all(&dir).unwrap();
        write_status(&dir, &json!({"state": "separating", "tries": MAX_TRIES})).unwrap();
        let r = Counts(std::cell::Cell::new(0));
        run_queue(&t.0, &r);
        assert_eq!(r.0.get(), 0);
        assert_eq!(read_status(&dir)["state"], "failed");
        assert_eq!(read_status(&dir)["error"], "The job crashed.");
    }

    #[test]
    fn words_a_failed_job_does_not_stop_the_queue() {
        let t = Tmp::new("fail");
        let bank = Bank::quiet(&t.0.join("bank"));
        let fake = Fake::new(0.3);
        bank.add_files(&[source_file(&t, "bad.wav"), source_file(&t, "good.wav")], false).unwrap();
        // the failure comes from the first job's stage only
        let d = bank.root.join("bad");
        std::fs::remove_file(d.join("source.wav")).unwrap();
        run_queue(&bank.root, &fake);
        let bad = bank.sources_now().into_iter().find(|s| s.name == "bad").unwrap();
        assert_eq!(bad.status, "failed");
        assert!(bad.error.contains("missing"), "{}", bad.error);
        assert_eq!(state(&bank, "good"), "ready");
    }

    #[test]
    fn words_a_failure_at_each_stage_is_reported() {
        for (stage, expect) in [("separate", "separate went wrong"), ("transcribe", "transcribe went wrong")] {
            let t = Tmp::new("stage");
            let bank = Bank::quiet(&t.0.join("bank"));
            let fake = Fake::new(0.3);
            fake.fail.borrow_mut().push(stage.into());
            bank.add_files(&[source_file(&t, "a.wav")], false).unwrap();
            run_queue(&bank.root, &fake);
            let s = bank.sources_now().remove(0);
            assert_eq!((s.status.as_str(), s.error.as_str()), ("failed", expect));
        }
    }

    #[test]
    fn words_a_bad_transcript_fails_the_job_only() {
        struct BadJson;
        impl Runner for BadJson {
            fn fetch(&self, _: &str, _: &Path) -> Result<Fetched, String> {
                Err("no".into())
            }
            fn separate(&self, _: &Path, _: &Path) -> Result<(), String> {
                Err("no".into())
            }
            fn transcribe(&self, _: &Path, out: &Path) -> Result<(), String> {
                std::fs::write(out, "{").unwrap();
                Ok(())
            }
        }
        let t = Tmp::new("badjson");
        let bank = Bank::quiet(&t.0.join("bank"));
        bank.add_files(&[source_file(&t, "a.wav")], true).unwrap();
        run_queue(&bank.root, &BadJson);
        let s = bank.sources_now().remove(0);
        assert_eq!(s.status, "failed");
        assert!(s.error.contains("bad transcript"), "{}", s.error);
    }

    #[test]
    fn words_a_link_downloads_first_and_takes_the_video_title() {
        let t = Tmp::new("link");
        let bank = Bank::quiet(&t.0.join("bank"));
        let fake = Fake::new(0.3);
        assert_eq!(bank.add_target("https://youtu.be/BaW_jenozKc", false).unwrap(), ["queued yt_baw_jenozkc"]);
        run_queue(&bank.root, &fake);
        assert_eq!(*fake.log.borrow(), ["fetch", "separate", "transcribe", "on vocals.wav"]);
        assert_eq!(state(&bank, "my_video_title"), "ready");
        // the same video, by another form of its link, is not added again
        assert_eq!(bank.add_target("https://www.youtube.com/watch?v=BaW_jenozKc", false).unwrap(), ["already added: my_video_title"]);
        assert_eq!(bank.sources_now().len(), 1);
    }

    #[test]
    fn words_a_failed_download_shows_an_error_and_can_be_tried_again() {
        let t = Tmp::new("linkfail");
        let bank = Bank::quiet(&t.0.join("bank"));
        let fake = Fake::new(0.3);
        fake.fail.borrow_mut().push("fetch".into());
        bank.add_target("https://youtu.be/BaW_jenozKc", false).unwrap();
        bank.add_files(&[source_file(&t, "good.wav")], false).unwrap();
        run_queue(&bank.root, &fake);
        assert_eq!(state(&bank, "good"), "ready");
        assert_eq!(state(&bank, "yt_baw_jenozkc"), "failed");
        fake.fail.borrow_mut().clear();
        assert_eq!(bank.add_target("https://youtu.be/BaW_jenozKc", false).unwrap(), ["queued yt_baw_jenozkc again"]);
        run_queue(&bank.root, &fake);
        assert_eq!(state(&bank, "my_video_title"), "ready");
    }

    #[test]
    fn words_links_are_checked_before_anything_is_queued() {
        let t = Tmp::new("linkbad");
        let bank = Bank::quiet(&t.0.join("bank"));
        assert!(bank.add_target("https://example.com/watch?v=BaW_jenozKc", false).is_err());
        assert!(bank.sources_now().is_empty());
    }

    #[test]
    fn words_the_same_file_is_not_added_twice() {
        let t = Tmp::new("dup");
        let bank = Bank::quiet(&t.0.join("bank"));
        let f = source_file(&t, "a.wav");
        bank.add_files(std::slice::from_ref(&f), false).unwrap();
        assert_eq!(bank.add_files(&[f], false).unwrap(), ["already added: a"]);
        assert_eq!(bank.sources_now().len(), 1);
    }

    #[test]
    fn words_a_folder_adds_its_audio_files_only() {
        let t = Tmp::new("folder");
        let bank = Bank::quiet(&t.0.join("bank"));
        let d = t.0.join("in");
        std::fs::create_dir_all(&d).unwrap();
        wav(&d.join("one.wav"), 0.5);
        wav(&d.join("two.wav"), 0.5);
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        assert_eq!(bank.add_target(&d.to_string_lossy(), false).unwrap(), ["queued one", "queued two"]);
        assert!(bank.add_target(&t.0.join("none.wav").to_string_lossy(), false).unwrap_err().contains("No such"));
    }

    #[test]
    fn words_takes_come_back_from_ready_sources_and_remove_works() {
        let t = Tmp::new("takes");
        let mut bank = Bank::quiet(&t.0.join("bank"));
        let fake = Fake::new(0.3);
        bank.add_files(&[source_file(&t, "a.wav")], false).unwrap();
        assert!(bank.takes(None).unwrap().is_empty(), "not ready yet");
        run_queue(&bank.root, &fake);
        let takes = bank.takes(Some("a")).unwrap();
        assert_eq!(takes.len(), 2);
        assert_eq!(takes[0].text, "hello");
        assert!(bank.wav(&takes[1]).unwrap().is_file());
        assert!(bank.takes(Some("none")).unwrap().is_empty());
        assert!(bank.remove("nope").is_err());
        bank.remove("a").unwrap();
        assert!(bank.takes(None).unwrap().is_empty());
    }

    #[test]
    fn words_only_one_worker_runs_the_queue() {
        let t = Tmp::new("lock");
        let root = t.0.join("bank");
        assert!(!worker_running(&root));
        let held = lock_file(&root).unwrap();
        held.try_lock().unwrap();
        assert!(worker_running(&root));
        let fake = Fake::new(0.3);
        let bank = Bank::quiet(&root);
        bank.add_files(&[source_file(&t, "a.wav")], false).unwrap();
        run_queue_locked(&root, &fake);
        assert!(fake.log.borrow().is_empty(), "the holder of the lock runs the queue");
        drop(held);
        assert!(!worker_running(&root));
    }
}
