//! End-to-end check of the player with the real render worker (docs/editor.md part 2, "Swapping
//! in a changed track"). Needs the Python tools; takes about a minute, so it is ignored by default:
//!
//!     cargo test -p music-editor-core --release --test e2e -- --ignored --nocapture
//!
//! It opens a copy of riddim_01, renders it, plays from bar 31 into a buffer in real time (no
//! sound card), changes the hat volume with a daw.py command on the copy, and checks that the new
//! audio starts exactly on the next bar line that was at least 100 ms away when the files came,
//! and that everything played matches the worker's files mixed and limited offline.

use editor_core::engine::{gains_for, Engine, SR};
use editor_core::limiter::{a2db, db2a, Limiter};
use editor_core::mixer::{FileSet, Gains, Msg};
use editor_core::settings::{settings_file, Settings};
use editor_core::song::Song;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn code() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

struct Rec {
    out: Vec<f32>,
    /// (frames produced, seconds since the player started)
    wall: Vec<(u64, f64)>,
}

fn wait(what: &str, secs: u64, mut ok: impl FnMut() -> bool) {
    let t = Instant::now();
    while !ok() {
        assert!(t.elapsed().as_secs() < secs, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Voice sum the way the mixer adds it: outputs in order, times their gains.
fn voice(set: &FileSet, gains: &Gains, pos: u64) -> (f32, f32) {
    let (mut l, mut r) = (0f32, 0f32);
    for (o, g) in set.outputs.iter().zip(gains) {
        if g[0] == 0.0 && g[1] == 0.0 {
            continue;
        }
        let (a, b) = o.file.frame(pos);
        l += a * g[0];
        r += b * g[1];
    }
    (l, r)
}

#[test]
#[ignore]
fn switch_after_a_daw_command() {
    let code = code();
    // the render worker and the file mixer (playback = "python")
    let mut settings = Settings::load_from(&settings_file(), &code).unwrap();
    settings.playback = editor_core::settings::Playback::Python;
    let dir = std::env::temp_dir().join(format!("music_editor_e2e_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("songs")).unwrap();
    std::fs::create_dir_all(dir.join("outputs")).unwrap();
    let song_path = dir.join("songs").join("riddim_e2e.song.toml");
    std::fs::copy(code.join("tools/music/songs/riddim_01.song.toml"), &song_path).unwrap();

    let (engine, mut port) = Engine::start(settings.clone(), Some(dir.join("outputs"))).unwrap();
    let t_open = Instant::now();
    engine.open(&song_path);
    wait("the first render", 600, || engine.view().ready_version >= 1);
    println!("first render ready after {:.1} s", t_open.elapsed().as_secs_f64());
    let song = Song::load(&song_path).unwrap();
    let grid = song.grid(SR);
    let p0 = grid.line(30); // bar 31, the start of drop1a
    engine.send(Msg::Seek(p0));
    engine.send(Msg::Play);

    // the player: 10 ms blocks, paced to real time, into a buffer
    let rec = Arc::new(Mutex::new(Rec { out: vec![], wall: vec![] }));
    let stop = Arc::new(AtomicBool::new(false));
    let (rec2, stop2) = (rec.clone(), stop.clone());
    let th = std::thread::spawn(move || {
        let t0 = Instant::now();
        let mut done = 0u64;
        let mut buf = vec![0f32; 2 * 480];
        while !stop2.load(Ordering::Relaxed) {
            port.process(&mut buf);
            done += 480;
            {
                let mut r = rec2.lock().unwrap();
                r.out.extend_from_slice(&buf);
                r.wall.push((done, t0.elapsed().as_secs_f64()));
            }
            let due = Duration::from_secs_f64(done as f64 / SR as f64);
            let el = t0.elapsed();
            if due > el {
                std::thread::sleep(due - el);
            }
        }
        port
    });
    std::thread::sleep(Duration::from_secs(2));

    // the change: hat (inside drums, inside mixbus) from -3 dB to -12 dB
    let t_cmd = Instant::now();
    let py = settings.python();
    let out = std::process::Command::new(&py)
        .arg(code.join("tools/music/daw/daw.py"))
        .arg(&song_path)
        .args(["track", "set", "hat", "vol=-12"])
        .current_dir(&code)
        .output()
        .unwrap();
    let cmd_s = t_cmd.elapsed().as_secs_f64();
    println!("daw.py: {} ({cmd_s:.2} s)", String::from_utf8_lossy(&out.stdout).trim());
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let t_cmd_end = Instant::now();
    let played_at_cmd = engine.shared.played.load(Ordering::Relaxed);

    wait("the switch", 300, || engine.shared.switches.load(Ordering::Relaxed) >= 2);
    let t_switch_seen = t_cmd_end.elapsed().as_secs_f64();
    let sw_at = engine.shared.last_switch_at.load(Ordering::Relaxed);
    let sw_played = engine.shared.last_switch_played.load(Ordering::Relaxed);
    wait("2 s after the switch", 60, || engine.shared.played.load(Ordering::Relaxed) > sw_played + 2 * SR as u64);
    stop.store(true, Ordering::Relaxed);
    let port = th.join().unwrap();
    let lat = port.mixer.latency();
    let view = engine.view();
    for (t, e) in &view.events {
        println!("  {t:7.2} s  {e}");
    }
    let sets = engine.loaded.lock().unwrap().clone();
    assert_eq!(sets.len(), 2, "one set before the change, one after");
    let (old, new) = (sets[0].clone(), sets[1].clone());
    let song_after = Song::load(&song_path).unwrap();
    assert_eq!(song_after.track("hat").unwrap().volume_db, -12.0);
    let changed: Vec<&str> = old.outputs.iter().zip(&new.outputs).filter(|(a, b)| a.file.path != b.file.path).map(|(a, _)| a.name.as_str()).collect();
    println!("outputs with new files: {changed:?}");
    assert_eq!(changed, vec!["mixbus"], "only the mixbus output holds the hat");

    // 1. the switch is on a bar line, the first one at least 100 ms ahead of where the playhead was
    //    when the files reached the player
    let bar = (0..=grid.bars as u64).find(|&i| grid.line(i) == sw_at).expect("the switch is on a bar line");
    let from = engine.shared.scheduled_from.load(Ordering::Relaxed);
    assert_eq!(sw_at, grid.first_at_or_after(from + SR as u64 / 10), "the first bar line at least 100 ms after {from}");
    println!("files reached the player at frame {from}; the next bar line 100 ms on is {sw_at}, {:.0} ms later", (sw_at - from) as f64 * 1000.0 / SR as f64);
    let wall = rec.lock().unwrap().wall.clone();
    let wall_at = |frames: u64| wall.iter().find(|w| w.0 >= frames).map(|w| w.1).unwrap_or(f64::NAN);
    let cmd_wall = wall_at(played_at_cmd);
    let heard_wall = wall_at(sw_played + lat as u64);
    println!(
        "switch at bar {} (frame {sw_at}); heard {:.2} s after the command ended (seen by the test after {:.2} s); the command took {cmd_s:.2} s",
        bar + 1,
        heard_wall - cmd_wall,
        t_switch_seen
    );
    let loaded_t = view.events.iter().rev().find(|e| e.1.starts_with("files v2")).map(|e| e.0).unwrap();
    let asked_t = view.events.iter().find(|e| e.1.starts_with("render asked v2")).map(|e| e.0).unwrap();
    println!("song change seen to files at the player: {:.2} s", loaded_t - asked_t);

    // 2. everything played equals the worker's files, mixed and limited offline
    let gains_old = gains_for(&old, &song_after, &Default::default());
    let gains_new = gains_for(&new, &song_after, &Default::default());
    let m = db2a(old.master_db);
    assert_eq!(old.master_db, new.master_db, "the master gain stays from the first render");
    let out = rec.lock().unwrap().out.clone();
    let n = out.len() / 2 - lat;
    let xf = port.mixer.xfade();
    let mut lim = Limiter::new(SR, -1.0);
    let mut want = Vec::with_capacity(2 * (n + lat));
    let mut pre_new_vs_old = 0f32;
    // The player mixed n + lat frames; its limiter output for frame j < n depends on the input up
    // to frame j + lat (the look-ahead), so the model mixes all n + lat frames too, not silence
    // after n, and only the first n outputs are compared.
    for j in 0..n + lat {
        let (mut l, mut r) = (0f32, 0f32);
        let pos = p0 + j as u64;
        if pos < sw_at {
            let k = 1.0f32 * m;
            let (a, b) = voice(&old, &gains_old, pos);
            l += a * k;
            r += b * k;
        } else {
            let i = (pos - sw_at) as u32;
            let wn = if i >= xf { 1.0 } else { 0.0 + (1.0 - 0.0) * (i as f32 / xf as f32) };
            let (a, b) = voice(&new, &gains_new, pos);
            l += a * (wn * m);
            r += b * (wn * m);
            if i < xf {
                let wo = 1.0 + (0.0 - 1.0) * (i as f32 / xf as f32);
                let (a, b) = voice(&old, &gains_old, pos);
                l += a * (wo * m);
                r += b * (wo * m);
            } else {
                let (a, _) = voice(&old, &gains_old, pos);
                let (c, _) = voice(&new, &gains_new, pos);
                pre_new_vs_old = pre_new_vs_old.max((a - c).abs());
            }
        }
        if (j as u32) < xf {
            let t = 0.0 + (1.0 - 0.0) * (j as u32 as f32 / xf as f32);
            l *= t;
            r *= t;
        }
        let (a, b) = lim.process(l, r);
        want.push(a);
        want.push(b);
    }
    let mut worst = 0f32;
    let mut worst_at = 0usize;
    let mut peak = 0f32;
    for i in 0..2 * n {
        let d = (out[2 * lat + i] - want[2 * lat + i]).abs();
        if d > worst {
            worst = d;
            worst_at = i / 2;
        }
        peak = peak.max(out[2 * lat + i].abs());
    }
    let at = if worst > 0.0 { format!(", at frame {worst_at} of {n}, {:+} from the switch", worst_at as i64 - (sw_at - p0) as i64) } else { String::new() };
    println!(
        "played {:.1} s; largest difference from the offline mix: {worst:e} ({:.1} dB under the peak{at}); new vs old files after the switch differ by up to {pre_new_vs_old:.4}",
        n as f64 / SR as f64,
        a2db(peak) - a2db(worst.max(1e-12))
    );
    println!("master gain {:+.2} dB; limiter output true peak {:.2} dBTP", old.master_db, a2db(editor_core::limiter::true_peak(&out, 4, 12)));
    assert!(pre_new_vs_old > 1e-3, "the change must be audible in the files");
    assert!(worst < 1e-5, "the player must match the worker's files");
    drop(engine);
    let _ = std::fs::remove_dir_all(&dir);
}
