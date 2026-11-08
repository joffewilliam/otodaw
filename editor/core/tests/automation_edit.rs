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
