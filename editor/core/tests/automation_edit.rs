//! An automation lane edited by hand: the playlist sends one `automate` line (the agent's command)
//! with the lane's new points; the song file changes, the live player switches to it on the next
//! bar and plays what the offline render of the new song plays, and the level drops at the bar
//! the point moved to. Test audio is a quiet tone (about -27 dBFS before the lane, quieter after).
//!
//! Run: cargo test -p music-editor-core --test automation_edit

mod common;
use common::live::*;
use music_model::commands::{tokenize, Env, Session};
use music_model::seams::Backends;
use music_model::settings::{Settings, MCP_PORT};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

/// 8 bars at 120 bpm (2 s a bar): the lead tone looping on its own track, its volume lane flat at
/// -20 dB.
fn text() -> String {
    r#"[song]
name = "live"
bpm = 120.0
key = "C minor"
bars = 8

[samples.l]
from = "lead.wav"

[[tracks]]
name = "lead"

[[clips]]
track = "lead"
bars = [1, 8]
sample = "l"
loop = true

[[automation]]
track = "lead"
param = "volume_db"
points = [[1.0, -20.0], [9.0, -20.0]]
"#
    .to_string()
}

/// Run one command line on the song file through the model's command layer, as `edit` does.
fn run(rig: &Rig, line: &str) -> Vec<String> {
    let st = Settings {
        tools: rig.dir.join("tools"),
        projects: rig.dir.join("projects"),
        sample_folders: vec![],
        instrument_folders: vec![],
        plugin_folders: vec![],
        song_folders: vec![rig.dir.clone()],
        reports: rig.dir.join("reports"),
        mcp_port: MCP_PORT,
        file: None,
        code: repo(),
    };
    let mut s = Session::new(&rig.path, Some("user"), Rc::new(Env::new(st)), Rc::new(RefCell::new(Backends::none()))).unwrap();
    s.run(&tokenize(line).unwrap()).unwrap_or_else(|e| panic!("'{line}' failed: {e}"))
}

/// RMS in dB of bar `bar` (1-based) of planar audio.
fn bar_db(x: &[Vec<f32>; 2], bar: usize) -> f64 {
    let n = (2.0 * SR) as usize;
    let a = (bar - 1) * n;
    let mut s = 0f64;
    for ch in x {
        for v in &ch[a..a + n] {
            s += (*v as f64).powi(2);
        }
    }
    10.0 * (s / (2 * n) as f64).max(1e-24).log10()
}

#[test]
fn an_edited_volume_lane_plays_live_and_renders_from_its_bar() {
    let v1 = text();
    let mut rig = Rig::new("auto_edit", &v1);
    rig.ready(1);
    let (gain, ceiling, _) = rig.player.master_settings();
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    // play into bar 2, then drag the lane down from bar 5 on: the playlist's line
    let mut out = vec![];
    while rig.timeline() < (2.6 * SR) as i64 {
        out.extend(rig.run(480, &[480]));
    }
    let said = run(&rig, "automate lead volume 1:-20 4.99:-20 5:-50 9:-50");
    assert_eq!(said, ["automated lead volume_db: 1:-20, 4.99:-20, 5:-50, 9:-50"]);
    let v2 = std::fs::read_to_string(&rig.path).unwrap();
    assert!(v2.contains("points = [[1.0, -20.0], [4.99, -20.0], [5.0, -50.0], [9.0, -50.0]]"), "{v2}");
    rig.change(&v2);
    out.extend(rig.run(480, &[480]));
    let pending = rig.player.eng.pending_at.load(Ordering::Relaxed);
    assert_eq!(pending, (4.0 * SR) as i64, "the edit plays from the next bar (bar 3)");

    // offline: the same up to bar 4, 30 dB down from bar 5
    let mut ed = rig.editor();
    let r1 = render(&rig.song(&v1), &mut ed, false);
    let r2 = render(&rig.song(&v2), &mut ed, false);
    for bar in 1..=4 {
        let (a, b) = (bar_db(&r1.premaster, bar), bar_db(&r2.premaster, bar));
        println!("bar {bar}: {a:.2} dB before, {b:.2} dB after");
        assert!((a - b).abs() < 0.05, "bar {bar} changed: {a:.2} -> {b:.2} dB");
        assert!(a < -20.0, "test audio too loud: {a:.2} dB");
    }
    for bar in 5..=8 {
        let (a, b) = (bar_db(&r1.premaster, bar), bar_db(&r2.premaster, bar));
        println!("bar {bar}: {a:.2} dB before, {b:.2} dB after");
        assert!((a - b - 30.0).abs() < 0.5, "bar {bar} should be 30 dB down: {a:.2} -> {b:.2} dB");
    }

    // live: after the switch the output is the new song's render
    let total = r2.premaster[0].len() + lat;
    out.extend(rig.run(total - out.len() / 2, &[480, 17, 1024, 333]));
    let want = master_fixed(&r2.premaster, gain, ceiling);
    let (worst, first, n) = compare(&out, lat, &want);
    println!("live vs offline: {n} frames, largest difference {worst:e}, first at {first:?}");
    assert_eq!(worst, 0.0, "live differs from the new render from frame {first:?}");
}

/// A curved segment and a hold, drawn by hand while the song plays: the live player plays the
/// offline render of the new song sample for sample, and the render follows the shapes (a slow
/// start keeps bar 4 louder than a straight line would; a hold keeps bar 6 at -50 dB).
#[test]
fn a_curved_lane_plays_live_as_the_offline_render() {
    let v1 = text();
    let mut rig = Rig::new("auto_curve", &v1);
    rig.ready(1);
    let (gain, ceiling, _) = rig.player.master_settings();
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let mut out = vec![];
    while rig.timeline() < (2.6 * SR) as i64 {
        out.extend(rig.run(480, &[480]));
    }
    let said = run(&rig, "automate lead volume 1:-20 4:-20~0.6 6:-50~hold 7:-30 9:-30");
    assert_eq!(said, ["automated lead volume_db: 1:-20, 4:-20~0.6, 6:-50~hold, 7:-30, 9:-30"]);
    let v2 = std::fs::read_to_string(&rig.path).unwrap();
    assert!(v2.contains("points = [[1.0, -20.0], [4.0, -20.0, 0.6], [6.0, -50.0, \"hold\"], [7.0, -30.0], [9.0, -30.0]]"), "{v2}");
    rig.change(&v2);
    out.extend(rig.run(480, &[480]));

    // offline: the shapes against the same points joined by straight lines
    let straight = v2.replace("[4.0, -20.0, 0.6]", "[4.0, -20.0]").replace("[6.0, -50.0, \"hold\"]", "[6.0, -50.0]");
    let mut ed = rig.editor();
    let r1 = render(&rig.song(&v1), &mut ed, false);
    let r2 = render(&rig.song(&v2), &mut ed, false);
    let r3 = render(&rig.song(&straight), &mut ed, false);
    for bar in 1..=8 {
        println!("bar {bar}: flat {:.2}, curved {:.2}, straight {:.2} dB", bar_db(&r1.premaster, bar), bar_db(&r2.premaster, bar), bar_db(&r3.premaster, bar));
    }
    for bar in 1..=3 {
        assert!((bar_db(&r1.premaster, bar) - bar_db(&r2.premaster, bar)).abs() < 0.05, "bar {bar} changed");
    }
    assert!(bar_db(&r2.premaster, 4) > bar_db(&r3.premaster, 4) + 2.0, "a slow start keeps bar 4 near -20 dB");
    assert!((bar_db(&r1.premaster, 6) - bar_db(&r2.premaster, 6) - 30.0).abs() < 0.5, "the hold keeps bar 6 at -50 dB");
    assert!(bar_db(&r2.premaster, 6) < bar_db(&r3.premaster, 6) - 5.0, "a straight line would rise in bar 6");
    assert!((bar_db(&r1.premaster, 7) - bar_db(&r2.premaster, 7) - 10.0).abs() < 0.5, "after the hold the lane jumps to -30 dB");

    // live: after the switch the output is the new song's render
    let total = r2.premaster[0].len() + lat;
    out.extend(rig.run(total - out.len() / 2, &[480, 17, 1024, 333]));
    let want = master_fixed(&r2.premaster, gain, ceiling);
    let (worst, first, n) = compare(&out, lat, &want);
    println!("live vs offline: {n} frames, largest difference {worst:e}, first at {first:?}");
    assert_eq!(worst, 0.0, "live differs from the new render from frame {first:?}");
}

/// RMS in dB of frames a..b of planar audio.
fn span_db(x: &[Vec<f32>; 2], a: usize, b: usize) -> f64 {
    let mut s = 0f64;
    for ch in x {
        for v in &ch[a..b] {
            s += (*v as f64).powi(2);
        }
    }
    10.0 * (s / (2 * (b - a)) as f64).max(1e-24).log10()
}

/// An LFO lane: the live player plays the offline render of the song sample for sample, and the
/// render follows the wave (a square a bar long: -20 dB for the first half of each bar, -50 dB for
/// the second). The lane changes bar 1 on, so the player opens the new song before it plays.
#[test]
fn an_lfo_lane_plays_live_as_the_offline_render() {
    let v1 = text();
    let mut rig = Rig::new("auto_lfo", &v1);
    rig.ready(1);
    let said = run(&rig, "automate lead volume lfo square 1 depth=15dB center=-35");
    assert_eq!(said, ["automated lead volume_db: lfo square 1 depth=15 center=-35"]);
    let v2 = std::fs::read_to_string(&rig.path).unwrap();
    assert!(v2.contains("lfo = { shape = \"square\", rate = \"1\", depth = 15.0, center = -35.0 }"), "{v2}");
    rig.change(&v2);
    rig.ready(2);
    let (gain, ceiling, _) = rig.player.master_settings();
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let mut out = rig.run(480, &[480]);

    let mut ed = rig.editor();
    let r1 = render(&rig.song(&v1), &mut ed, false);
    let r2 = render(&rig.song(&v2), &mut ed, false);
    let bar = (2.0 * SR) as usize;
    for b in 0..8 {
        let flat = span_db(&r1.premaster, b * bar + bar / 10, b * bar + bar * 4 / 10);
        let hi = span_db(&r2.premaster, b * bar + bar / 10, b * bar + bar * 4 / 10);
        let lo = span_db(&r2.premaster, b * bar + bar * 6 / 10, b * bar + bar * 9 / 10);
        println!("bar {}: flat {flat:.2}, first half {hi:.2}, second half {lo:.2} dB", b + 1);
        assert!((flat - hi).abs() < 0.05, "bar {}: the first half is at -20 dB", b + 1);
        assert!((hi - lo - 30.0).abs() < 0.5, "bar {}: the second half is 30 dB down", b + 1);
    }

    let total = r2.premaster[0].len() + lat;
    out.extend(rig.run(total - out.len() / 2, &[480, 17, 1024, 333]));
    let want = master_fixed(&r2.premaster, gain, ceiling);
    let (worst, first, n) = compare(&out, lat, &want);
    println!("live vs offline: {n} frames, largest difference {worst:e}, first at {first:?}");
    assert_eq!(worst, 0.0, "live differs from the new render from frame {first:?}");
}

/// A smooth LFO lane (a random value each half bar, half a cosine between them): the live player
/// plays the offline render sample for sample, and the level glides (no step between two
/// neighbouring short windows inside a cycle).
#[test]
fn a_smooth_lfo_lane_plays_live_as_the_offline_render() {
    let v1 = text();
    let mut rig = Rig::new("auto_lfo_smooth", &v1);
    rig.ready(1);
    let said = run(&rig, "automate lead volume lfo smooth 1/2 depth=15dB center=-35 seed=4");
    assert_eq!(said, ["automated lead volume_db: lfo smooth 1/2 depth=15 center=-35 seed=4"]);
    let v2 = std::fs::read_to_string(&rig.path).unwrap();
    assert!(v2.contains("lfo = { shape = \"smooth\", rate = \"1/2\", depth = 15.0, center = -35.0, seed = 4 }"), "{v2}");
    rig.change(&v2);
    rig.ready(2);
    let (gain, ceiling, _) = rig.player.master_settings();
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let mut out = rig.run(480, &[480]);

    let mut ed = rig.editor();
    let r2 = render(&rig.song(&v2), &mut ed, false);
    let half = SR as usize; // half a bar at 2 s a bar
    let w = half / 20;
    for c in 0..4 {
        let a = span_db(&r2.premaster, c * half + 4 * w, c * half + 5 * w);
        let b = span_db(&r2.premaster, c * half + 5 * w, c * half + 6 * w);
        println!("half bar {}: {a:.2} then {b:.2} dB", c + 1);
        assert!((a - b).abs() < 2.0, "half bar {}: the level glides", c + 1);
    }

    let total = r2.premaster[0].len() + lat;
    out.extend(rig.run(total - out.len() / 2, &[480, 17, 1024, 333]));
    let want = master_fixed(&r2.premaster, gain, ceiling);
    let (worst, first, n) = compare(&out, lat, &want);
    println!("live vs offline: {n} frames, largest difference {worst:e}, first at {first:?}");
    assert_eq!(worst, 0.0, "live differs from the new render from frame {first:?}");
}

/// A recorded fader pass (the moves a held fader sends at 60 a second, bars 5 to 6: down from
/// -20 dB to -50 dB, held, then let go) goes into the song as one thinned `automate` line; the
/// live player plays the offline render of the new song sample for sample, and bar 7 is back at
/// the lane's old -20 dB.
#[test]
fn a_recorded_pass_plays_live_as_the_offline_render() {
    use editor_core::autorec::{Lane, Recorder};
    let v1 = text();
    let mut rig = Rig::new("auto_rec", &v1);
    rig.ready(1);
    let (gain, ceiling, _) = rig.player.master_settings();
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let mut out = vec![];
    while rig.timeline() < (2.6 * SR) as i64 {
        out.extend(rig.run(480, &[480]));
    }
    let song = rig.song(&v1);
    let lane = Lane { track: "lead".into(), param: "volume".into(), fx: None };
    let mut rec = Recorder::new();
    rec.touch(lane.clone(), 5.0, -20.0, 0.33);
    let moves = 120; // two seconds at 60 a second: one bar
    for i in 1..=moves {
        let x = i as f64 / moves as f64;
        let db = if x < 0.5 { -20.0 - 60.0 * x } else { -50.0 };
        rec.moved(&lane, 5.0 + x, db);
    }
    let line = rec.release(&lane, &song, 6.0).unwrap().unwrap();
    assert_eq!(line, "automate lead volume 1:-20 5:-20 5.5:-50 6:-50 6:-20 9:-20", "a held move is a few points");
    let said = run(&rig, &line);
    assert_eq!(said, ["automated lead volume_db: 1:-20, 5:-20, 5.5:-50, 6:-50, 6:-20, 9:-20"]);
    let v2 = std::fs::read_to_string(&rig.path).unwrap();
    rig.change(&v2);
    out.extend(rig.run(480, &[480]));

    let mut ed = rig.editor();
    let r1 = render(&rig.song(&v1), &mut ed, false);
    let r2 = render(&rig.song(&v2), &mut ed, false);
    for bar in [1, 2, 3, 4, 7, 8] {
        assert!((bar_db(&r1.premaster, bar) - bar_db(&r2.premaster, bar)).abs() < 0.05, "bar {bar} keeps the old lane");
    }
    let half = (SR as usize) * 2 / 2;
    let bar5 = 4 * (2.0 * SR) as usize;
    let held = span_db(&r2.premaster, bar5 + half + half / 10, bar5 + 2 * half - half / 10);
    assert!((bar_db(&r1.premaster, 5) - held - 30.0).abs() < 0.5, "the held half bar is at -50 dB: {held:.2}");

    let total = r2.premaster[0].len() + lat;
    out.extend(rig.run(total - out.len() / 2, &[480, 17, 1024, 333]));
    let want = master_fixed(&r2.premaster, gain, ceiling);
    let (worst, first, n) = compare(&out, lat, &want);
    println!("live vs offline: {n} frames, largest difference {worst:e}, first at {first:?}");
    assert_eq!(worst, 0.0, "live differs from the new render from frame {first:?}");
}

/// An automation clip drawn while the song plays: inside its bars it plays instead of the lane, and
/// the live player plays the offline render of the new song sample for sample.
#[test]
fn an_automation_clip_plays_live_as_the_offline_render() {
    let v1 = text();
    let mut rig = Rig::new("auto_clip", &v1);
    rig.ready(1);
    let (gain, ceiling, _) = rig.player.master_settings();
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let mut out = vec![];
    while rig.timeline() < (2.6 * SR) as i64 {
        out.extend(rig.run(480, &[480]));
    }
    let said = run(&rig, "automate clip new lead volume 5 7 5:-50 7:-50");
    assert_eq!(said, ["automation clip on lead volume_db: bars 5 to 7"]);
    let v2 = std::fs::read_to_string(&rig.path).unwrap();
    assert!(v2.contains("[[automation_clips]]"), "{v2}");
    rig.change(&v2);
    out.extend(rig.run(480, &[480]));

    let mut ed = rig.editor();
    let r1 = render(&rig.song(&v1), &mut ed, false);
    let r2 = render(&rig.song(&v2), &mut ed, false);
    for bar in 1..=4 {
        assert!((bar_db(&r1.premaster, bar) - bar_db(&r2.premaster, bar)).abs() < 0.05, "bar {bar} changed");
    }
    for bar in 5..=6 {
        let (a, b) = (bar_db(&r1.premaster, bar), bar_db(&r2.premaster, bar));
        assert!((a - b - 30.0).abs() < 0.5, "bar {bar} should be 30 dB down: {a:.2} -> {b:.2} dB");
    }
    for bar in 7..=8 {
        assert!((bar_db(&r1.premaster, bar) - bar_db(&r2.premaster, bar)).abs() < 0.05, "bar {bar}: the lane plays after the clip");
    }

    let total = r2.premaster[0].len() + lat;
    out.extend(rig.run(total - out.len() / 2, &[480, 17, 1024, 333]));
    let want = master_fixed(&r2.premaster, gain, ceiling);
    let (worst, first, n) = compare(&out, lat, &want);
    println!("live vs offline: {n} frames, largest difference {worst:e}, first at {first:?}");
    assert_eq!(worst, 0.0, "live differs from the new render from frame {first:?}");
}

/// A clip moved and stretched by hand, and a song where clips are the only automation: the live
/// player plays the offline render, and the render follows the moved clip.
#[test]
fn a_moved_clip_with_no_lane_plays_live_as_the_offline_render() {
    let v1 = text().replace("[[automation]]\ntrack = \"lead\"\nparam = \"volume_db\"\npoints = [[1.0, -20.0], [9.0, -20.0]]\n", "") + "\n[[automation_clips]]\ntrack = \"lead\"\nparam = \"volume_db\"\nstart = 3.0\nlen = 1.0\npoints = [[0.0, -20.0], [1.0, -14.0]]\n";
    let mut rig = Rig::new("auto_clip_move", &v1);
    rig.ready(1);
    let said = run(&rig, "automate clip stretch lead volume 3 to 5");
    assert_eq!(said, ["stretched lead volume_db bars 3 to 5"]);
    let said = run(&rig, "automate clip move lead volume 3 to 5");
    assert_eq!(said, ["moved to lead volume_db: bars 5 to 7"]);
    let v2 = std::fs::read_to_string(&rig.path).unwrap();
    rig.change(&v2);
    rig.ready(2);
    let (gain, ceiling, _) = rig.player.master_settings();
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let mut ed = rig.editor();
    let r2 = render(&rig.song(&v2), &mut ed, false);
    // no lane: the first value before the clip, the last value held after it
    let (before, after) = (bar_db(&r2.premaster, 2), bar_db(&r2.premaster, 8));
    assert!((after - before - 6.0).abs() < 0.5, "bars 2 and 8 hold the clip's first and last values: {before:.2} and {after:.2} dB");
    let total = r2.premaster[0].len() + lat;
    let out = rig.run(total, &[480, 17, 1024, 333]);
    let want = master_fixed(&r2.premaster, gain, ceiling);
    let (worst, first, n) = compare(&out, lat, &want);
    println!("live vs offline: {n} frames, largest difference {worst:e}, first at {first:?}");
    assert_eq!(worst, 0.0, "live differs from the new render from frame {first:?}");
}
