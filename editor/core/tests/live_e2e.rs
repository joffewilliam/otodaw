//! End-to-end check of the live view (docs/editor.md part 14, step 4) with the real render
//! worker and `daw.py`. Needs the Python tools; takes a minute or two, so it is ignored by default:
//!
//!     cargo test -p music-editor-core --release --test live_e2e -- --ignored --nocapture
//!
//! It opens a copy of riddim_01 with its own song and reports folders, plays from bar 31 in real
//! time into a buffer (no sound card), runs a 14-line batch through `daw.py` from a shell, and
//! checks: the batch is one song update; the change log shows every line with who and result;
//! exactly the hat clips are striped (a volume change inside the drums group needs new audio,
//! the zap volume does not: the player mixes zap itself); hat and zap are outlined and nothing
//! else; each line's own change is known; and the stripes go when the player switches to the
//! new audio.

use editor_core::engine::{Engine, SR};
use editor_core::live::SongDoc;
use editor_core::settings::{settings_file, Settings};
use editor_core::song::Song;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn code() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn wait(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed().as_secs() < secs, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

const BATCH: &str = "track set hat vol=-4
track set hat vol=-5
track set hat vol=-6
track set hat vol=-7
track set hat vol=-8
track set hat vol=-9
track set hat vol=-10
track set hat vol=-11
track set hat vol=-12
track set zap vol=-2
clip remove zap 34
track hat
track set hat vol=-9
track set nosuch vol=-3
";

#[test]
#[ignore]
fn batch_shows_in_the_log_stripes_and_outlines() {
    let code = code();
    let user = Settings::load_from(&settings_file(), &code).unwrap();
    let dir = std::env::temp_dir().join(format!("music_editor_live_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for d in ["songs", "reports", "outputs"] {
        std::fs::create_dir_all(dir.join(d)).unwrap();
    }
    let song_path = dir.join("songs").join("riddim_01.song.toml");
    std::fs::copy(code.join("tools/music/songs/riddim_01.song.toml"), &song_path).unwrap();
    let fwd = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let sfile = dir.join("settings.toml");
    std::fs::write(
        &sfile,
        format!(
            "tools = \"{}\"\nsong_folders = [\"{}\"]\nreports = \"{}\"\nsample_folders = []\nplugin_folders = []\nplayback = \"python\"\n",
            fwd(&user.tools), fwd(&dir.join("songs")), fwd(&dir.join("reports"))
        ),
    )
    .unwrap();
    let settings = Settings::load_from(&sfile, &code).unwrap();
    assert_eq!(settings.reports, dir.join("reports"));
    let before = SongDoc::parse(&std::fs::read_to_string(&song_path).unwrap()).unwrap();
    let hat: Vec<usize> = before.clips.iter().enumerate().filter(|(_, (_, c))| c["track"].as_str() == Some("hat")).map(|(i, _)| i).collect();
    assert_eq!(hat.len(), 171);

    let (engine, mut port) = Engine::start(settings.clone(), Some(dir.join("outputs"))).unwrap();
    let t_open = Instant::now();
    engine.open(&song_path);
    wait("the first render", 600, || engine.view().ready_version >= 1);
    println!("first render ready after {:.1} s", t_open.elapsed().as_secs_f64());
    let grid = Song::load(&song_path).unwrap().grid(SR);
    engine.send(editor_core::mixer::Msg::Seek(grid.line(30)));
    engine.send(editor_core::mixer::Msg::Play);
    let stop = Arc::new(AtomicBool::new(false));
    let stop2 = stop.clone();
    let th = std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut done = 0u64;
        let mut buf = vec![0f32; 2 * 480];
        while !stop2.load(Ordering::Relaxed) {
            port.process(&mut buf);
            done += 480;
            let due = Duration::from_secs_f64(done as f64 / SR as f64);
            let el = t0.elapsed();
            if due > el {
                std::thread::sleep(due - el);
            }
        }
    });
    wait("the first audio playing", 30, || engine.shared.set_version.load(Ordering::Relaxed) >= 1);
    std::thread::sleep(Duration::from_secs(1));
    let v0 = engine.view().song_version;
    let n0 = engine.live.lock().unwrap().log.entries.len();
    assert_eq!(n0, 0, "a new song folder has no log yet");

    // the batch, from a shell, as the agent runs it
    let t_cmd = Instant::now();
    let mut child = std::process::Command::new(settings.python())
        .arg(code.join("tools/music/daw/daw.py"))
        .args(["--who", "claude", "riddim_01", "-"])
        .env("MUSIC_SETTINGS", &sfile)
        .current_dir(&code)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    {
        use std::io::Write;
        child.stdin.take().unwrap().write_all(BATCH.as_bytes()).unwrap();
    }
    // watch while it runs: first log line, first stripes
    let (mut t_first_line, mut t_stripes) = (None, None);
    let mut updates_during = 0;
    let mut last_v = v0;
    let out = loop {
        let v = engine.view().song_version;
        if v != last_v {
            updates_during += 1;
            last_v = v;
        }
        {
            let l = engine.live.lock().unwrap();
            if t_first_line.is_none() && !l.log.entries.is_empty() {
                t_first_line = Some(t_cmd.elapsed().as_secs_f64());
            }
            if t_stripes.is_none() && l.log.waiting_count() > 0 {
                t_stripes = Some(t_cmd.elapsed().as_secs_f64());
            }
        }
        if let Some(_st) = child.try_wait().unwrap() {
            break child.wait_with_output().unwrap();
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let t_batch_end = Instant::now();
    let batch_s = t_cmd.elapsed().as_secs_f64();
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    println!("daw.py batch: {} lines in {batch_s:.2} s; last: {}", BATCH.lines().count(), stdout.lines().last().unwrap_or(""));
    assert!(!out.status.success(), "the last line fails on purpose");

    // the log: every line, who and result
    wait("all 13 log lines (the read-only `track hat` does not show)", 10, || engine.live.lock().unwrap().log.entries.len() >= 13);
    let t_all_lines = t_batch_end.elapsed().as_secs_f64();
    wait("the stripes", 10, || engine.live.lock().unwrap().log.waiting_count() > 0);
    let t_stripes_after_end = t_batch_end.elapsed().as_secs_f64();
    std::thread::sleep(Duration::from_millis(300)); // anything late would show now
    let (entries, marks, per_line, live_v) = {
        let l = engine.live.lock().unwrap();
        let e: Vec<Value> = l.log.entries.iter().map(|e| json!([e.who, e.result.split(':').next().unwrap(), e.command, e.changed])).collect();
        let per: Vec<Value> = l.log.entries.iter().map(|e| l.log.entry_json(e.n, &l.doc)).collect();
        (e, l.log.marks_json(&l.doc), per, l.song_version)
    };
    let v1 = engine.view().song_version;
    if v1 != v0 + 1 {
        for (t, e) in engine.view().events {
            println!("  {t:7.2} s  {e}");
        }
    }
    assert_eq!(v1, v0 + 1, "the batch is one song update");
    assert_eq!(live_v, v1);
    let lines: Vec<&str> = BATCH.lines().filter(|l| *l != "track hat").collect();
    assert_eq!(entries.len(), lines.len());
    for (i, (e, l)) in entries.iter().zip(&lines).enumerate() {
        assert_eq!(e[0], "claude", "line {i}");
        assert_eq!(e[2], *l, "line {i}");
        let (result, changed) = match *l {
            "track set nosuch vol=-3" => ("error", false),
            _ => ("ok", true),
        };
        assert_eq!((e[1].as_str().unwrap(), e[3].as_bool().unwrap()), (result, changed), "line {i}: {l}");
    }
    // stripes: exactly the hat clips; outlines: hat and zap, no clip (none was added or changed)
    let after = SongDoc::parse(&std::fs::read_to_string(&song_path).unwrap()).unwrap();
    let hat_after: Vec<usize> = after.clips.iter().enumerate().filter(|(_, (_, c))| c["track"].as_str() == Some("hat")).map(|(i, _)| i).collect();
    assert_eq!(marks["striped"], json!(hat_after), "only the hat clips wait for audio");
    assert_eq!(marks["tracks"], json!({"hat": "claude", "zap": "claude"}));
    assert_eq!(marks["clips"], json!([]));
    assert_eq!(marks["sections"], json!({}));
    // each line's own change (split by the history, one command at a time)
    assert_eq!(per_line[0], json!({"tracks": ["hat"], "sections": [], "clips": [], "removed": []}));
    assert_eq!(per_line[9]["tracks"], json!(["zap"]));
    assert_eq!(per_line[10]["tracks"], json!(["zap"]));
    assert_eq!(per_line[10]["removed"].as_array().unwrap().len(), 1, "the zap clip in bar 34");
    let a = per_line[10]["removed"][0]["a"].as_f64().unwrap();
    assert!((34.0..35.0).contains(&a), "in bar 34: {a}");
    assert_eq!(per_line[11]["tracks"], json!(["hat"]));
    assert_eq!(per_line[12], json!(null), "the failed line changed nothing");

    // the stripes go when the player plays audio rendered from the new version
    wait("the switch", 300, || engine.shared.set_version.load(Ordering::Relaxed) >= v1);
    let t_switch = t_batch_end.elapsed().as_secs_f64();
    wait("the stripes to go", 2, || engine.live.lock().unwrap().log.waiting_count() == 0);
    let t_clear = t_batch_end.elapsed().as_secs_f64();
    let marks = {
        let l = engine.live.lock().unwrap();
        l.log.marks_json(&l.doc)
    };
    assert_eq!(marks["striped"], json!([]));
    assert_eq!(marks["tracks"], json!({"hat": "claude", "zap": "claude"}), "outlines stay");
    stop.store(true, Ordering::Relaxed);
    th.join().unwrap();
    for (t, e) in engine.view().events {
        println!("  {t:7.2} s  {e}");
    }
    println!("song updates while the batch ran: {updates_during}");
    println!("from the batch start: first log line {:.2} s, first stripes {:?}", t_first_line.unwrap_or(f64::NAN), t_stripes);
    println!(
        "from the batch end ({batch_s:.2} s): all lines {t_all_lines:.2} s, stripes {t_stripes_after_end:.2} s, switch {t_switch:.2} s, stripes gone {t_clear:.2} s"
    );
    assert_eq!(engine.view().error, "");
    drop(engine);
    let _ = std::fs::remove_dir_all(&dir);
}
