//! Audio warp on the live player and the render: the markers land what they pin on the marked
//! beats, the clip keeps its beats through a tempo change and a ramp, `transpose` moves the pitch
//! and keeps the length, and the live player's output equals the offline render to the frame.
//! Levels are -20 dBFS or quieter and nothing is played aloud.
//!
//! Run: cargo test --release -p music-editor-core --test live_clip_warp

mod common;
use common::live::*;
use music_model::song::Song;

const SR: f64 = 48000.0;
const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];
/// How far the loudest part of a burst may land from where it was pinned: 5 ms.
const TOLERANCE: f64 = 240.0;

fn song(tempos: &str, clip: &str) -> String {
    format!(
        r#"[song]
name = "warp"
bpm = 120.0
key = "C minor"
bars = 6
{tempos}
[samples.b]
from = "bursts.wav"

[samples.t]
from = "tone.wav"

[samples.m]
from = "bed.wav"

[[tracks]]
name = "a"

[[clips]]
track = "a"
bars = [1, 6]
{clip}
"#
    )
}

fn rig(tag: &str, text: &str) -> Rig {
    Rig::new(tag, text)
}

fn offline(r: &mut Rig, text: &str) -> [Vec<f32>; 2] {
    render(&r.song(text), &mut r.editor(), true).audio
}

/// The frame of the loudest 5 ms near `at` (within 60 ms).
fn peak(x: &[f32], at: f64) -> f64 {
    let w = 240;
    let (a, b) = ((at as i64 - 2880).max(0) as usize, (at as usize + 2880).min(x.len() - w));
    let e = |i: usize| x[i..i + w].iter().map(|v| v * v).sum::<f32>();
    (a..b).max_by(|&i, &j| e(i).partial_cmp(&e(j)).unwrap()).unwrap() as f64
}

/// Each burst of `beats` (sample beat -> song beat) against where the song's timing puts it.
fn check_lands(x: &[f32], s: &Song, beats: &[(f64, f64)]) {
    let t = s.timing();
    let mut worst = 0f64;
    for (burst, beat) in beats {
        let want = t.beat_time(*beat) * SR;
        let got = peak(x, want + burst);
        let off = got - want - burst;
        worst = worst.max(off.abs());
        println!("beat {beat}: burst at frame {got}, wanted {}, off by {:.2} ms", want + burst, off / 48.0);
    }
    println!("worst {:.2} ms", worst / 48.0);
    assert!(worst < TOLERANCE, "a burst landed {:.2} ms from its beat", worst / 48.0);
}


/// Zero crossings per second, in a stretch of `x`.
fn hz(x: &[f32]) -> f64 {
    let (mut first, mut last, mut n) = (None, 0, 0);
    for i in 1..x.len() {
        if x[i - 1] < 0.0 && x[i] >= 0.0 {
            if first.is_none() {
                first = Some(i);
            } else {
                n += 1;
            }
            last = i;
        }
    }
    n as f64 * SR / (last - first.unwrap()) as f64
}

#[test]
fn markers_land_their_bursts_on_the_marked_beats() {
    // bursts sit at 0.05 s, 0.55 s ...: pin them to beats 1, 3, 3.5, 6
    let text = song("", "sample = \"b\"\nwarp = true\nwarp_bpm = 120.0\nwarp_markers = [[0.55, 1.0], [1.05, 3.0], [1.55, 3.5], [2.55, 6.0]]\nfade_in_ms = 0.0\n");
    let mut r = rig("warp_marks", &text);
    let y = offline(&mut r, &text);
    let s = r.song(&text);
    check_lands(&y[0], &s, &[(0.0, 1.0), (0.0, 3.0), (0.0, 3.5), (0.0, 6.0)]);
}

#[test]
fn a_synced_clip_keeps_its_beats_through_a_tempo_change() {
    let tempo = "[[tempo]]\nbar = 2\nbpm = 90.0\n";
    let text = song(tempo, "sample = \"b\"\nwarp = true\nwarp_bpm = 120.0\nstart = 0.05\n");
    let mut r = rig("warp_tempo", &text);
    let y = offline(&mut r, &text);
    let s = r.song(&text);
    assert!(!s.timing().steady());
    // start = 0.05 puts burst n on beat n
    let beats: Vec<(f64, f64)> = (0..8).map(|n| (0.0, n as f64)).collect();
    check_lands(&y[0], &s, &beats);
}

#[test]
fn a_synced_clip_keeps_its_beats_through_a_ramp() {
    let tempo = "[[tempo]]\nbar = 3\nbpm = 60.0\nramp = true\n";
    let text = song(tempo, "sample = \"b\"\nwarp = true\nwarp_bpm = 120.0\nstart = 0.05\n");
    let mut r = rig("warp_ramp", &text);
    let y = offline(&mut r, &text);
    let s = r.song(&text);
    assert!(s.timing().has_ramps());
    let beats: Vec<(f64, f64)> = (0..8).map(|n| (0.0, n as f64)).collect();
    check_lands(&y[0], &s, &beats);
}

#[test]
fn a_looped_warped_clip_repeats_on_the_beat() {
    // 4 s of sample at 240 bpm is 16 beats: looped from 0.05 s it comes round every 15.8 beats
    let text = song("", "sample = \"b\"\nloop = true\nwarp = true\nwarp_bpm = 120.0\nstart = 0.05\n");
    let mut r = rig("warp_loop", &text);
    let y = offline(&mut r, &text);
    let s = r.song(&text);
    let pass = (4.0 - 0.05) * 2.0;
    let beats: Vec<(f64, f64)> = vec![(0.0, 2.0), (0.0, 7.0), (0.0, pass), (0.0, pass + 3.0)];
    check_lands(&y[0], &s, &beats);
}

#[test]
fn transpose_moves_the_pitch_and_keeps_the_length() {
    let plain = song("", "sample = \"t\"\nbeats = 2.0\n");
    let up = song("", "sample = \"t\"\nbeats = 2.0\ntranspose = 7.25\n");
    let mut r = rig("warp_transpose", &up);
    let (a, b) = (offline(&mut r, &plain), offline(&mut r, &up));
    let (fa, fb) = (hz(&a[0][12000..36000]), hz(&b[0][12000..36000]));
    let got = 12.0 * (fb / fa).log2();
    println!("plain {fa:.2} Hz, transposed {fb:.2} Hz, {got:.3} semitones");
    assert!((got - 7.25).abs() < 0.02, "{got} semitones");
    // the same frames sound: the shift keeps the sample's length
    let (ra, rb) = (rms(&a[0][42000..47000]), rms(&b[0][42000..47000]));
    println!("end of the sample: plain {ra:e}, transposed {rb:e}");
    assert!((rb / ra - 1.0).abs() < 0.1, "level near the end moved: {ra:e} against {rb:e}");
    assert!(rms(&b[0][49000..52000]) < 1e-3, "the sample ran on past its length");
}

#[test]
fn a_warped_clip_transposes_too() {
    let text = song("", "sample = \"t\"\nwarp = true\nwarp_bpm = 60.0\nbeats = 2.0\ntranspose = 12.0\n");
    let mut r = rig("warp_up", &text);
    let y = offline(&mut r, &text);
    // the 1 s sample at 60 bpm is one beat: warped to 0.25 s at 120 bpm... it plays 1 beat long
    let f = hz(&y[0][4800..19000]);
    println!("warped and an octave up: {f:.2} Hz");
    assert!((f - 440.0).abs() < 1.5, "{f} Hz");
}

/// The live player against the offline render of `text`, to the sample.
fn nulls(tag: &str, text: &str) {
    let mut r = rig(tag, text);
    r.ready(1);
    let after = offline(&mut r, text);
    r.player.set_loop(0, 0);
    r.player.seek(0);
    r.player.play();
    let lat = r.latency();
    let out = r.run(after[0].len() + lat, SIZES);
    let (worst, first, frames) = compare(&out, lat, &after);
    println!("{tag}: {frames} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(frames > 2 * 48000, "only {frames} frames compared");
    assert!(rms(&after[0]) > 1e-4, "the render is silent");
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
}

#[test]
fn warped_clips_play_live_as_offline() {
    let ramp = "[[tempo]]
bar = 3
bpm = 90.0
ramp = true
";
    let keys = "sample = \"m\"
warp = true
warp_bpm = 120.0
";
    let marked = format!("{keys}start = 0.05
warp_markers = [[0.55, 1.5], [1.55, 4.0]]
transpose = -3.5
");
    nulls("warp_live_steady", &song("", keys));
    nulls("warp_live_marked", &song(ramp, &marked));
    nulls("warp_live_looped", &song(ramp, &format!("{keys}loop = true
")));
}

#[test]
fn a_transposed_clip_plays_live_as_offline() {
    nulls("warp_live_transposed", &song("", "sample = \"m\"
transpose = 7.25
"));
}

#[test]
fn a_song_with_no_warp_keys_writes_none() {
    let text = song("", "sample = \"t\"\n");
    let s = Song::loads(&text, None).unwrap();
    let out = s.dumps();
    for k in ["transpose =", "warp =", "warp_bpm =", "warp_markers ="] {
        assert!(!out.contains(k), "{out}");
    }
}
