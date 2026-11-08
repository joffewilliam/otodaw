//! A frozen track, live and offline: it plays its render with the same result as the live track
//! before freezing, offline and in the live player to the frame. The effect runs while the track
//! is live and is not in the graph while it is frozen. The input is a steady -20 dBFS tone and
//! nothing is played aloud.
//!
//! Run: cargo test -p music-editor-core --test live_freeze

mod common;
use common::live::*;
use music_model::seams::SampleBuilder;

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

/// 4 bars at 120 bpm: the tone looped over bars 1 to 3 on one track with a lookahead limiter (so
/// the track has latency), and the frozen sample's table when `frozen`.
fn song(frozen: bool) -> String {
    format!(
        r#"[song]
name = "freeze"
bpm = 120.0
key = "C minor"
bars = 4

[samples.t]
from = "tone.wav"
{extra}
[[tracks]]
name = "a"
volume_db = -3.0
pan = 0.25
{frozen_key}fx = ["limiter gain=12dB ceiling=-14dB", "eq lowcut 200Hz"]

[[clips]]
track = "a"
bars = [1, 3]
sample = "t"
loop = true
"#,
        extra = if frozen { "\n[samples.a_frozen]\nfrom = \"a_frozen.wav\"\n" } else { "" },
        frozen_key = if frozen { "frozen = \"a_frozen\"\n" } else { "" },
    )
}

#[test]
fn frozen_track_plays_its_render_live_and_offline() {
    let live_text = song(false);
    let frozen_text = song(true);
    let mut rig = Rig::new("freeze_live", &live_text);
    rig.ready(1);

    // the render `track freeze` makes: the track's effects output as 32-bit float
    let mut scratch = rig.song(&live_text);
    scratch.set_sample("r", "resample", vec!["resample track a 1-4".to_string()]).unwrap();
    let mut ed = rig.editor();
    ed.write_wav32(&scratch, "r", &rig.dir.join("a_frozen.wav")).unwrap();

    // live track offline against the frozen track offline
    let before = render(&rig.song(&live_text), &mut rig.editor(), true).audio;
    let after = render(&rig.song(&frozen_text), &mut rig.editor(), true).audio;
    assert_eq!(before[0].len(), after[0].len());
    let n = before[0].len();
    assert!(n > 5 * 48000);
    let worst = (0..n).map(|i| (before[0][i] - after[0][i]).abs().max((before[1][i] - after[1][i]).abs())).fold(0f32, f32::max);
    println!("frozen offline against the live track offline: largest difference {worst:e}, level {:e}", rms(&after[0][48000..3 * 48000]));
    assert!(rms(&after[0][48000..3 * 48000]) > 1e-4, "the frozen render is silent");
    assert_eq!(worst, 0.0, "the frozen track differs from the live track");

    // the player, frozen, against the offline render, to the frame
    rig.change(&frozen_text);
    rig.ready(2);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(after[0].len() + lat, SIZES);
    let (worst, first, frames) = compare(&out, lat, &after);
    println!("frozen live against offline: {frames} frames, latency {lat}, largest difference {worst:e}, first at {first:?}");
    assert!(frames > 5 * 48000, "only {frames} frames compared");
    assert_eq!(worst, 0.0, "live and offline differ from frame {first:?}");
}

#[test]
fn a_frozen_track_runs_no_effects_or_instrument() {
    use music_model::song::Song;
    use songrender::mapping::{map_song, Ids, MapOptions};
    let text = song(true);
    let rig = Rig::new("freeze_nofx", &song(false));
    let mut scratch = rig.song(&song(false));
    scratch.set_sample("r", "resample", vec!["resample track a 1-4".to_string()]).unwrap();
    let mut ed = rig.editor();
    ed.write_wav32(&scratch, "r", &rig.dir.join("a_frozen.wav")).unwrap();
    let s: Song = rig.song(&text);
    let opts = MapOptions::default();
    let mapped = map_song(&s, &mut Ids::new(), &mut ed, &opts, &|_| false).unwrap();
    let node = mapped.spec.nodes.iter().find(|n| n.name == "a").unwrap();
    assert!(node.inserts.is_empty(), "a frozen track has no effects in the graph");
    assert!(node.instrument.is_none(), "a frozen track has no instrument in the graph");
    assert_eq!(node.clips.audio.len(), 1, "it plays its render");
}
