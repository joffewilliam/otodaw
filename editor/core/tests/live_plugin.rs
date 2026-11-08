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

/// Offer the test plugins, and let the plugins launched from now on wait for a busy machine: a
/// live block waits up to 5 s for the plugin host in place of half a block, and a host process
/// may take a minute to start. The tests run the audio side as fast as they can, maybe beside
/// other builds, and a block that missed its deadline is silent and fails the comparisons. The
/// app keeps its real-time waits (`set_test_waits` is a test-only feature).
fn add_plugins(entries: Vec<plugdev::PluginEntry>) {
    use std::time::Duration;
    songrender::plugins::set_test_waits(Some(songrender::plugins::TestWaits { block: Duration::from_secs(5), host_start: Duration::from_secs(60) }));
    songrender::plugins::add_plugins(entries).unwrap();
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
    add_plugins(vec![sine_entry()]);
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

/// The test sine on a track with `params` (the lines of its `params` list), playing `notes` over
/// bars 1 to 3 of 4.
fn sine_song(params: &str, notes: &str) -> String {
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
{params}
]

[[tracks]]
name = "keys"
instrument = "s1"

[[clips]]
track = "keys"
bars = [1, 3]
sample = ""
notes = "{notes}"
octave = 4
"#
    )
}

const GAIN: &str = "  { id = 0, name = \"Gain\", value = 0.05 },";
const PITCH: &str = "  { id = 1, name = \"Pitch\", value = 7.0 },";
const TUNE: &str = "1 3 5 . | 1 . 4 7 | 5 . . .";

/// Play the song from the start (stopped first) and compare it with the offline render of `text`
/// at the master level the player uses, 30 dB down.
fn plays_as_offline(rig: &mut Rig, text: &str, tag: &str) {
    let sg = rig.song(text);
    let mut ed = rig.editor();
    let r = render(&sg, &mut ed, true);
    let (gain, ceiling, known) = rig.player.master_settings();
    assert!(known, "{tag}: the master level is known");
    rig.player.stop();
    rig.align(4);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let out = rig.run(r.premaster[0].len() + lat, SIZES);
    rig.player.stop();
    let peak = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak > 1e-4, "{tag}: the live player plays it");
    assert!(peak <= 0.1, "{tag}: test audio stays at -20 dBFS or below: peak {peak}");
    let want = master_fixed(&r.premaster, gain, ceiling);
    let g = 10f32.powf(-30.0 / 20.0);
    let want = [want[0].iter().map(|v| v * g).collect::<Vec<f32>>(), want[1].iter().map(|v| v * g).collect::<Vec<f32>>()];
    let (worst, first, n) = compare(&out, lat, &want);
    println!("{tag}: {n} frames, latency {lat}, largest difference {worst:e}, first at {first:?}, peak {peak}");
    assert!(n > 7 * 48000, "{tag}: {n} frames compared");
    assert!(worst < 1e-6, "{tag}: live and offline differ by {worst:e} from frame {first:?}");
}

/// A value added to the song (`fx keys set instrument Pitch=7`) and taken out again: the playing
/// plugin is kept both times, and plays as the offline render of each new version, which
/// launches the plugin fresh (taken out: the plugin's own value after its load).
#[test]
fn a_plugin_value_added_or_taken_out_keeps_the_plugin_and_plays_as_offline() {
    add_plugins(vec![sine_entry()]);
    let v1 = sine_song(GAIN, TUNE);
    let mut rig = Rig::new("plug_add_remove", &v1);
    rig.ready(1);
    assert!(rig.player.status().error.is_empty(), "{}", rig.player.status().error);
    let dev = rig.player.instrument_device("keys").expect("the track plays on the plugin");
    rig.player.set_output_gain(-30.0);
    rig.player.set_loop(0, 0);
    plays_as_offline(&mut rig, &v1, "v1");
    let v2 = sine_song(&format!("{GAIN}\n{PITCH}"), TUNE);
    rig.change(&v2);
    rig.ready(2);
    assert_eq!(rig.player.instrument_device("keys"), Some(dev), "adding a value launched the plugin again");
    plays_as_offline(&mut rig, &v2, "v2 (pitch added)");
    let v3 = sine_song(GAIN, TUNE);
    rig.change(&v3);
    rig.ready(3);
    assert_eq!(rig.player.instrument_device("keys"), Some(dev), "taking a value out launched the plugin again");
    plays_as_offline(&mut rig, &v3, "v3 (pitch taken out)");
    assert!(rig.player.status().error.is_empty(), "{}", rig.player.status().error);
}

/// The clip's pitch bend reaches the hosted plugin as MIDI pitch bend: the test sine follows it
/// (bend range 2), live as offline, and the bent render differs from the plain one.
#[test]
fn a_plugin_clip_bend_reaches_the_plugin_and_plays_as_offline() {
    add_plugins(vec![sine_entry()]);
    let plain = sine_song(GAIN, TUNE);
    let bent = format!("{plain}bend = [[0.0, 0.0], [2.0, 2.0, 0.5], [4.0, -2.0, \"hold\"], [8.0, 0.0]]\n");
    let mut rig = Rig::new("plug_bend", &bent);
    rig.ready(1);
    assert!(rig.player.status().error.is_empty(), "{}", rig.player.status().error);
    rig.player.set_output_gain(-30.0);
    rig.player.set_loop(0, 0);
    plays_as_offline(&mut rig, &bent, "bend");
    let mut ed = rig.editor();
    let a = render(&rig.song(&plain), &mut ed, true);
    let b = render(&rig.song(&bent), &mut ed, true);
    let d = a.premaster[0].iter().zip(&b.premaster[0]).fold(0f32, |m, (x, y)| m.max((x - y).abs()));
    assert!(d > 1e-3, "the plugin follows the bend: largest difference {d}");
    // where the bend holds at -2 semitones (beats 4 to 8) the sine is a whole tone down: the
    // first note of bar 2 (C4) measures 2 semitones flat
    let sr = 48000usize;
    let at = (2.0 * sr as f64 + 0.15 * sr as f64) as usize;
    let m: Vec<f64> = b.premaster[0][at..at + 9600].iter().map(|v| *v as f64).collect();
    let f = songrender::analysis::pitch::yin_pitch(&m, sr as f64, 100.0, 2000.0, 0.0, 0.2, 0.1).expect("a pitch");
    let midi = 69.0 + 12.0 * (f / 440.0).log2();
    assert!((midi - (60.0 - 2.0)).abs() < 0.05, "bar 2 beat 1 (C4) bent 2 semitones down: {midi:.3}");
}

/// The plugin host dies while the song plays: the player plays on, the track is silent, the
/// status line says so, and the plugin is started again with its values. A plugin that crashes
/// three times within a minute stays silent and the status line says that.
#[test]
fn a_crashed_plugin_is_restarted_with_its_values_until_it_crashes_too_often() {
    add_plugins(vec![sine_entry()]);
    // gain 0.03, not the plugin's own 0.5: the level after a restart shows the value came back
    let gain = "  { id = 0, name = \"Gain\", value = 0.03 },";
    // its own plugin key: the live device list is process-wide and the other tests run beside it
    let v1 = sine_song(gain, "1 1 1 1 | 1 1 1 1 | 1 1 1 1").replace("s1", "c1");
    let mut rig = Rig::new("plug_crash", &v1);
    rig.ready(1);
    assert!(rig.player.status().error.is_empty(), "{}", rig.player.status().error);
    let dev = rig.player.instrument_device("keys").expect("the track plays on the plugin");
    rig.player.set_output_gain(-30.0);
    // bars 1 and 2 loop, so notes go on playing however long the restarts take
    rig.player.set_loop(0, (4.0 * SR) as u64);
    rig.player.seek(0);
    rig.player.play();
    let lat = rig.latency();
    let mut out = rig.run((1.0 * SR) as usize + lat, SIZES);
    let level = |x: &[f32]| rms(&x.iter().step_by(2).copied().collect::<Vec<f32>>());
    let before = level(&out[2 * lat..]);
    assert!(before > 1e-4, "the plugin plays before the crash (rms {before})");
    let crash = |n: u32| {
        let (h, _) = songrender::plugins::live("c1").expect("the live plugin is there");
        let h = h.lock().unwrap();
        assert!(h.is_alive(), "crash {n}: the plugin runs before it");
        h.remote().test_crash();
    };
    // play on until the status line shows `want`; returns the lines seen and the audio
    let play_until = |rig: &mut Rig, want: &str| -> (Vec<String>, Vec<f32>) {
        let t0 = std::time::Instant::now();
        let mut seen: Vec<String> = vec![];
        let mut audio = vec![];
        loop {
            // four callbacks: one control tick, then the status line is read
            audio.extend(rig.run(1024, &[256]));
            let e = rig.player.status().error;
            if !e.is_empty() && seen.last() != Some(&e) {
                seen.push(e.clone());
            }
            if e.contains(want) {
                return (seen, audio);
            }
            assert!(t0.elapsed() < std::time::Duration::from_secs(30), "no '{want}' in the status line: {seen:?}");
        }
    };
    let mut launch = songrender::plugins::live("c1").unwrap().1;
    for n in 1..=2 {
        crash(n);
        let (seen, a) = play_until(&mut rig, "was restarted");
        println!("crash {n}: {seen:?}");
        // a new launch number: the plugin's window opens the editor again
        let now = songrender::plugins::live("c1").expect("the restarted plugin is offered to its window").1;
        assert!(now > launch, "crash {n}: the restart has a new launch number");
        launch = now;
        assert!(seen.iter().any(|e| e == "track keys: plugin \"Test sine\" (vst3) crashed; restarting it"), "crash {n}: {seen:?}");
        assert!(seen.iter().any(|e| e == "track keys: plugin \"Test sine\" (vst3) crashed and was restarted"), "crash {n}: {seen:?}");
        // silent while it was down: the quietest 0.1 s after the crash
        let win = (0.1 * SR) as usize;
        let quiet = (0..a.len() / 2 / win).map(|k| level(&a[2 * k * win..2 * (k + 1) * win])).fold(f64::MAX, f64::min);
        assert!(quiet < 1e-7, "crash {n}: the track is silent while the plugin is down (quietest {quiet:e})");
        // the restarted plugin has no voices: it sounds again from the next note (0.5 s apart)
        rig.run((0.6 * SR) as usize, SIZES);
        let after = level(&rig.run((1.0 * SR) as usize, SIZES));
        println!("crash {n}: level before {before:.6}, after the restart {after:.6}");
        assert!((0.8..1.25).contains(&(after / before)), "crash {n}: the restarted plugin plays with its values: {after:.6} against {before:.6}");
        assert_eq!(rig.player.instrument_device("keys"), Some(dev), "crash {n}: the same device plays on");
        out.extend(a);
    }
    crash(3);
    let (seen, _) = play_until(&mut rig, "crashed 3 times in a minute");
    println!("crash 3: {seen:?}");
    assert_eq!(rig.player.status().error, "track keys: plugin \"Test sine\" (vst3) crashed 3 times in a minute; it plays silence");
    let a = rig.run((1.0 * SR) as usize, SIZES);
    assert!(level(&a) < 1e-7, "the track stays silent");
    assert!(songrender::plugins::live("c1").is_none(), "the given-up plugin has no window");
    // the player plays on: its position moves (in the 4 s loop, so it may wrap to the start)
    let p0 = rig.timeline();
    rig.run(4800, SIZES);
    let p1 = rig.timeline();
    let moved = (p1 - p0).rem_euclid((4.0 * SR) as i64);
    assert!(moved > 0, "the player plays on: from {p0} to {p1}");
    assert!(out.iter().chain(&a).all(|v| v.is_finite() && v.abs() <= 0.1));
}

fn delay_entry() -> plugdev::PluginEntry {
    plugdev::PluginEntry {
        id: "vst3:internal:delay".into(),
        name: "Test delay".into(),
        kind: Kind::Effect,
        path: "internal:delay".into(),
        class_id: "internal.delay".into(),
        inputs: 2,
        ..sine_entry()
    }
}

/// A click at the start of bar 2 on two tracks, one through the test delay (its delay is its
/// latency; `delay` = parameter 0 in frames, or its own 64 frames).
fn clicks_through_delay(delay: Option<f64>) -> String {
    let params = delay.map(|v| format!("params = [\n  {{ id = 0, name = \"Delay\", value = {v} }},\n]\n")).unwrap_or_default();
    format!(
        "[song]\nname = \"live\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 4\n\n[samples.c]\nfrom = \"click.wav\"\n\n[samples.t]\nfrom = \"tone.wav\"\n\n[plugins.d1]\nname = \"Test delay\"\nid = \"vst3:internal:delay\"\nformat = \"vst3\"\n{params}\n[[tracks]]\nname = \"a\"\nfx = [\"plugin d1\"]\n\n[[tracks]]\nname = \"b\"\n\n[[tracks]]\nname = \"bed\"\n\n[[clips]]\ntrack = \"bed\"\nbars = [4, 4]\nsample = \"t\"\n\n[[clips]]\ntrack = \"a\"\nbars = [2, 2]\nsample = \"c\"\n\n[[clips]]\ntrack = \"b\"\nbars = [2, 2]\nsample = \"c\"\n"
    )
}

/// Both clicks land on the start of bar 2 in the offline render, and nowhere else.
fn clicks_line_up(rig: &Rig, text: &str, tag: &str) {
    let sg = rig.song(text);
    let mut ed = rig.editor();
    let cfg = songrender::render::RenderConfig { threads: 2, ..songrender::render::RenderConfig::new(&repo()) };
    let r = songrender::render_song(&sg, &mut ed, &cfg, &songrender::render::RenderRequest { first: 1, last: 4, stems: false, master: false }).unwrap();
    for c in 0..2 {
        let hits: Vec<usize> = r.premaster[c][..288000].iter().enumerate().filter(|(_, v)| v.abs() > 1e-9).map(|(i, _)| i).collect();
        assert_eq!(hits, vec![96240], "{tag}: channel {c}: the clicks land on {hits:?}");
    }
}

/// The playing test delay changes its delay from the plugin side (as a plugin does when its
/// window changes a mode): it reports its new latency, and the player builds the graph again with
/// the device kept, so the dry track waits for it as in the offline render of a song with that
/// delay.
#[test]
fn a_plugin_latency_change_while_playing_is_compensated_as_offline() {
    add_plugins(vec![sine_entry(), delay_entry()]);
    let v1 = clicks_through_delay(None);
    let mut rig = Rig::new("plug_latency", &v1);
    rig.ready(1);
    assert!(rig.player.status().error.is_empty(), "{}", rig.player.status().error);
    let notes = songrender::plugins::take_notes();
    assert!(notes.is_empty(), "{notes:?}");
    let (live, _) = songrender::plugins::live("d1").expect("the live test delay");
    clicks_line_up(&rig, &v1, "v1 (64 frames)");
    rig.player.set_output_gain(-30.0);
    rig.player.set_loop(0, 0);
    plays_as_offline(&mut rig, &v1, "v1 (64 frames)");
    let lat1 = rig.latency();
    // the song with 200 frames lines up offline too (a fresh device reads its latency)
    let v2 = clicks_through_delay(Some(200.0));
    clicks_line_up(&rig, &v2, "v2 (200 frames)");
    // the playing plugin goes to 200 frames on its own side
    live.lock().unwrap().remote().set_param(0, 200.0 / 1024.0).unwrap();
    rig.player.seek(0);
    rig.player.play();
    rig.wait("the new latency", |p| p.eng.live_latency.load(std::sync::atomic::Ordering::Relaxed) as usize == lat1 + 136);
    rig.player.stop();
    rig.align(4);
    plays_as_offline(&mut rig, &v2, "v2 (200 frames)");
    assert_eq!(rig.latency(), lat1 + 136, "the graph latency follows the plugin");
}
