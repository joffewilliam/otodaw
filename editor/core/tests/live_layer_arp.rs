//! A split layer and an arpeggiator on built-in synths, live and offline: the live player's
//! output equals the offline render to the frame, through a tempo change, and the layer and the
//! arpeggio change the sound (a song without them differs). Played 30 dB down, so test audio
//! stays at -20 dBFS or below; nothing is played aloud.
//!
//! Run: cargo test --release -p music-editor-core --test live_layer_arp

mod common;
use common::live::*;

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

fn synth(key: &str) -> String {
    let id = |n: &str| music_model::builtin::params("synth").into_iter().find(|q| q.name == n).unwrap().id;
    format!(
        "[plugins.{key}]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\nparams = [\n  {{ id = {}, name = \"A shape\", value = 0.0 }},\n  {{ id = {}, name = \"Gain\", value = -20.0 }},\n]\n\n",
        id("A shape"),
        id("Gain")
    )
}

/// 4 bars; bar 3 plays at 90 bpm. `keys` layers a bass (keys up to B3) and an arpeggiated lead
/// (C4 up) from one chord clip.
fn song(layer: bool, arp: bool) -> String {
    let arp = if arp { "arp = { mode = \"updown\", rate = \"1/8\", gate = 0.6, octaves = 2 }\n" } else { "" };
    let (tracks, clips) = if layer {
        (
            format!("[[tracks]]\nname = \"bass\"\ninstrument = \"s1\"\n\n[[tracks]]\nname = \"lead\"\ninstrument = \"s2\"\n{arp}\n[[tracks]]\nname = \"keys\"\nlayer = [{{ track = \"bass\", high = 59, db = -3.0 }}, {{ track = \"lead\", low = 60 }}]\n"),
            "track = \"keys\"",
        )
    } else {
        (format!("[[tracks]]\nname = \"bass\"\ninstrument = \"s1\"\n\n[[tracks]]\nname = \"lead\"\ninstrument = \"s2\"\n{arp}"), "track = \"lead\"")
    };
    format!(
        "[song]\nname = \"live\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 4\n\n[[tempo]]\nbar = 3\nbpm = 90.0\n\n{}{}{tracks}\n[[clips]]\n{clips}\nbars = [1, 4]\nsample = \"\"\nnotes = \"1 . . . | 3 . . . | 5 . . . | 1 . . . ; 5 . . . | 3 . . . | 1 . . . | 5 . . . ; 1' . . . | 1' . . . | 3' . . . | 1' . . .\"\noctave = 3\n",
        synth("s1"),
        synth("s2")
    )
}

fn check(tag: &str, text: &str) -> Vec<f32> {
    let mut rig = Rig::new(tag, text);
    rig.ready(1);
    let sg = rig.song(text);
    let mut ed = rig.editor();
    let r = render(&sg, &mut ed, true);
    let notes = songrender::plugins::take_notes();
    assert!(notes.is_empty(), "{tag}: {notes:?}");
    assert!(rms(&r.audio[0]) > 1e-3, "{tag}: it plays (rms {})", rms(&r.audio[0]));
    assert!(r.audio[0].iter().chain(&r.audio[1]).all(|v| v.is_finite()));
    rig.player.set_output_gain(-30.0);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak > 1e-4, "{tag}: the live player plays it");
    assert!(peak <= 0.1, "{tag}: test audio stays at -20 dBFS or below: peak {peak}");
    let g = 10f32.powf(-30.0 / 20.0);
    let want = [r.audio[0].iter().map(|v| v * g).collect::<Vec<f32>>(), r.audio[1].iter().map(|v| v * g).collect::<Vec<f32>>()];
    let (worst, first, n) = compare(&out, lat, &want);
    println!("{tag}: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}, peak {peak}");
    assert!(n > 5 * 48000);
    assert!(worst < 1e-6, "{tag}: live and offline differ by {worst:e} from frame {first:?}");
    r.audio[0].clone()
}

#[test]
fn a_split_layer_plays_live_as_offline() {
    let a = check("layer_split", &song(true, false));
    let plain = check("layer_none", &song(false, false));
    let d = a.iter().zip(&plain).fold(0f32, |m, (x, y)| m.max((x - y).abs()));
    assert!(d > 1e-3, "the layer changes the sound ({d})");
}

#[test]
fn an_arpeggiated_layer_child_plays_live_as_offline() {
    let a = check("layer_arp", &song(true, true));
    let flat = check("layer_no_arp", &song(true, false));
    let d = a.iter().zip(&flat).fold(0f32, |m, (x, y)| m.max((x - y).abs()));
    assert!(d > 1e-3, "the arpeggiator changes the sound ({d})");
}

#[test]
fn an_arpeggiated_track_without_a_layer_plays_live_as_offline() {
    let _ = check("arp_only", &song(false, true));
}
