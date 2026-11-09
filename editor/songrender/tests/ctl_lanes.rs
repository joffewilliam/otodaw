//! A note clip's controller lanes (`docs/model.md` "Controller lanes"), from the song file to the
//! plugin: the plugin host's `internal:events` test plugin writes one output sample per event at
//! its frame, so the render shows which event reached the plugin at which frame with which value.
//! Also the mapping: thinning, per-note lanes, built-in instruments, and that a song with no lanes
//! writes back as it was and gets no controller points. Build `music-plughost` first.
//!
//! Run: cargo test -p music-songrender --test ctl_lanes

#![cfg(windows)]

use engine::clip::ControlKind;
use engine::device::Expression;
use music_model::song::Song;
use plughost::{Format, Kind};
use songrender::mapping::{map_song, Ids, MapOptions, BEND_STEP};
use songrender::plugins::add_plugins;
use songrender::samples::{Built, SampleSource};
use songrender::{render_song, RenderConfig, RenderRequest};
use std::path::Path;
use std::sync::{Arc, Mutex};

const BEAT: usize = 24000;
const BAR: usize = 4 * BEAT;
/// The event kinds of the test plugin's output (`plughost::shm::ev`).
const NOTE_ON: u32 = 1;
const PITCH_BEND: u32 = 5;
const CC: u32 = 6;
const CHANNEL_PRESSURE: u32 = 7;
const POLY_PRESSURE: u32 = 8;
const NOTE_EXPRESSION: u32 = 9;

/// Plugin renders one at a time: the plugin list is process-wide.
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

fn entry() -> plugdev::PluginEntry {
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

const HEAD: &str = "[song]\nname = \"lanes\"\nbpm = 120.0\nkey = \"A minor\"\nbars = 4\n\n";

/// A clip on bars `first` to `last` of the track; the one note of the text is A4 on beat 4.
fn clip(first: i64, last: i64, extra: &str) -> String {
    format!("[[clips]]\ntrack = \"lead\"\nbars = [{first}, {last}]\nsample = \"\"\nnotes = \". . . 1\"\noctave = 4\n{extra}\n")
}

fn plugin_song(clips: &str) -> String {
    format!("{HEAD}[plugins.p]\nname = \"Test events\"\nid = \"vst3:internal:events\"\nformat = \"vst3\"\n\n[[tracks]]\nname = \"lead\"\ninstrument = \"p\"\n\n{clips}")
}

fn synth_song(clips: &str) -> String {
    format!("{HEAD}[plugins.s]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\n\n[[tracks]]\nname = \"lead\"\ninstrument = \"s\"\n\n{clips}")
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Hit {
    at: usize,
    kind: u32,
    id: u32,
    value: f64,
}

/// What reached the plugin, from its output.
fn hits(text: &str) -> Vec<Hit> {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    add_plugins(vec![entry()]).unwrap();
    let song = Song::loads(text, None).unwrap();
    let cfg = RenderConfig::new(Path::new("."));
    let r = render_song(&song, &mut NoSamples, &cfg, &RenderRequest { first: 1, last: song.info.bars, stems: false, master: false }).unwrap();
    let notes = songrender::plugins::take_notes();
    assert!(notes.is_empty(), "{notes:?}");
    let peak = r.audio[0].iter().chain(&r.audio[1]).fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak <= 0.1, "test audio stays at -20 dBFS or below: peak {peak}");
    let mut out = vec![];
    for (at, (&l, &r)) in r.audio[0].iter().zip(&r.audio[1]).enumerate() {
        if l != 0.0 {
            let kind = (l as f64 * 100.0 + 0.001).floor() as u32;
            let id = ((l as f64 - kind as f64 * 0.01) / 0.00005).round() as u32;
            out.push(Hit { at, kind, id, value: r as f64 / 0.1 });
        }
    }
    out
}

fn of(hits: &[Hit], kind: u32) -> Vec<(usize, u32, f64)> {
    hits.iter().filter(|h| h.kind == kind).map(|h| (h.at, h.id, h.value)).collect()
}

fn same(got: &[(usize, u32, f64)], want: &[(usize, u32, f64)]) {
    assert_eq!(got.len(), want.len(), "{got:?}");
    for (g, w) in got.iter().zip(want) {
        assert_eq!((g.0, g.1), (w.0, w.1), "{got:?}");
        assert!((g.2 - w.2).abs() < 1e-5, "{g:?} vs {w:?}");
    }
}

fn q(v: f64) -> f64 {
    v / 127.0
}

#[test]
fn steps_reach_the_plugin_at_their_frames_with_their_values() {
    let h = hits(&plugin_song(&clip(1, 1, "controllers = [ { lane = \"cc1\", points = [[0.5, 40.0, \"hold\"], [1.5, 100.0, \"hold\"]] } ]")));
    // held at the first point's value from the clip start, the step at 1.5 beats, back to rest
    // on the clip's last frame
    same(&of(&h, CC), &[(0, 1, q(40.0)), (36000, 1, q(100.0)), (BAR - 1, 1, 0.0)]);
    assert_eq!(of(&h, NOTE_ON).len(), 1);
    assert_eq!(of(&h, NOTE_ON)[0].0, 3 * BEAT);
}

#[test]
fn any_cc_number_holds_its_last_value_at_the_clip_end() {
    let h = hits(&plugin_song(&clip(1, 1, "controllers = [ { lane = \"cc33\", points = [[1.0, 7.0, \"hold\"]] } ]")));
    same(&of(&h, CC), &[(0, 33, q(7.0))]);
}

#[test]
fn a_ramp_reaches_the_plugin_in_whole_steps_and_lands_on_its_point() {
    let h = hits(&plugin_song(&clip(1, 1, "controllers = [ { lane = \"cc74\", points = [[0.0, 0.0], [1.0, 127.0, \"hold\"]] } ]")));
    let ev = of(&h, CC);
    assert!(ev.len() >= 120 && ev.len() <= 128, "{} events", ev.len());
    assert_eq!(ev[0].0, 0);
    assert!(ev[0].2.abs() < 1e-6);
    let last = ev.last().unwrap();
    assert!(last.0 <= BEAT && BEAT - last.0 <= 128, "the top of the ramp is reached by its point: frame {}", last.0);
    assert!((last.2 - 1.0).abs() < 1e-5);
    for w in ev.windows(2) {
        assert!(w[1].0 >= w[0].0 + BEND_STEP as usize, "{w:?}");
        assert!(w[1].2 > w[0].2, "the ramp only goes up");
    }
    for &(at, _, v) in &ev {
        let want = at as f64 / BEAT as f64;
        assert!((v - want).abs() < 2.0 / 127.0, "frame {at}: {v} vs {want}");
    }
}

#[test]
fn channel_pressure_and_the_bend_lane_reach_the_plugin() {
    let h = hits(&plugin_song(&clip(1, 1, "bend = [[0.0, 0.0, \"hold\"], [1.0, 1.0, \"hold\"]]\ncontrollers = [ { lane = \"pressure\", points = [[0.0, 20.0, \"hold\"], [2.0, 80.0, \"hold\"]] } ]")));
    same(&of(&h, CHANNEL_PRESSURE), &[(0, 0, q(20.0)), (2 * BEAT, 0, q(80.0)), (BAR - 1, 0, 0.0)]);
    let bend = of(&h, PITCH_BEND);
    let up = bend.iter().find(|b| b.0 == BEAT).expect("a bend at beat 2");
    assert!((up.2 - 0.5).abs() < 1e-3, "1 semitone of a 2 semitone range: {up:?}");
}

#[test]
fn per_note_lanes_reach_their_note_only_while_it_sounds() {
    let lanes = "controllers = [ { lane = \"pressure:69\", points = [[0.0, 10.0, \"hold\"], [3.5, 50.0, \"hold\"]] }, { lane = \"pressure:70\", points = [[0.0, 90.0, \"hold\"]] } ]";
    let h = hits(&plugin_song(&clip(1, 1, lanes)));
    // on the note's first frame after its note on (the later event shows), then the step inside it
    same(&of(&h, POLY_PRESSURE), &[(3 * BEAT, 69, q(10.0)), (3 * BEAT + BEAT / 2, 69, q(50.0))]);
}

#[test]
fn note_expression_lanes_reach_the_plugin_as_note_expressions() {
    let h = hits(&plugin_song(&clip(1, 1, "controllers = [ { lane = \"brightness:69\", points = [[0.0, 127.0, \"hold\"]] } ]")));
    let e = of(&h, NOTE_EXPRESSION);
    assert_eq!(e.len(), 1, "{e:?}");
    assert_eq!(e[0].0, 3 * BEAT);
    assert_eq!(e[0].1, plughost::shm::expr::BRIGHTNESS);
    assert!((e[0].2 - 1.0).abs() < 1e-5);
}

#[test]
fn a_lane_loops_with_the_note_text() {
    let h = hits(&plugin_song(&clip(1, 2, "controllers = [ { lane = \"cc11\", points = [[0.0, 0.0, \"hold\"], [1.0, 90.0, \"hold\"]] } ]")));
    same(&of(&h, CC), &[(0, 11, 0.0), (BEAT, 11, q(90.0)), (BAR, 11, 0.0), (BAR + BEAT, 11, q(90.0))]);
    assert_eq!(of(&h, NOTE_ON).iter().map(|n| n.0).collect::<Vec<_>>(), [3 * BEAT, BAR + 3 * BEAT]);
}

#[test]
fn a_copied_clip_carries_its_lanes_to_its_place() {
    let lane = "controllers = [ { lane = \"cc11\", points = [[1.0, 90.0, \"hold\"]] } ]";
    let two = format!("{}{}", clip(1, 1, lane), clip(3, 3, lane));
    let h = hits(&plugin_song(&two));
    same(&of(&h, CC), &[(0, 11, q(90.0)), (2 * BAR, 11, q(90.0))]);
}

/// The control points of the track's first note clip.
fn controls(text: &str) -> Vec<engine::clip::Control> {
    let song = Song::loads(text, None).unwrap();
    let m = map_song(&song, &mut Ids::default(), &mut NoSamples, &MapOptions::default(), &|_| true).unwrap();
    let node = m.spec.nodes.iter().find(|n| n.id == m.nodes["lead"]).unwrap();
    node.clips.notes[0].controls.clone()
}

#[test]
fn a_built_in_instrument_gets_the_same_controller_points() {
    let c = controls(&synth_song(&clip(1, 1, "controllers = [ { lane = \"cc1\", points = [[1.0, 64.0, \"hold\"]] }, { lane = \"pressure\", points = [[0.0, 127.0, \"hold\"]] } ]")));
    assert!(c.iter().any(|p| p.at == 0 && matches!(p.kind, ControlKind::Cc { channel: 0, cc: 1, value } if (value - 64.0 / 127.0).abs() < 1e-6)));
    assert!(c.iter().any(|p| p.at == 0 && matches!(p.kind, ControlKind::ChannelPressure { channel: 0, value } if value == 1.0)));
}

#[test]
fn every_note_expression_lane_maps_to_its_expression() {
    for (name, want) in [("expression", Expression::Expression), ("brightness", Expression::Brightness), ("vibrato", Expression::Vibrato)] {
        let c = controls(&synth_song(&clip(1, 1, &format!("controllers = [ {{ lane = \"{name}:69\", points = [[0.0, 127.0, \"hold\"]] }} ]"))));
        assert_eq!(c.len(), 1, "{c:?}");
        assert!(matches!(c[0].kind, ControlKind::NoteExpression { note: 0, kind, value } if kind == want && value == 1.0), "{c:?}");
    }
}

#[test]
fn dense_lanes_are_thinned_so_the_events_stay_bounded() {
    // sixteen lanes, each a triangle of full-range moves on every sixteenth note
    let lanes: Vec<String> = (0..16)
        .map(|cc| {
            let pts: Vec<String> = (0..=16).map(|k| format!("[{}.0, {}.0]", k as f64 * 0.25, if k % 2 == 0 { 0 } else { 127 })).map(|t| t.replace(".0.0", ".0").replace(".5.0", ".5").replace(".25.0", ".25").replace(".75.0", ".75")).collect();
            format!("{{ lane = \"cc{cc}\", points = [{}] }}", pts.join(", "))
        })
        .collect();
    let c = controls(&synth_song(&clip(1, 1, &format!("controllers = [ {} ]", lanes.join(", ")))));
    let gap = BEND_STEP as usize * 16;
    for cc in 0..16u8 {
        let at: Vec<u64> = c.iter().filter_map(|p| match p.kind { ControlKind::Cc { cc: n, .. } if n == cc => Some(p.at), _ => None }).collect();
        let points = 17;
        let steps = 4 * BEAT / gap;
        assert!(at.len() <= steps + points + 1, "cc{cc}: {} events", at.len());
    }
    // the most any block of the engine's largest size can hold is well under its event limit
    let block = 2048u64;
    let mut most = 0;
    for start in (0..BAR as u64).step_by(256) {
        most = most.max(c.iter().filter(|p| p.at >= start && p.at < start + block).count());
    }
    assert!(most < 512, "{most} events in a block");
}

#[test]
fn a_song_with_no_lanes_writes_back_as_it_was_and_gets_no_points() {
    let text = plugin_song(&clip(1, 1, ""));
    let a = Song::loads(&text, None).unwrap().dumps();
    let b = Song::loads(&a, None).unwrap().dumps();
    assert_eq!(a, b);
    assert!(!a.contains("controllers") && !a.contains("bend_loop"), "{a}");
    assert!(controls(&synth_song(&clip(1, 1, ""))).is_empty());
}

#[test]
fn lanes_write_back_exactly() {
    let lane = "bend_loop = true\ncontrollers = [ { lane = \"cc1\", points = [[0.0, 0.0], [1.5, 64.5, 0.25], [2.0, 127.0, \"hold\"]] }, { lane = \"pressure:60\", points = [[0.0, 10.0]] } ]";
    let a = Song::loads(&plugin_song(&clip(1, 1, lane)), None).unwrap().dumps();
    assert!(a.contains("bend_loop = true"), "{a}");
    assert!(a.contains("cc1") && a.contains("pressure:60") && a.contains("\"hold\""), "{a}");
    assert_eq!(a, Song::loads(&a, None).unwrap().dumps());
}

#[test]
fn a_bad_lane_is_refused() {
    let cases = [
        ("controllers = [ { lane = \"cc128\", points = [[0.0, 0.0]] } ]", "lane must be"),
        ("controllers = [ { lane = \"wheel\", points = [[0.0, 0.0]] } ]", "lane must be"),
        ("controllers = [ { lane = \"cc1\", points = [] } ]", "a lane needs a point"),
        ("controllers = [ { lane = \"cc1\", points = [[0.0, 128.0]] } ]", "value"),
        ("controllers = [ { lane = \"cc1\", points = [[2.0, 1.0], [1.0, 1.0]] } ]", "beat order"),
        ("controllers = [ { lane = \"cc1\", points = [[0.0, 1.0]] }, { lane = \"cc1\", points = [[0.0, 2.0]] } ]", "one lane of each kind"),
    ];
    for (lane, why) in cases {
        let e = Song::loads(&plugin_song(&clip(1, 1, lane)), None).err().unwrap_or_else(|| panic!("{lane} loaded"));
        assert!(format!("{e}").contains(why), "{lane}: {e}");
    }
}
