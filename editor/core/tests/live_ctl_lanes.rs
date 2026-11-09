//! Controller lanes live against offline: the same events reach a hosted plugin at the same frames
//! at any block size, and built-in instruments driven by the lanes null. Played 30 dB down, so
//! test audio stays at -20 dBFS or below. Build `music-plughost` first.
//!
//! Run: cargo test -p music-editor-core --test live_ctl_lanes

#![cfg(windows)]

mod common;
use common::live::*;
use plughost::{Format, Kind};

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

fn events_entry() -> plugdev::PluginEntry {
    plugdev::PluginEntry {
        id: "vst3:internal:events".into(),
        name: "Test events".into(),
        vendor: "music-plughost".into(),
        version: "1".into(),
        kind: Kind::Instrument,
        category: String::new(),
        format: Format::Internal,
        path: "internal:events".into(),
        class_id: "internal.events".into(),
        inputs: 0,
        outputs: 2,
        aux_input: false,
    }
}

const LANES: &str = "bend = [[0.0, 0.0], [1.0, 1.0, 0.5], [2.0, -1.0, \"hold\"], [3.0, 0.0]]\nbend_loop = true\ncontrollers = [ { lane = \"cc1\", points = [[0.0, 0.0], [1.0, 127.0, -0.5], [2.0, 30.0, \"hold\"], [3.5, 80.0]] }, { lane = \"cc74\", points = [[0.25, 10.0], [3.0, 120.0]] }, { lane = \"pressure\", points = [[0.0, 0.0], [2.0, 127.0], [4.0, 0.0]] }, { lane = \"pressure:60\", points = [[0.0, 10.0], [1.0, 90.0]] } ]\n";

fn song(inst: &str, lanes: &str) -> String {
    format!(
        r#"[song]
name = "live"
bpm = 120.0
key = "C minor"
bars = 4

[samples.l]
from = "lead.wav"

[plugins.i1]
name = "Instrument"
{inst}
[[tracks]]
name = "keys"
volume_db = -6.0
instrument = "i1"

[[clips]]
track = "keys"
bars = [1, 2]
sample = ""
notes = "1 3 5 - | 1 . 4 7"
octave = 4
{lanes}"#
    )
}

/// Render offline, play live at uneven block sizes, null the two.
fn check(tag: &str, text: &str, ceiling: f32) -> Vec<f32> {
    let mut rig = Rig::new(tag, text);
    rig.ready(1);
    assert!(rig.player.status().error.is_empty(), "{}", rig.player.status().error);
    let sg = rig.song(text);
    let mut ed = rig.editor();
    let r = render(&sg, &mut ed, true);
    let notes = songrender::plugins::take_notes();
    assert!(notes.is_empty(), "{tag}: {notes:?}");
    rig.player.set_output_gain(-30.0);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.audio[0].len() + lat, SIZES);
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak > 1e-5, "{tag}: the live player plays it");
    assert!(peak <= ceiling, "{tag}: test audio stays at -20 dBFS or below: peak {peak}");
    let g = 10f32.powf(-30.0 / 20.0);
    let want = [r.audio[0].iter().map(|v| v * g).collect::<Vec<f32>>(), r.audio[1].iter().map(|v| v * g).collect::<Vec<f32>>()];
    let (worst, first, n) = compare(&out, lat, &want);
    println!("{tag}: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}, peak {peak}");
    assert!(n > 7 * 48000, "{tag}: {n} frames compared");
    assert!(worst < 1e-6, "{tag}: live and offline differ by {worst:e} from frame {first:?}");
    r.audio[0].clone()
}

#[test]
fn a_plugin_gets_the_same_events_at_the_same_frames_live_as_offline() {
    use std::time::Duration;
    songrender::plugins::set_test_waits(Some(songrender::plugins::TestWaits { block: Duration::from_secs(5), host_start: Duration::from_secs(60) }));
    songrender::plugins::add_plugins(vec![events_entry()]).unwrap();
    let out = check("ctl_plugin", &song("id = \"vst3:internal:events\"\nformat = \"vst3\"\n", LANES), 0.1);
    let hits = out.iter().filter(|v| **v != 0.0).count();
    assert!(hits > 200, "the plugin got the ramps: {hits} events");
}

/// The sampler with the mod wheel and pressure routed: the lanes change the sound, and it nulls.
#[test]
fn the_sampler_follows_the_lanes_live_as_offline() {
    let ps = music_model::builtin::params("sampler");
    let id = |n: &str| ps.iter().find(|q| q.name == n).unwrap().id;
    let inst = format!(
        "id = \"builtin:sampler\"\nformat = \"builtin\"\nsamples = [\"l\"]\nparams = [\n  {{ id = {}, name = \"Filter\", value = 1.0 }},\n  {{ id = {}, name = \"Aftertouch to level\", value = 0.5 }},\n  {{ id = {}, name = \"Mod wheel to cutoff\", value = -48.0 }},\n  {{ id = {}, name = \"Cutoff\", value = 8000.0 }},\n]\n",
        id("Filter"),
        id("Aftertouch to level"),
        id("Mod wheel to cutoff"),
        id("Cutoff"),
    );
    let with = check("ctl_sampler", &song(&inst, LANES), 0.1);
    let without = check("ctl_sampler_dry", &song(&inst, ""), 0.1);
    let d = with.iter().zip(&without).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
    assert!(d > 1e-3, "the lanes change the sound ({d})");
}

/// The synth with the mod wheel as a mod source on its filter 1 cutoff: the lanes change the
/// sound, and it nulls.
#[test]
fn the_synth_follows_the_lanes_live_as_offline() {
    let ps = music_model::builtin::params("synth");
    let id = |n: &str| ps.iter().find(|q| q.name == n).unwrap().id;
    let inst = format!(
        "id = \"builtin:synth\"\nformat = \"builtin\"\npreset = \"Pluck\"\nparams = [\n  {{ id = {}, name = \"Gain\", value = -20.0 }},\n  {{ id = {}, name = \"Mod 1 source\", value = 7.0 }},\n  {{ id = {}, name = \"Mod 1 target\", value = 15.0 }},\n  {{ id = {}, name = \"Mod 1 amount\", value = 0.5 }},\n]\n",
        id("Gain"),
        id("Mod 1 source"),
        id("Mod 1 target"),
        id("Mod 1 amount"),
    );
    let with = check("ctl_synth", &song(&inst, LANES), 0.1);
    let without = check("ctl_synth_dry", &song(&inst, ""), 0.1);
    let d = with.iter().zip(&without).fold(0f32, |m, (a, b)| m.max((a - b).abs()));
    assert!(d > 1e-4, "the lanes change the sound ({d})");
}
