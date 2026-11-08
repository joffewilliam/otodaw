//! Pattern clips and notes in patterns, offline and live: the hits land on the right frames through
//! a tempo change, an edit of the pattern reaches every clip of it, trim and repeat play the right
//! part, notes play on their beats, and the live player equals the offline render to the frame.
//! The samples are the rig's -20 dBFS click and tone; nothing is played aloud.
//!
//! Run: cargo test --release -p music-editor-core --test live_pattern_clips

mod common;
use common::live::*;
use music_model::song::Song;

const SR: f64 = 48000.0;
const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];
/// Where the click sits in click.wav.
const CLICK: i64 = 240;

/// `bars` bars at 120 bpm, with a tempo mark if given, a click row on track `a`, a lane to draw
/// clips on, and the given extra top-level text.
fn song(bars: i64, tempo: &str, step: &str, pattern_bars: i64, steps: &str, clips: &str) -> String {
    format!(
        r#"[song]
name = "pat_clips"
bpm = 120.0
key = "C minor"
bars = {bars}
{tempo}
[samples.c]
from = "click.wav"

[samples.t]
from = "tone.wav"

[[tracks]]
name = "a"

[[tracks]]
name = "n"

[[tracks]]
name = "lane"
{clips}
[[patterns]]
name = "p"
bars = {pattern_bars}
step = "{step}"
rows = [
  {{ track = "a", sample = "c", steps = "{steps}" }},
]
"#
    )
}

fn clip(bars: [i64; 2], extra: &str) -> String {
    format!("\n[[clips]]\ntrack = \"lane\"\nbars = [{}, {}]\npattern = \"p\"\n{extra}\n", bars[0], bars[1])
}

/// The frames where the click sounds, left side.
fn clicks(x: &[f32]) -> Vec<i64> {
    x.iter().enumerate().filter(|(_, v)| v.abs() > 0.02).map(|(i, _)| i as i64).collect()
}

fn offline(rig: &mut Rig, text: &str) -> [Vec<f32>; 2] {
    render(&rig.song(text), &mut rig.editor(), false).audio
}

/// The frame a hit at song beat `b` puts its click on.
fn at_beat(s: &Song, b: f64) -> i64 {
    (s.timing().beat_time(b) * SR).round() as i64 + CLICK
}

/// Beats (from the song start) -> the expected click frames.
fn expect(s: &Song, beats: &[f64]) -> Vec<i64> {
    beats.iter().map(|b| at_beat(s, *b)).collect()
}

const TEMPO: &str = "\n[[tempo]]\nbar = 3\nbpm = 60.0\n";

#[test]
fn a_clip_lands_on_the_beats_through_a_tempo_change() {
    // two bars of a looped one-bar pattern, from bar 2: beats 4 and 6, then 8 and 10 after the change
    let text = song(4, TEMPO, "1/4", 1, "x - x -", &clip([2, 3], "loop = true"));
    let mut rig = Rig::new("pat_tempo", &text);
    let a = offline(&mut rig, &text);
    let s = rig.song(&text);
    assert_eq!(clicks(&a[0]), expect(&s, &[4.0, 6.0, 8.0, 10.0]));
}

#[test]
fn a_clip_plays_like_the_clips_pattern_place_writes() {
    let plain = {
        let mut s = Song::loads(&song(2, "", "1/8", 1, "x x@90 - x x - x@64 -", ""), None).unwrap();
        let clips = music_model::pattern::clips_at(&s.patterns[0], 1).unwrap();
        s.clips.extend(clips);
        s.dumps()
    };
    let block = song(2, "", "1/8", 1, "x x@90 - x x - x@64 -", &clip([1, 1], ""));
    let mut rig = Rig::new("pat_place", &block);
    let (a, b) = (offline(&mut rig, &block), offline(&mut rig, &plain));
    assert_eq!(a[0], b[0], "left differs");
    assert_eq!(a[1], b[1], "right differs");
    assert!(clicks(&a[0]).len() >= 4, "the hits are not there");
}

#[test]
fn an_edit_of_the_pattern_reaches_every_clip() {
    let clips = format!("{}{}", clip([1, 1], ""), clip([3, 3], ""));
    let before = song(4, "", "1/4", 1, "x - - -", &clips);
    let mut rig = Rig::new("pat_edit", &before);
    let s = rig.song(&before);
    assert_eq!(clicks(&offline(&mut rig, &before)[0]), expect(&s, &[0.0, 8.0]));
    let after = song(4, "", "1/4", 1, "- x - x", &clips);
    assert_eq!(clicks(&offline(&mut rig, &after)[0]), expect(&s, &[1.0, 3.0, 9.0, 11.0]));
}

#[test]
fn trim_and_repeat_play_the_right_part() {
    // a two-bar pattern of quarter hits at beats 0, 1, 2 ... 7 marked by which are on
    let steps = "x - x - | - x - x"; // beats 0, 2, 5, 7
    // left trim 2 beats, looped, three bars: starts on the pattern's beat 2, so hits at clip beats
    // 0, 3, 5 (pattern 2, 5, 7), then the repeat 6, 8, 11 (pattern 0, 2, 5)
    let t = song(5, "", "1/4", 2, steps, &clip([2, 4], "beat = 1.0\npattern_start = 2.0\nloop = true"));
    let mut rig = Rig::new("pat_trim", &t);
    let s = rig.song(&t);
    assert_eq!(clicks(&offline(&mut rig, &t)[0]), expect(&s, &[4.0, 7.0, 9.0, 10.0, 12.0, 15.0]));
    // the same clip without loop stops after one pass of the rest of the pattern
    let t = song(5, "", "1/4", 2, steps, &clip([2, 4], "pattern_start = 2.0"));
    assert_eq!(clicks(&offline(&mut rig, &t)[0]), expect(&s, &[4.0, 7.0, 9.0]));
    // a right trim ends the clip: beats = 3 keeps clip beats 0 and nothing at or past 3
    let t = song(5, "", "1/4", 2, steps, &clip([2, 2], "pattern_start = 2.0\nbeats = 3.0\nloop = true"));
    assert_eq!(clicks(&offline(&mut rig, &t)[0]), expect(&s, &[4.0]));
}

#[test]
fn notes_of_a_pattern_play_on_their_beats_and_every_clip_follows() {
    let notes = |text: &str| format!("notes = [\n  {{ track = \"n\", sample = \"t\", notes = \"{text}\" }},\n]\n");
    let base = |text: &str| format!("{}{}", song(4, TEMPO, "1/4", 1, "- - - -", &format!("{}{}", clip([1, 1], ""), clip([3, 3], ""))), notes(text));
    let text = base("- 1 - -");
    let mut rig = Rig::new("pat_notes", &text);
    let a = offline(&mut rig, &text);
    let s = rig.song(&text);
    // a note on beat 1 of each clip: its first sound comes within 5 ms of the beat
    let onset = |from: usize, a: &[f32]| a[from..].iter().position(|v| v.abs() > 1e-3).map(|k| (from + k) as i64);
    for (beat, from) in [(1.0, 0usize), (9.0, (s.timing().beat_time(8.5) * SR) as usize)] {
        let want = (s.timing().beat_time(beat) * SR).round() as i64;
        let got = onset(from, &a[0]).expect("no sound");
        assert!((got - want).abs() < 240, "note at beat {beat}: frame {got}, wanted {want}");
    }
    // moving the note in the pattern moves it in both clips
    let moved = base("- - 1 -");
    let b = offline(&mut rig, &moved);
    let at = |beat: f64| (s.timing().beat_time(beat) * SR).round() as usize;
    assert!(rms(&b[0][at(1.0)..at(2.0)]) < 1e-6, "the old place still sounds");
    assert!(rms(&b[0][at(9.0)..at(10.0)]) < 1e-6, "the old place in the second clip still sounds");
    assert!(rms(&b[0][at(2.0)..at(3.0)]) > 1e-3, "the new place is silent");
    assert!(rms(&b[0][at(10.0)..at(11.0)]) > 1e-3, "the new place in the second clip is silent");
}

#[test]
fn a_muted_clip_is_silent() {
    let t = song(2, "", "1/4", 1, "x - - -", &clip([1, 1], "mute = true"));
    let mut rig = Rig::new("pat_mute", &t);
    assert!(clicks(&offline(&mut rig, &t)[0]).is_empty());
}

#[test]
fn a_song_with_pattern_clips_saves_as_it_loads() {
    let t = format!(
        "{}notes = [\n  {{ track = \"n\", sample = \"t\", notes = \"1 . - 5,\", octave = 2 }},\n]\n",
        song(2, "", "1/4", 1, "x - x -", &clip([1, 2], "beat = 1.0\npattern_start = 1.5\nloop = true"))
    );
    let s = Song::loads(&t, None).unwrap();
    let out = s.dumps();
    assert_eq!(Song::loads(&out, None).unwrap().dumps(), out, "a second save changes the file");
    assert!(out.contains("pattern = \"p\"\n") && out.contains("pattern_start = 1.5") && out.contains("octave = 2"), "{out}");
    assert!(!out.contains("sample = \"\""), "a pattern clip has no sample key: {out}");
}

#[test]
fn notes_and_hits_play_live_as_offline() {
    let notes = "notes = [\n  { track = \"n\", sample = \"t\", notes = \"1 . - 5,\" },\n]\n";
    let text = format!("{}{}", song(4, TEMPO, "1/4", 1, "x - x@64 -", &clip([1, 3], "loop = true\npattern_start = 1.0")), notes);
    let mut rig = Rig::new("pat_live", &text);
    rig.ready(1);
    let after = render(&rig.song(&text), &mut rig.editor(), true).audio;
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(after[0].len() + lat, SIZES);
    let (worst, first, frames) = compare(&out, lat, &after);
    println!("pattern clip live against offline: {frames} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(frames > 2 * 48000, "only {frames} frames compared");
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
}
