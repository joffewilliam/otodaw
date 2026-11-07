//! Pan (`p`) and fine pitch (`c`) marks of note text, through the whole offline render: a panned
//! note lands in the expected channel balance, a +50 cent note measures 50 cents sharp, and a
//! plain note plays as before. Test audio peaks at -20 dBFS.
//!
//! Run: cargo test -p music-songrender --test note_marks

use engine::clip::AudioData;
use music_model::song::Song;
use songrender::analysis::pitch::yin_pitch;
use songrender::mapping::{clip_notes, map_song, Ids, MapOptions};
use songrender::samples::{Built, SampleSource};
use songrender::{render_song, RenderConfig, RenderRequest};
use engine::clip::ControlKind;
use engine::device::Expression;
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

/// A song with one note clip (bar 1, octave 4 in A minor: degree 1 is A4, the sample's root).
fn song(notes: &str) -> Song {
    let text = format!(
        r#"[song]
name = "marks"
bpm = 120.0
key = "A minor"
bars = 2

[samples.s]
from = "s.wav"

[[tracks]]
name = "lead"

[[clips]]
track = "lead"
bars = [1, 1]
sample = "s"
notes = "{notes}"
octave = 4
"#
    );
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}"))
}

fn render(notes: &str) -> [Vec<f32>; 2] {
    let s = song(notes);
    let cfg = RenderConfig { genres: Path::new(".").to_path_buf(), threads: 0 };
    let r = render_song(&s, &mut Sine::new(), &cfg, &RenderRequest { first: 1, last: 1, stems: false, master: false }).unwrap_or_else(|e| panic!("{e}"));
    r.audio
}

/// RMS of one channel over beat `k` (half a second at 120 bpm), 50 ms in from each end.
fn rms(x: &[f32], k: usize) -> f64 {
    let (a, b) = (k * 24000 + 2400, (k + 1) * 24000 - 2400);
    (x[a..b].iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / (b - a) as f64).sqrt()
}

fn db(x: f64) -> f64 {
    20.0 * x.log10()
}

#[test]
fn a_panned_note_lands_in_the_expected_channel_balance() {
    // one note a beat: centre, p50, p-100, p-25
    let y = render("1 1p50 1p-100 1p-25");
    let centre = (rms(&y[0], 0), rms(&y[1], 0));
    assert!((db(centre.0) - db(AMP / 2f64.sqrt())).abs() < 0.05, "centre plays the sample as it is: {:.2} dB", db(centre.0));
    assert!((centre.0 - centre.1).abs() < 1e-9);
    // a balance like the track pan: the far side keeps its level, the near side drops to 1 - |pan|
    let p50 = (rms(&y[0], 1), rms(&y[1], 1));
    assert!((p50.1 / centre.1 - 1.0).abs() < 1e-3, "p50 keeps the right side");
    assert!((db(p50.0 / p50.1) - db(0.5)).abs() < 0.02, "p50 is {:.2} dB left of right", db(p50.0 / p50.1));
    let hard_left = (rms(&y[0], 2), rms(&y[1], 2));
    assert!((hard_left.0 / centre.0 - 1.0).abs() < 1e-3);
    assert!(hard_left.1 < 1e-6, "p-100 leaves the right side silent ({:e})", hard_left.1);
    let p25 = (rms(&y[0], 3), rms(&y[1], 3));
    assert!((p25.1 / p25.0 - 0.75).abs() < 1e-3, "p-25: right at {:.4} of left", p25.1 / p25.0);
}

#[test]
fn a_fifty_cent_note_measures_fifty_cents_sharp() {
    let y = render("1 1c50 1c-100 1");
    let cents = |k: usize| {
        let m: Vec<f64> = y[0][k * 24000 + 2400..(k + 1) * 24000 - 2400].iter().map(|v| *v as f64).collect();
        let f = yin_pitch(&m, SR, 100.0, 2000.0, 0.0, 0.4, 0.1).expect("a pitch");
        1200.0 * (f / 440.0).log2()
    };
    assert!(cents(0).abs() < 0.5, "the plain note is A4: {:+.2} cents", cents(0));
    assert!((cents(1) - 50.0).abs() < 0.5, "c50 measures {:+.2} cents", cents(1));
    assert!((cents(2) + 100.0).abs() < 0.5, "c-100 measures {:+.2} cents", cents(2));
    assert!(cents(3).abs() < 0.5, "a note after a tuned one is in tune again: {:+.2} cents", cents(3));
}

#[test]
fn a_slide_note_has_its_own_pan_and_fine_pitch() {
    // the slide keeps the sound going; each note of the chain has its own pan and pitch
    let y = render("1p50 ~5c50 ~5 1");
    let m = |k: usize| -> f64 {
        let m: Vec<f64> = y[1][k * 24000 + 6000..(k + 1) * 24000 - 2400].iter().map(|v| *v as f64).collect();
        let f = yin_pitch(&m, SR, 100.0, 2000.0, 0.0, 0.3, 0.1).expect("a pitch");
        69.0 + 12.0 * (f / 440.0).log2()
    };
    assert!((db(rms(&y[0], 0) / rms(&y[1], 0)) - db(0.5)).abs() < 0.02);
    assert!((rms(&y[0], 1) / rms(&y[1], 1) - 1.0).abs() < 1e-3, "the slide note starts centred");
    assert!((m(1) - 76.5).abs() < 0.01, "~5c50 slides to E5 + 50 cents: {:.3}", m(1));
    assert!((m(2) - 76.0).abs() < 0.01, "~5 slides back to E5: {:.3}", m(2));
}

#[test]
fn notes_without_marks_render_as_before() {
    // a plain note is bit for bit the same when the clip has marked notes elsewhere
    let a = render("1 . 5 .");
    let b = render("1 . 5 1p50c20");
    let half = 2 * 24000;
    assert_eq!(a[0][..half], b[0][..half]);
    assert_eq!(a[1][..half], b[1][..half]);
    // and the marks with the values 0 are the plain text
    assert_eq!(render("1 . 5 ."), render("1p0c0 . 5 ."));
}

#[test]
fn the_mapping_sends_pan_and_tuning_at_each_note_on() {
    let s = song("1p-40c25 3 ; 5p100 .");
    let c = &s.clips[0];
    let notes = clip_notes(&s, c, 96000, SR).unwrap();
    let p: Vec<(u64, f32, f32)> = notes.iter().map(|n| (n.start, n.pan, n.tune)).collect();
    assert_eq!(p, vec![(0, -0.4, 0.25), (48000, 0.0, 0.0), (0, 1.0, 0.0)]);
    let m = map_song(&s, &mut Ids::default(), &mut Sine::new(), &MapOptions::default(), &|_| true).unwrap();
    let node = m.spec.nodes.iter().find(|n| n.id == m.nodes["lead"]).unwrap();
    let nc = &node.clips.notes[0];
    let ex: Vec<(u64, u8, Expression, f32)> = nc
        .controls
        .iter()
        .filter_map(|c| match c.kind {
            ControlKind::NoteExpression { note, kind, value } => Some((c.at, nc.notes[note as usize].key, kind, value)),
            _ => None,
        })
        .collect();
    // A4 (69) with pan and tuning, E5 (76, the other voice) with pan; C5 (72) has none
    assert_eq!(ex.len(), 3, "{ex:?}");
    assert!(ex.contains(&(0, 69, Expression::Pan, -0.4)));
    assert!(ex.contains(&(0, 69, Expression::Tuning, 0.25)));
    assert!(ex.contains(&(0, 76, Expression::Pan, 1.0)));
}
