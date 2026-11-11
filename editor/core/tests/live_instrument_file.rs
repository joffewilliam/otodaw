//! An instrument file on a song track in the live player (docs/instrument_files.md, "How much
//! is read"): while its zones are not read yet its notes are silent and the player goes on;
//! once they are read the live output nulls against the offline render. Played 30 dB down, so
//! test audio stays at -20 dBFS or below.
//!
//! One test: it holds the background reading of every instrument in the process.
//!
//! Run: cargo test -p music-editor-core --test live_instrument_file

mod common;
use common::live::*;
use std::time::{Duration, Instant};

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

const DEF: &str = r#"name = "Live keys"
family = "keys"
kind = "pitched"
range = [36, 84]
licence = "CC0-1.0"
gain_db = -6

[envelope]
attack_ms = 2
release_ms = 80

[[zones]]
file = "soft.wav"
root = 58.5063711
keys = [36, 84]
vel = [1, 80]
loop = [9600, 38400]

[[zones]]
file = "hard_a.wav"
root = 58.5063711
keys = [36, 84]
vel = [81, 127]
rr = 1
loop = [9600, 38400]

[[zones]]
file = "hard_b.wav"
root = 58.5063711
keys = [36, 84]
vel = [81, 127]
rr = 2
loop = [9600, 38400]
"#;

/// A 240 Hz sine with a little of its octave, 200 frames a cycle (the loop is whole cycles).
fn tone(amp: f64) -> Vec<f32> {
    (0..48000).map(|i| (amp * ((std::f64::consts::TAU * i as f64 / 200.0).sin() + 0.3 * (std::f64::consts::TAU * i as f64 / 100.0).sin())) as f32).collect()
}

const SONG: &str = r#"[song]
name = "live"
bpm = 120.0
key = "C minor"
bars = 4

[plugins.i1]
name = "Live keys"
id = "builtin:inst:live_keys"
format = "builtin"
params = [
  { id = 3, name = "Cutoff", value = 4000.0 },
]

[[tracks]]
name = "keys"
volume_db = -6.0
instrument = "i1"

[[clips]]
track = "keys"
bars = [1, 2]
sample = ""
notes = "1 3 5v60 1 | 1 . 4v70 7"
octave = 3
"#;

#[test]
fn an_instrument_file_is_silent_until_its_zones_are_read_and_then_plays_as_offline() {
    let dir = std::env::temp_dir().join(format!("editor_live_instfile_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let inst = dir.join("live_keys");
    std::fs::create_dir_all(&inst).unwrap();
    std::fs::write(inst.join("instrument.toml"), DEF).unwrap();
    for (name, amp) in [("soft.wav", 0.02), ("hard_a.wav", 0.07), ("hard_b.wav", 0.05)] {
        let x = tone(amp);
        songrender::samples::write_wav(&inst.join(name), [&x, &x], 32).unwrap();
    }
    music_model::instfile::set_folders(Some(vec![dir.clone()]));
    // the background reading waits: the player opens the song and plays before any zone is there
    songrender::instfile::hold_loading(true);
    let mut rig = Rig::new("instfile", SONG);
    rig.ready(1);
    let sg = rig.song(SONG);
    let mut ed = rig.editor();
    // the offline render reads the zones its notes play itself
    let r = render(&sg, &mut ed, true);
    let bar = 96000;
    assert!(rms(&r.audio[0][..2 * bar]) > 1e-3, "the offline render plays the instrument");
    assert!(songrender::instfile::waiting() >= 3, "the notes ask for all three zones: {}", songrender::instfile::waiting());
    rig.player.set_output_gain(-30.0);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let quiet = rig.run(48000, SIZES);
    assert!(quiet.iter().all(|v| *v == 0.0), "a note whose zone isn't read yet is silent");
    assert!(rig.player.ui.playing.load(std::sync::atomic::Ordering::Relaxed), "the player goes on playing");
    rig.player.stop();
    let _ = rig.run(4800, SIZES);
    // the zones are read on the instrument's own thread, never in the audio callback
    songrender::instfile::hold_loading(false);
    let t0 = Instant::now();
    while songrender::instfile::waiting() > 0 {
        assert!(t0.elapsed() < Duration::from_secs(20), "the zones were not read: {} waiting", songrender::instfile::waiting());
        std::thread::sleep(Duration::from_millis(5));
    }
    let notes = songrender::plugins::take_notes();
    assert!(notes.is_empty(), "{notes:?}");
    // now it plays, and as the offline render does: round robin, layers, loop and filter alike
    let lat = rig.latency();
    for play in 1..=2 {
        rig.align(play);
        rig.player.seek(0);
        rig.player.play();
        let out = rig.run(r.audio[0].len() + lat, SIZES);
        rig.player.stop();
        let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(peak > 1e-4, "play {play}: the live player plays it");
        assert!(peak <= 0.1, "test audio stays at -20 dBFS or below: peak {peak}");
        let g = 10f32.powf(-30.0 / 20.0);
        let want = [r.audio[0].iter().map(|v| v * g).collect::<Vec<f32>>(), r.audio[1].iter().map(|v| v * g).collect::<Vec<f32>>()];
        let (worst, first, n) = compare(&out, lat, &want);
        println!("play {play}: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}, peak {peak}");
        assert!(n > 7 * 48000);
        assert!(worst < 1e-6, "play {play}: live and offline differ by {worst:e} from frame {first:?}");
    }
    drop(rig);
    let _ = std::fs::remove_dir_all(&dir);
}
