//! The limit on the master gain (`engine::loudness::limit_master_gain`): a song that needs more
//! than the limit, or has nothing to bring up, plays live as it renders offline. Nothing is played
//! aloud.
//!
//! Run: cargo test --release -p music-editor-core --test live_master_gain

mod common;
use common::live::*;
use engine::loudness::MASTER_GAIN_MAX_DB;
use songrender::render::Rendered;

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

/// 4 bars at 120 bpm with the track at `volume_db` and `clip` (a `[[clips]]` body) on it, or no
/// clip when `clip` is empty.
fn song(volume_db: f64, clip: &str) -> String {
    let clips = if clip.is_empty() { String::new() } else { format!("\n[[clips]]\ntrack = \"a\"\nbars = [1, 4]\n{clip}") };
    format!(
        r#"[song]
name = "master_gain"
bpm = 120.0
key = "C minor"
bars = 4

[samples.b]
from = "bursts.wav"

[samples.t]
from = "tone.wav"

[[tracks]]
name = "a"
volume_db = {volume_db:?}
{clips}"#
    )
}

/// Play the song live from its start and compare with its offline render, to the sample.
/// -> (the offline render, the largest difference).
fn live_against_offline(tag: &str, text: &str) -> (Rendered, f32) {
    let mut rig = Rig::new(tag, text);
    rig.ready(1);
    let parsed = rig.song(text);
    let r = render(&parsed, &mut rig.editor(), true);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let (worst, first, frames) = compare(&out, lat, &r.audio);
    println!("{tag}: {frames} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(frames > 48000, "only {frames} frames compared");
    (r, worst)
}

#[test]
fn a_sparse_song_stops_at_the_limit_and_plays_live_as_offline() {
    let (r, worst) = live_against_offline("master_gain_sparse", &song(0.0, "sample = \"b\"\n"));
    let m = r.master.as_ref().unwrap();
    let p = r.master_params.unwrap();
    println!("sparse: premaster {:.1} LUFS, gain {:.2} dB, out {:.1} LUFS, {:.2} dBTP", r.premaster_lufs, p.gain_db, r.lufs, r.true_peak);
    assert_eq!(p.gain_db, MASTER_GAIN_MAX_DB, "the search left the limit");
    assert_eq!(m.gain_db, MASTER_GAIN_MAX_DB);
    assert!(m.steps <= 3, "the search took {} steps: at the limit a step more changes nothing", m.steps);
    assert!(r.true_peak <= -1.0, "true peak {}", r.true_peak);
    assert!(rms(&r.audio[0]) > 1e-4, "the render is silent");
    assert_eq!(worst, 0.0, "live and offline differ");
}

#[test]
fn a_silent_song_keeps_0_db_and_plays_live_as_offline() {
    let (r, worst) = live_against_offline("master_gain_silent", &song(0.0, ""));
    assert!(r.master_params.is_none(), "a silent song has no gain to find");
    let m = r.master.as_ref().unwrap();
    assert_eq!((m.gain_db, m.steps), (0.0, 0));
    assert!(r.audio[0].iter().chain(&r.audio[1]).all(|v| *v == 0.0), "silence came out as sound");
    assert_eq!(worst, 0.0, "live and offline differ");
}

#[test]
fn a_song_under_the_loudness_gate_keeps_0_db_and_plays_live_as_offline() {
    // -20 dBFS tone at -95 dB: about -115 dBFS, under the -70 LUFS the loudness counts from
    let (r, worst) = live_against_offline("master_gain_gated", &song(-95.0, "sample = \"t\"\nloop = true\n"));
    assert!(r.master_params.is_none(), "the song counted as having a loudness");
    assert!(rms(&r.audio[0]) > 0.0, "the sound vanished");
    assert!(rms(&r.audio[0]) < 1e-4, "the sound was raised: {:e}", rms(&r.audio[0]));
    // offline leaves it as it is and live has run it through the master's filters
    assert!(worst < 1e-8, "live and offline differ by {worst:e}");
}
