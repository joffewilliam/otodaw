//! A channel rack row's own swing and a step's own low-pass filter, for a pattern played by a
//! pattern clip and for one placed by `pattern place`, live and offline. Each row's hits land on
//! the frames its swing gives, a row with no swing follows the pattern, a step's filter changes
//! that hit's spectrum and no other hit's, a song with neither key renders as it did, and the live
//! player equals the offline render to the frame. The samples are the rig's -20 dBFS click and
//! noise; nothing is played aloud.
//!
//! Run: cargo test --release -p music-editor-core --test live_rack_mod

mod common;
use common::live::*;
use music_model::pattern;

const SR: f64 = 48000.0;
const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];
/// Where the click sits in click.wav.
const CLICK: i64 = 240;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Play {
    /// `pattern place`: plain audio clips, one per hit.
    Place,
    /// A pattern clip on a lane.
    Clip,
}

/// 2 bars at 120 bpm with the pattern `rows` (each `track, sample, steps, extra row keys`) on
/// plain tracks, played as `play`. Track `a` is hard left and `b` hard right, so one render tells
/// the rows apart.
fn song(play: Play, step: &str, swing: f64, rows: &[(&str, &str, &str, &str)]) -> String {
    let rows: String = rows.iter().map(|(t, s, st, x)| format!("  {{ track = \"{t}\", sample = \"{s}\", steps = \"{st}\"{x} }},\n")).collect();
    let (placed, clip) = match play {
        Play::Place => ("placed = [1]\n", ""),
        Play::Clip => ("", "\n[[clips]]\ntrack = \"lane\"\nbars = [1, 1]\npattern = \"p\"\n"),
    };
    let base = format!(
        r#"[song]
name = "rack_mod"
bpm = 120.0
key = "C minor"
bars = 2

[samples.c]
from = "click.wav"

[samples.h]
from = "hat.wav"

[[tracks]]
name = "a"
pan = -1.0

[[tracks]]
name = "b"
pan = 1.0

[[tracks]]
name = "lane"
{clip}
[[patterns]]
name = "p"
bars = 1
step = "{step}"
swing = {swing:?}
{placed}rows = [
{rows}]
"#
    );
    // the clips the pattern makes, as `pattern place` writes them
    let mut s = music_model::song::Song::loads(&base, None).unwrap();
    if play == Play::Place {
        let clips = pattern::clips_at(&s.patterns[0], 1).unwrap();
        s.clips.extend(clips);
    }
    s.dumps()
}

fn offline(rig: &mut Rig, text: &str, master: bool) -> [Vec<f32>; 2] {
    render(&rig.song(text), &mut rig.editor(), master).audio
}

/// The frames where the click sounds, one per hit.
fn clicks(x: &[f32]) -> Vec<i64> {
    x.iter().enumerate().filter(|(_, v)| v.abs() > 0.02).map(|(i, _)| i as i64).collect()
}

/// The frame of the click of step `j` of a 1/8 pattern (0.5 beat a step) with this swing.
fn click_of(j: usize, swing: f64) -> i64 {
    let beats = j as f64 * 0.5 + if j % 2 == 1 { (swing - 50.0) / 100.0 * 2.0 * 0.5 } else { 0.0 };
    (beats * 0.5 * SR).round() as i64 + CLICK
}

fn near(got: &[i64], want: &[i64], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: {got:?} against {want:?}");
    for (g, w) in got.iter().zip(want) {
        assert!((g - w).abs() <= 1, "{what}: click at {g}, expected {w} (all: {got:?})");
    }
}

const EIGHTH: &str = "x x x x x x x x";

#[test]
fn each_row_swings_by_its_own_amount_and_a_row_with_none_follows_the_pattern() {
    for play in [Play::Place, Play::Clip] {
        // the pattern swings 58; row a swings 70; row b names nothing
        let text = song(play, "1/8", 58.0, &[("a", "c", EIGHTH, ", swing = 70.0"), ("b", "c", EIGHTH, "")]);
        let mut rig = Rig::new("rack_row_swing", &text);
        let out = offline(&mut rig, &text, false);
        near(&clicks(&out[0]), &(0..8).map(|j| click_of(j, 70.0)).collect::<Vec<_>>(), &format!("{play:?}: row a at 70"));
        near(&clicks(&out[1]), &(0..8).map(|j| click_of(j, 58.0)).collect::<Vec<_>>(), &format!("{play:?}: row b follows 58"));
        // the same pattern with every row on the pattern's swing, to see the row value is what moved row a
        let plain = song(play, "1/8", 58.0, &[("a", "c", EIGHTH, ""), ("b", "c", EIGHTH, "")]);
        let base = offline(&mut rig, &plain, false);
        near(&clicks(&base[0]), &clicks(&base[1]), &format!("{play:?}: no row swing, both rows alike"));
        assert_eq!(out[1], base[1], "{play:?}: row b is unchanged by row a's swing");
        // a row at 50 is straight even when the pattern swings
        let straight = song(play, "1/8", 58.0, &[("a", "c", EIGHTH, ", swing = 50.0"), ("b", "c", EIGHTH, "")]);
        let s = offline(&mut rig, &straight, false);
        near(&clicks(&s[0]), &(0..8).map(|j| click_of(j, 50.0)).collect::<Vec<_>>(), &format!("{play:?}: row a at 50"));
    }
}

/// Power at `hz` of `x` (Goertzel), per frame.
fn power(x: &[f32], hz: f64) -> f64 {
    let w = 2.0 * std::f64::consts::PI * hz / SR;
    let c = 2.0 * w.cos();
    let (mut s1, mut s2) = (0.0f64, 0.0f64);
    for v in x {
        let s0 = *v as f64 + c * s1 - s2;
        s2 = s1;
        s1 = s0;
    }
    (s1 * s1 + s2 * s2 - c * s1 * s2) / (x.len() as f64).powi(2)
}

/// Mean power over several frequencies.
fn band(x: &[f32], hz: &[f64]) -> f64 {
    hz.iter().map(|f| power(x, *f)).sum::<f64>() / hz.len() as f64
}

const HIGH: &[f64] = &[6000.0, 7000.0, 8000.0, 9000.0, 10000.0, 11000.0];
const LOW: &[f64] = &[150.0, 200.0, 250.0, 300.0];

#[test]
fn one_steps_filter_changes_that_hit_and_no_other() {
    for play in [Play::Place, Play::Clip] {
        // hits at 0 s and 1 s of 1 s of noise bursts each; only the first has a filter
        let open = song(play, "1/4", 50.0, &[("a", "h", "x - x -", "")]);
        let shut = song(play, "1/4", 50.0, &[("a", "h", "xf400q1 - x -", "")]);
        let mut rig = Rig::new("rack_step_filter", &open);
        let (a, b) = (offline(&mut rig, &open, false), offline(&mut rig, &shut, false));
        let n = SR as usize;
        let (a1, b1) = (&a[0][..n], &b[0][..n]);
        let (hi_open, hi_shut) = (band(a1, HIGH), band(b1, HIGH));
        let (lo_open, lo_shut) = (band(a1, LOW), band(b1, LOW));
        println!("{play:?}: first hit high band {hi_open:e} -> {hi_shut:e}, low band {lo_open:e} -> {lo_shut:e}");
        assert!(hi_open > 1e-12, "{play:?}: the open hit has no high band to lose");
        assert!(hi_shut < hi_open * 0.01, "{play:?}: a low-pass at 400 Hz keeps the high band: {hi_shut:e} of {hi_open:e}");
        assert!(lo_shut > lo_open * 0.3 && lo_shut < lo_open * 3.0, "{play:?}: the low band should stay: {lo_shut:e} of {lo_open:e}");
        // the second hit is the same samples with and without the first hit's filter
        assert_eq!(a[0][n..2 * n], b[0][n..2 * n], "{play:?}: the second hit changed");
        assert_eq!(a[1], b[1], "{play:?}: the other side changed");
        // a cutoff in the middle keeps what is below it and drops what is above
        let mid = song(play, "1/4", 50.0, &[("a", "h", "xf3000q0.7 - x -", "")]);
        let m = offline(&mut rig, &mid, false);
        let m1 = &m[0][..n];
        let (g_lo, g_hi) = (band(m1, &[500.0, 800.0, 1200.0]) / band(a1, &[500.0, 800.0, 1200.0]), band(m1, HIGH) / hi_open);
        println!("{play:?}: cutoff 3000 Hz: gain below {g_lo:.3}, above {g_hi:.5}");
        assert!(g_lo > 0.8 && g_lo < 1.25, "{play:?}: below the cutoff the level should hold: {g_lo}");
        assert!(g_hi < 0.05, "{play:?}: above the cutoff the level should fall: {g_hi}");
        // more resonance puts a peak at the cutoff
        let hot = song(play, "1/4", 50.0, &[("a", "h", "xf3000q12 - x -", "")]);
        let r = offline(&mut rig, &hot, false);
        let peak = band(&r[0][..n], &[2900.0, 3000.0, 3100.0]) / band(m1, &[2900.0, 3000.0, 3100.0]);
        println!("{play:?}: q 12 against q 0.7 at the cutoff: x{peak:.1}");
        assert!(peak > 4.0, "{play:?}: resonance should lift the cutoff: x{peak}");
    }
}

#[test]
fn filters_and_row_swings_play_live_as_offline() {
    for play in [Play::Place, Play::Clip] {
        let text = song(play, "1/8", 54.0, &[("a", "h", "xf600q3 x x@64f2500 x - x xf900 x", ", swing = 68.0"), ("b", "c", EIGHTH, "")]);
        let mut rig = Rig::new("rack_mod_live", &text);
        rig.ready(1);
        let after = offline(&mut rig, &text, true);
        rig.player.set_loop(0, 0);
        rig.player.seek(0);
        rig.player.play();
        let lat = rig.latency();
        let out = rig.run(after[0].len() + lat, SIZES);
        let (worst, first, frames) = compare(&out, lat, &after);
        println!("{play:?}: filters and row swing live against offline: {frames} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
        assert!(frames > 2 * 48000, "only {frames} frames compared");
        assert_eq!(worst, 0.0, "{play:?}: live and offline differ from frame {first:?}");
    }
}

#[test]
fn a_song_with_neither_key_saves_as_it_loads() {
    for play in [Play::Place, Play::Clip] {
        let text = song(play, "1/8", 58.0, &[("a", "h", "x - x@64 xp-30t5 x - x -", ""), ("b", "c", EIGHTH, "")]);
        assert!(!text.contains("filter_") && !text.contains(", swing ="), "{text}");
        let again = music_model::song::Song::loads(&text, None).unwrap().dumps();
        assert_eq!(again, text, "{play:?}: the song does not save as it loads");
    }
}

#[test]
fn a_pattern_clip_and_pattern_place_play_the_same() {
    let rows = [("a", "h", "xf700q2 x x@64f4000 x - x xf900 x", ", swing = 66.0"), ("b", "c", EIGHTH, "")];
    let (p, c) = (song(Play::Place, "1/8", 54.0, &rows), song(Play::Clip, "1/8", 54.0, &rows));
    let mut rig = Rig::new("rack_mod_same", &p);
    let (a, b) = (offline(&mut rig, &p, true), offline(&mut rig, &c, true));
    assert_eq!(a[0], b[0]);
    assert_eq!(a[1], b[1]);
}

/// FNV-1a over the bits of both sides.
fn fnv(x: &[Vec<f32>; 2]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for side in x {
        for v in side {
            for b in v.to_bits().to_le_bytes() {
                h = (h ^ b as u64).wrapping_mul(0x100000001b3);
            }
        }
    }
    h
}

/// The hash of the render of a pattern song that uses neither new key, taken with the code before
/// these keys existed (the same test, run on the commit this work started from). It must not move.
/// Taken again when the master changed on purpose (the limiter holds its gain 20 ms before the
/// release, the bus clipper runs at 8x); it was 0x1a52db452e849071.
const BEFORE: [(Play, u64); 2] = [(Play::Place, 0xd1369f2a14198f00), (Play::Clip, 0xd1369f2a14198f00)];

#[test]
fn a_song_with_neither_key_renders_byte_for_byte_as_before() {
    for (play, want) in BEFORE {
        let text = song(play, "1/8", 58.0, &[("a", "h", "x - x@64 xp-30t5 x - x -", ""), ("b", "c", EIGHTH, "")]);
        let mut rig = Rig::new("rack_mod_before", &text);
        let got = fnv(&offline(&mut rig, &text, true));
        println!("render hash {play:?}: {got:#018x}");
        assert_eq!(got, want, "{play:?}: the render of a song with neither key moved");
    }
}
