//! The live player with a hosted plugin instrument (the plugin host's built-in test sine; build
//! `music-plughost` first): a value change on the playing plugin reaches the note at once and
//! doesn't launch the plugin again, so a held note goes on.
//!
//! Run: cargo test -p music-editor-core --test live_plugin

#![cfg(windows)]

mod common;
use common::live::*;
use plughost::{Format, Kind};

const SIZES: &[usize] = &[480, 17, 1024, 333, 1, 256, 960];

fn sine_entry() -> plugdev::PluginEntry {
    plugdev::PluginEntry {
        id: "vst3:internal:sine".into(),
        name: "Test sine".into(),
        vendor: "music-plughost".into(),
        version: "1".into(),
        kind: Kind::Instrument,
        category: String::new(),
        format: Format::Internal,
        path: "internal:sine".into(),
        class_id: "internal.sine".into(),
        inputs: 0,
        outputs: 2,
        aux_input: false,
    }
}

/// One held note on the test sine, its gain (parameter 0, amplitude = value) set by the song.
fn held(gain: f64) -> String {
    format!(
        r#"[song]
name = "live"
bpm = 120.0
key = "C minor"
bars = 4

[plugins.s1]
name = "Test sine"
id = "vst3:internal:sine"
format = "vst3"
params = [
  {{ id = 0, name = "Gain", value = {gain} }},
]

[[tracks]]
name = "keys"
instrument = "s1"

[[clips]]
track = "keys"
bars = [1, 3]
sample = ""
notes = "1 . . . | . . . . | . . . ."
octave = 4
"#
    )
}

#[test]
fn a_held_note_goes_on_through_a_plugin_value_change() {
    songrender::plugins::add_plugins(vec![sine_entry()]).unwrap();
    let v1 = held(0.05);
    let mut rig = Rig::new("plug_held", &v1);
    rig.ready(1);
    let st = rig.player.status();
    assert!(st.error.is_empty(), "{}", st.error);
    let dev = rig.player.instrument_device("keys").expect("the track plays on the plugin");
    rig.player.set_output_gain(-30.0);
    rig.player.set_loop(0, 0);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let mut out = vec![];
    while rig.timeline() < (2.6 * SR) as i64 {
        out.extend(rig.run(480, &[480]));
    }
    let at = out.len() / 2;
    // half the gain, as `fx keys set instrument Gain=0.025` writes it
    rig.change(&held(0.025));
    out.extend(rig.run((5.5 * SR) as usize + lat - at, SIZES));
    assert_eq!(rig.player.status().live_version, 2, "the new version plays");
    assert_eq!(rig.player.instrument_device("keys"), Some(dev), "the plugin was launched again");
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak <= 0.1, "test audio stays at -20 dBFS or below: peak {peak}");
    let left: Vec<f32> = out.iter().step_by(2).copied().collect();
    let win = (0.02 * SR) as usize;
    let level = |t: f64| {
        let a = (t * SR) as usize + lat;
        rms(&left[a..a + win])
    };
    let before = level(2.5);
    assert!(before > 1e-4, "the note sounds before the change (rms {before})");
    let mut low = f64::MAX;
    let mut t = 1.0;
    while t < 5.4 {
        low = low.min(level(t));
        t += 0.01;
    }
    let after = level(5.0);
    println!("level before {before:.6}, after {after:.6}, lowest from 1.0 s to 5.4 s {low:.6}");
    assert!(low > 0.35 * before, "the note cut or started again: lowest level {low:.6} against {before:.6} before the change");
    let ratio = after / before;
    assert!((0.4..0.6).contains(&ratio), "the value change reaches the playing note: after/before = {ratio:.3}");
}
