//! A channel rack pattern with per-step pan and pitch, live and offline: the live player's output
//! equals the offline render to the frame, the marks change the sound (pan moves it between the
//! sides, pitch changes its pitch), and a pattern with no marks renders as it did before. The input
//! is a steady -20 dBFS tone and nothing is played aloud.
//!
//! Run: cargo test --release -p music-editor-core --test live_rack_steps

mod common;
use common::live::*;
use music_model::pattern;

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

/// 2 bars at 120 bpm; the rack pattern `steps` on a plain track, placed at bar 1, as clips.
fn song(steps: &str) -> String {
    let base = format!(
        r#"[song]
name = "rack_steps"
bpm = 120.0
key = "C minor"
bars = 2

[samples.t]
from = "tone.wav"

[[tracks]]
name = "a"

[[patterns]]
name = "beat"
bars = 1
step = "1/4"
placed = [1]
rows = [
  {{ track = "a", sample = "t", steps = "{steps}" }},
]
"#
    );
    // the clips the pattern makes, as `pattern place` writes them
    let mut s = music_model::song::Song::loads(&base, None).unwrap();
    let clips = pattern::clips_at(&s.patterns[0], 1).unwrap();
    s.clips.extend(clips);
    s.dumps()
}

const MARKED: &str = "xp-100t12 - x@64p50t-5.5 -";
const PLAIN: &str = "x - x@64 -";

fn offline(rig: &mut Rig, text: &str) -> [Vec<f32>; 2] {
    render(&rig.song(text), &mut rig.editor(), true).audio
}

/// Sign changes in the first `n` frames of a side.
fn crossings(x: &[f32], n: usize) -> usize {
    x[..n].windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count()
}

#[test]
fn pan_and_pitch_change_the_sound() {
    let marked = song(MARKED);
    let mut rig = Rig::new("rack_marks", &marked);
    let a = offline(&mut rig, &marked);
    let b = offline(&mut rig, &song(PLAIN));
    let hit = 48000 / 2; // the first 0.5 s: step 1, pitched up an octave and panned left
    let (l, r) = (rms(&a[0][2400..hit]), rms(&a[1][2400..hit]));
    println!("first hit: left {l:e}, right {r:e}");
    assert!(l > 1e-3, "the first hit is silent");
    assert!(r < l * 1e-3, "pan -100 leaves the right side: {r:e} against {l:e}");
    // an octave up has twice the crossings of the plain hit's 220 Hz
    let (up, flat) = (crossings(&a[0], 12000), crossings(&b[0], 12000));
    println!("crossings in 0.25 s: pitched {up}, plain {flat}");
    assert!(up as f64 > flat as f64 * 1.9 && (up as f64) < flat as f64 * 2.1, "an octave up should double the pitch: {up} against {flat}");
    // the second hit (step 3) is panned half right: the left side keeps 0.5 of its level
    let at = 2 * 24000 + 2400;
    let (l2, r2) = (rms(&a[0][at..at + 12000]), rms(&a[1][at..at + 12000]));
    assert!(l2 > 1e-4 && (l2 / r2 - 0.5).abs() < 0.02, "pan 50 halves the left side: {l2:e} against {r2:e}");
}

#[test]
fn a_pattern_without_marks_has_no_pan_or_pitch_in_its_clips() {
    let text = song(PLAIN);
    assert!(!text.contains("pan =") && !text.contains("pitch ="), "{text}");
}

#[test]
fn marked_steps_play_live_as_offline() {
    let text = song(MARKED);
    let mut rig = Rig::new("rack_live", &text);
    rig.ready(1);
    let after = offline(&mut rig, &text);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(after[0].len() + lat, SIZES);
    let (worst, first, frames) = compare(&out, lat, &after);
    println!("marked steps live against offline: {frames} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(frames > 2 * 48000, "only {frames} frames compared");
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
}
