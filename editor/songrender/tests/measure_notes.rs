//! `measure` on a song with note clips: a clip with no sample must not stop the report.

mod common;

use common::{repo, Tone};
use music_model::song::Song;
use songrender::measure::{measure_lines, MeasureCfg};
use songrender::render::Rendered;

const TEXT: &str = r#"
[song]
name = "t"
bpm = 120.0
key = "C minor"
bars = 2

[samples.k]
from = "tone.wav"

[[tracks]]
name = "drums"

[plugins.s1]
name = "Test sine"
id = "vst3:internal:sine"
format = "vst3"

[[tracks]]
name = "keys"
instrument = "s1"

[[clips]]
track = "drums"
bars = [1, 2]
sample = "k"
loop = true

[[clips]]
track = "keys"
bars = [1, 2]
sample = ""
notes = "1 . 5 ."
"#;

#[test]
fn measure_reports_a_song_with_a_note_clip() {
    let s = Song::loads(TEXT, None).unwrap_or_else(|e| panic!("{e}"));
    // the plugin track needs a plugin host to render; measure only reads the figures of the render
    let silent = || [vec![0f32; 4 * 48000], vec![0f32; 4 * 48000]];
    let res = Rendered { audio: silent(), premaster: silent(), ..Default::default() };
    let lines = measure_lines(&s, 1, 2, &res, &mut Tone::new(), &MeasureCfg::new(&repo())).unwrap_or_else(|e| panic!("{e}"));
    let text = lines.join("\n");
    assert!(text.contains("gain staging: before master"), "{text}");
    assert!(text.contains("problems"), "{text}");
    assert!(!text.contains("no sample"), "{text}");
}
