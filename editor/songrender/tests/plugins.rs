//! Plugins in song renders, with the plugin host's built-in test plugins (no installed plugins
//! needed; build `music-plughost` first: `cargo build -p music-plughost`). Covers
//! src/plugins.rs and the plugin parts of src/mapping.rs: plugin instruments playing note clips,
//! plugin effects, repeat renders, latency compensation, plugin automation, a missing plugin and
//! a plugin that crashes mid-render. Surge XT renders are in plugins_surge.rs.

#![cfg(windows)]

use music_model::song::Song;
use plughost::{Format, Kind};
use songrender::plugins::{add_plugins, take_notes};
use songrender::samples::{Built, SampleSource};
use songrender::{render_song, RenderConfig, RenderRequest, Rendered};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Registry setup is process-wide; tests that alter it run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

struct NoSamples;

impl SampleSource for NoSamples {
    fn get(&mut self, _: &Song, name: &str) -> Result<Arc<Built>, String> {
        Err(format!("no sample {name} in this test"))
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(None)
    }
}

fn internal(name: &str, kind: Kind) -> plugdev::PluginEntry {
    plugdev::PluginEntry {
        id: format!("vst3:internal:{name}"),
        name: format!("Test {name}"),
        vendor: "music-plughost".into(),
        version: "1".into(),
        kind,
        category: String::new(),
        format: Format::Internal,
        path: format!("internal:{name}"),
        class_id: format!("internal.{name}"),
        inputs: if kind == Kind::Instrument { 0 } else { 2 },
        outputs: 2,
        aux_input: false,
    }
}

fn setup() {
    add_plugins(vec![internal("sine", Kind::Instrument), internal("delay", Kind::Effect), internal("crash", Kind::Effect)]).unwrap();
}

fn render(text: &str) -> Rendered {
    setup();
    let song = Song::loads(text, None).unwrap();
    let cfg = RenderConfig::new(Path::new("."));
    render_song(&song, &mut NoSamples, &cfg, &RenderRequest { first: 1, last: song.info.bars, stems: true, master: false }).unwrap()
}

fn rms(x: &[f32]) -> f64 {
    if x.is_empty() {
        return 0.0;
    }
    (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).sqrt()
}

const HEAD: &str = "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 4\n\n";

fn sine_track(key: &str, track: &str, fx: &str) -> String {
    format!(
        "[[tracks]]\nname = \"{track}\"\ninstrument = \"{key}\"\n{fx}\n[[clips]]\ntrack = \"{track}\"\nbars = [1, 4]\nsample = \"\"\nnotes = \"1 . 3 . | 5 . . . | 1' . 5 . | 3 . 1 .\"\n\n"
    )
}

fn table(key: &str, id: &str, name: &str) -> String {
    format!("[plugins.{key}]\nname = \"{name}\"\nid = \"{id}\"\nformat = \"vst3\"\n\n")
}

fn sine_song(with_delay: bool) -> String {
    let mut s = HEAD.to_string() + &table("s1", "vst3:internal:sine", "Test sine");
    let fx = if with_delay {
        s += &table("d1", "vst3:internal:delay", "Test delay");
        "fx = [\"plugin d1\"]\n"
    } else {
        ""
    };
    s += &sine_track("s1", "lead", fx);
    s
}

/// A -20 dBFS tone as the frozen sample of a track; `get` fails for any other name.
struct FrozenTone(Arc<Built>);

impl SampleSource for FrozenTone {
    fn get(&mut self, _: &Song, name: &str) -> Result<Arc<Built>, String> {
        if name == "fz" { Ok(self.0.clone()) } else { Err(format!("no sample {name} in this test")) }
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(None)
    }
}

#[test]
fn a_frozen_track_does_not_run_its_plugins() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let _ = take_notes();
    // an instrument that is not installed and an effect that crashes: any run of them would
    // leave a note or a silent stem; frozen, they are never made
    let mut text = HEAD.to_string() + &table("gone", "vst3:00000000000000000000000000000000", "Gone Synth") + &table("c1", "vst3:internal:crash", "Test crash");
    text += &sine_track("gone", "pad", "fx = [\"plugin c1\"]\n").replace("name = \"pad\"\n", "name = \"pad\"\nfrozen = \"fz\"\n");
    text += "[samples.fz]\nfrom = \"fz.wav\"\nedits = []\n";
    let song = Song::loads(&text, None).unwrap();
    let n = 6 * 48_000usize;
    let tone: Vec<f32> = (0..n).map(|i| 0.1 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48_000.0).sin()).collect();
    let mut src = FrozenTone(Arc::new(Built { data: Arc::new(engine::clip::AudioData::stereo(tone.clone(), tone.clone())), slices: vec![] }));
    let cfg = RenderConfig::new(Path::new("."));
    let r = render_song(&song, &mut src, &cfg, &RenderRequest { first: 1, last: song.info.bars, stems: true, master: false }).unwrap();
    let notes = take_notes();
    assert!(notes.is_empty(), "a frozen track must not touch its plugins: {notes:?}");
    let stem = &r.stems["pad"][0];
    let bars = 4 * 2 * 48_000usize;
    let diff = (0..bars.min(tone.len())).map(|i| (stem[i] - tone[i]).abs()).fold(0f32, f32::max);
    assert_eq!(diff, 0.0, "the frozen track plays its render exactly (largest difference {diff})");
}

#[test]
fn plugin_instrument_plays_note_clips_the_same_each_time() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let a = render(&sine_song(false));
    let b = render(&sine_song(false));
    let notes = take_notes();
    assert!(notes.is_empty(), "{notes:?}");
    assert!(rms(&a.premaster[0]) > 0.05, "the sine plays: rms {}", rms(&a.premaster[0]));
    assert_eq!(a.premaster, b.premaster, "a repeat render must be bit-exact");
}

#[test]
fn plugin_latency_is_compensated() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dry = render(&sine_song(false));
    let delayed = render(&sine_song(true));
    let notes = take_notes();
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(dry.premaster[0].len(), delayed.premaster[0].len());
    // the test delay delays by 64 frames and reports it as its latency: compensated, the render
    // lines up with the dry one to the frame
    let diff = dry.premaster[0].iter().zip(&delayed.premaster[0]).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
    assert_eq!(diff, 0.0, "compensated render differs from the dry one by up to {diff}");
}

#[test]
fn plugin_automation_moves_a_parameter() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // the sine's gain (parameter 0) from 0 at bar 1 to 1 at bar 4.9
    let text = sine_song(false) + "[[automation]]\ntrack = \"lead\"\nparam = \"0\"\nfx = \"instrument\"\npoints = [[1.0, 0.0], [4.9, 1.0]]\n";
    let r = render(&text);
    let _ = take_notes();
    // Four seconds of render tail follow the four bars; measure the bars only.
    let bar = (48_000.0 * 60.0 / 120.0 * 4.0) as usize;
    let levels: Vec<f64> = (0..4).map(|k| rms(&r.premaster[0][k * bar..(k + 1) * bar])).collect();
    assert!(levels[0] < levels[1] && levels[1] < levels[2] && levels[2] < levels[3], "the level rises with the lane: {levels:?}");
    assert!(levels[0] < 0.5 * levels[3], "{levels:?}");
}

#[test]
fn missing_plugin_plays_silence_and_says_so() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = HEAD.to_string() + &table("s1", "vst3:internal:sine", "Test sine") + &table("gone", "vst3:00000000000000000000000000000000", "Gone Synth");
    s += &sine_track("s1", "lead", "");
    s += &sine_track("gone", "pad", "");
    let r = render(&s);
    let notes = take_notes();
    assert!(notes.iter().any(|n| n == "track pad: plugin \"Gone Synth\" (vst3): is not installed; it plays silence"), "{notes:?}");
    assert!(r.stems["pad"][0].iter().all(|v| *v == 0.0), "the missing plugin's track is silent");
    assert!(rms(&r.stems["lead"][0]) > 0.05, "the rest plays");
}

#[test]
fn plugin_crash_mid_render_leaves_the_rest() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = HEAD.to_string() + &table("s1", "vst3:internal:sine", "Test sine") + &table("s2", "vst3:internal:sine", "Test sine") + &table("c1", "vst3:internal:crash", "Test crash");
    s += &sine_track("s1", "lead", "fx = [\"plugin c1\"]\n");
    s += &sine_track("s2", "pad", "");
    let r = render(&s);
    let notes = take_notes();
    assert!(notes.iter().any(|n| n.starts_with("track lead: plugin \"Test crash\" (vst3) crashed; it played silence from then on")), "{notes:?}");
    let lead = &r.stems["lead"][0];
    let tail = &lead[lead.len() / 2..];
    assert!(tail.iter().all(|v| *v == 0.0), "after the crash the track is silent");
    assert!(rms(&r.stems["pad"][0][lead.len() / 2..]) > 0.05, "the other track plays on");
}

#[test]
fn plugin_diagnostics_are_isolated_between_threads() {
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let workers: Vec<_> = ["first", "second"].into_iter().map(|label| {
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            songrender::plugins::note(label.to_string());
            barrier.wait();
            assert_eq!(take_notes(), vec![label.to_string()]);
        })
    }).collect();
    for worker in workers { worker.join().unwrap(); }
}

#[test]
fn cached_render_does_not_hide_a_missing_plugin() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let text = HEAD.to_string() + &table("gone", "vst3:00000000000000000000000000000000", "Gone Synth") + &sine_track("gone", "pad", "");
    let song = Song::loads(&text, None).unwrap();
    let cfg = RenderConfig::new(Path::new("."));
    let req = RenderRequest { first: 1, last: 4, stems: true, master: false };
    let mut cache = songrender::cache::RenderCache::new();
    for _ in 0..2 {
        let r = songrender::render_song_cached(&song, &mut NoSamples, &cfg, &req, &mut cache).unwrap();
        assert!(r.cached.is_empty());
        assert!(take_notes().iter().any(|n| n.contains("Gone Synth") && n.contains("not installed")));
    }
}

#[test]
fn unresolved_state_is_reported_instead_of_using_defaults() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let text = sine_song(false).replace("format = \"vst3\"", "format = \"vst3\"\nstate = \"s1.0123456789abcdef.state\"");
    let r = render(&text);
    assert!(r.premaster[0].iter().all(|v| *v == 0.0));
    assert!(take_notes().iter().any(|n| n.contains("state file cannot be resolved")));
}

#[test]
fn live_poll_retains_device_until_late_crash_and_reports_once() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let text = HEAD.to_string() + &table("c", "vst3:internal:crash", "Test crash") + "[[tracks]]\nname = \"lead\"\nfx = [\"plugin c\"]\n";
    let song = Song::loads(&text, None).unwrap();
    take_notes();
    let (mut device, _, _) = songrender::plugins::device(&song, "lead", &song.plugins["c"], engine::DeviceKind::Effect, true);
    device.prepare(48000.0, 256);
    assert!(take_notes().is_empty());
    let transport = engine::Transport { playing: true, frame: 0, sample_rate: 48000.0, bpm: 120.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
    let input = [0.1f32; 256];
    let (mut left, mut right) = ([0.0; 256], [0.0; 256]);
    for _ in 0..30 {
        device.process(engine::ProcessCtx { frames: 256, input: [&input, &input], output: [&mut left, &mut right], sidechain: None, events: &[], automation: &[], transport: &transport });
    }
    let notes = take_notes();
    assert_eq!(notes.iter().filter(|n| n.contains("crashed")).count(), 1, "{notes:?}");
    for _ in 0..10 {
        device.process(engine::ProcessCtx { frames: 256, input: [&input, &input], output: [&mut left, &mut right], sidechain: None, events: &[], automation: &[], transport: &transport });
    }
    assert!(!take_notes().iter().any(|n| n.contains("crashed")));
}
