//! A note clip's pitch bend (`bend`, `bend_range`) through the whole offline render: held bend
//! points measure their semitones on the built-in synth and on a sample note clip, a line glides,
//! a clip without bend plays as before, and the mapping writes the curve out as pitch bend
//! points. Test audio peaks at -20 dBFS.
//!
//! Run: cargo test -p music-songrender --test note_bend

use engine::clip::{AudioData, ControlKind};
use music_model::song::Song;
use songrender::analysis::pitch::yin_pitch;
use songrender::mapping::{map_song, Ids, MapOptions, BEND_STEP};
use songrender::samples::{Built, SampleSource};
use songrender::{render_song, RenderConfig, RenderRequest};
use std::path::Path;
use std::sync::Arc;

const SR: f64 = 48000.0;
/// -20 dBFS.
const AMP: f64 = 0.1;

/// One sample: a steady 440 Hz sine, the same on both sides, 4 s long; root A4.
struct Sine(Arc<Built>);

impl Sine {
    fn new() -> Sine {
        let n = 4 * 48000;
        let l: Vec<f32> = (0..n).map(|i| (AMP * (2.0 * std::f64::consts::PI * 440.0 * i as f64 / SR).sin()) as f32).collect();
        Sine(Arc::new(Built { data: Arc::new(AudioData::stereo(l.clone(), l)), slices: vec![] }))
    }
}

impl SampleSource for Sine {
    fn get(&mut self, _: &Song, _: &str) -> Result<Arc<Built>, String> {
        Ok(self.0.clone())
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(Some(69.0))
    }
}

/// One held A4 over bar 1 (A minor, octave 4), with `extra` clip lines. `synth`: on a track with
/// the built-in synth (a sine at -20 dB), else played from the sample.
fn song(synth: bool, extra: &str) -> Song {
    let id = |n: &str| music_model::builtin::params("synth").into_iter().find(|q| q.name == n).unwrap().id;
    let (plug, inst, sample) = if synth {
        (
            format!(
                "[plugins.s]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\nparams = [\n  {{ id = {}, name = \"A shape\", value = 0.0 }},\n  {{ id = {}, name = \"Gain\", value = -20.0 }},\n]\n\n",
                id("A shape"),
                id("Gain")
            ),
            "instrument = \"s\"\n",
            "",
        )
    } else {
        ("[samples.s]\nfrom = \"s.wav\"\n\n".to_string(), "", "s")
    };
    let text = format!(
        "[song]\nname = \"bend\"\nbpm = 120.0\nkey = \"A minor\"\nbars = 2\n\n{plug}[[tracks]]\nname = \"lead\"\n{inst}\n[[clips]]\ntrack = \"lead\"\nbars = [1, 1]\nsample = \"{sample}\"\nnotes = \"1 . . .\"\noctave = 4\n{extra}"
    );
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

fn render(s: &Song) -> [Vec<f32>; 2] {
    let cfg = RenderConfig { genres: Path::new(".").to_path_buf(), threads: 0 };
    let r = render_song(s, &mut Sine::new(), &cfg, &RenderRequest { first: 1, last: 1, stems: false, master: false }).unwrap_or_else(|e| panic!("{e}"));
    r.audio
}

/// The pitch (MIDI, fractional) over beat `k` (half a second at 120 bpm), from 150 ms in.
fn pitch(y: &[f32], k: usize) -> f64 {
    let m: Vec<f64> = y[k * 24000 + 7200..(k + 1) * 24000 - 2400].iter().map(|v| *v as f64).collect();
    let f = yin_pitch(&m, SR, 100.0, 2000.0, 0.0, 0.3, 0.1).expect("a pitch");
    69.0 + 12.0 * (f / 440.0).log2()
}

const HELD: &str = "bend = [[0.0, 0.0, \"hold\"], [1.0, 2.0, \"hold\"], [2.0, -1.5, \"hold\"], [3.0, 0.5]]\n";

#[test]
fn held_bend_points_measure_their_semitones_from_a_sample() {
    let y = render(&song(false, HELD));
    for (k, want) in [(0, 69.0), (1, 71.0), (2, 67.5), (3, 69.5)] {
        let p = pitch(&y[0], k);
        assert!((p - want).abs() < 0.01, "beat {}: {p:.3}, want {want}", k + 1);
    }
}

#[test]
fn held_bend_points_measure_their_semitones_on_the_built_in_synth() {
    let s = song(true, HELD);
    let y = render(&s);
    let peak = y[0].iter().fold(0f32, |m, v| m.max(v.abs()));
    assert!(peak > 1e-3 && peak <= 0.1, "the synth plays at -20 dBFS or below: {peak}");
    for (k, want) in [(0, 69.0), (1, 71.0), (2, 67.5), (3, 69.5)] {
        let p = pitch(&y[0], k);
        assert!((p - want).abs() < 0.02, "beat {}: {p:.3}, want {want}", k + 1);
    }
}

/// The clip's bend plays its own semitones whatever `Bend range` the synth is set to: the synth
/// stays at 2, the clip's range is 2, 12 or 48 and the points reach 7 semitones.
#[test]
fn a_built_in_synth_plays_the_clips_semitones_at_any_instrument_bend_range() {
    const WIDE: &str = "bend = [[0.0, 0.0, \"hold\"], [1.0, 7.0, \"hold\"], [2.0, -5.0, \"hold\"], [3.0, 0.0]]\n";
    for range in [12, 48] {
        let y = render(&song(true, &format!("{WIDE}bend_range = {range}\n")));
        for (k, want) in [(0, 69.0), (1, 76.0), (2, 64.0), (3, 69.0)] {
            let p = pitch(&y[0], k);
            assert!((p - want).abs() < 0.02, "clip range {range}, beat {}: {p:.3}, want {want}", k + 1);
        }
    }
}

#[test]
fn a_bend_line_glides_through_the_middle() {
    let y = render(&song(false, "bend = [[1.0, 0.0], [3.0, 2.0]]\n"));
    assert!((pitch(&y[0], 0) - 69.0).abs() < 0.01, "held at the first point before it");
    // over beat 3 (2.0 .. 3.0 beats) the pitch runs 1 .. 2 semitones up: its middle is about 1.5
    let m: Vec<f64> = y[0][2 * 24000 + 9600..2 * 24000 + 14400].iter().map(|v| *v as f64).collect();
    let f = yin_pitch(&m, SR, 100.0, 2000.0, 0.0, 0.08, 0.1).expect("a pitch");
    let p = 69.0 + 12.0 * (f / 440.0).log2();
    assert!((p - 70.5).abs() < 0.05, "half way along the line: {p:.3}");
}

#[test]
fn a_clip_without_bend_or_with_a_flat_bend_plays_as_before() {
    for synth in [false, true] {
        let a = render(&song(synth, ""));
        let b = render(&song(synth, "bend = [[0.0, 0.0], [2.0, 0.0, \"hold\"]]\n"));
        assert_eq!(a, b, "synth {synth}");
    }
}

#[test]
fn the_mapping_writes_the_curve_as_bend_points_in_semitones() {
    let s = song(true, "bend = [[0.0, 0.0], [1.0, 1.0, \"hold\"], [2.0, -2.0]]\n");
    let m = map_song(&s, &mut Ids::default(), &mut Sine::new(), &MapOptions::default(), &|_| true).unwrap();
    let node = m.spec.nodes.iter().find(|n| n.id == m.nodes["lead"]).unwrap();
    let nc = &node.clips.notes[0];
    let pb: Vec<(u64, f32)> = nc
        .controls
        .iter()
        .filter_map(|c| match c.kind {
            ControlKind::ClipBend { channel: 0, semis } => Some((c.at, semis)),
            _ => None,
        })
        .collect();
    // a line from 0 to +1 semitone over beat 1 (24000 frames) in BEND_STEP steps, held at 1,
    // a jump to -2 at beat 3, back to 0 on the clip's last frame; the clip's range doesn't matter
    let line = (24000 / BEND_STEP as usize) - 1;
    assert_eq!(pb.len(), line + 3, "{:?}", &pb[..4]);
    assert_eq!(pb[0], (BEND_STEP, (1.0 / 750.0) as f32));
    assert_eq!(pb[line - 1], (line as u64 * BEND_STEP, (line as f64 / 750.0) as f32));
    assert_eq!(pb[line], (24000, 1.0));
    assert_eq!(pb[line + 1], (48000, -2.0));
    assert_eq!(pb[line + 2], (95999, 0.0));
}
