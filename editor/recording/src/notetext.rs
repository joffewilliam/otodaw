//! A recorded MIDI take as the song model's note text.
//!
//! A note clip in the song file holds text: one token per step, bars between `|`, each token a
//! scale degree of the song's key (`1`, `b3`, `5'` for an octave up, `5,` for one down), `.` to
//! hold the note, `-` for a rest. The text plays one note at a time and has a fixed grid of
//! `TOKENS_PER_BAR` steps, so the export:
//!
//! - snaps each note start and end to the grid (`TextContext::steps_per_bar`) and reports the
//!   largest move of a start in beats;
//! - spreads notes that sound together over voices, one text each; put each voice on its own
//!   note clip with the same bars;
//! - writes a pitch outside the song's scale as an explicit token (`b3`, `#4`), the way the
//!   model reads them, and counts those.
//!
//! The text bars are 4 beats, counted from the bar that holds the take's start. The pitch is
//! the inverse of `songrender`'s mapping: `12 * (clip.octave + 1) + root + scale step`, so the
//! clip's `octave` is `TextContext::clip_octave`.

use crate::midi_record::MidiTake;
use engine::TempoMap;
use music_model::song::key_root_mode;
use music_model::theory::{self, NOTE_NAMES, TOKENS_PER_BAR};

const MAJOR: [i64; 7] = [0, 2, 4, 5, 7, 9, 11];

pub struct TextContext {
    /// The song's key, like "F minor".
    pub key: String,
    /// The note clip's `octave`.
    pub clip_octave: i64,
    pub tempo: TempoMap,
    /// A grid from `TOKENS_PER_BAR`: 16 is sixteenth notes.
    pub steps_per_bar: usize,
    /// Voices to use at most.
    pub max_voices: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NoteTextExport {
    /// One note text per voice; every one has `bars` bars.
    pub voices: Vec<String>,
    /// 1-based song bar where the text begins (the note clip's first bar).
    pub first_bar: i64,
    pub bars: usize,
    pub notes: usize,
    /// The largest move of a note start, in beats.
    pub max_snap_beats: f64,
    /// Notes outside the scale of the key, written as explicit tokens.
    pub out_of_scale: usize,
    /// Notes that did not fit: more voices than `max_voices`, or past the last bar.
    pub dropped: usize,
}

fn root_pc(root: &str) -> Result<i64, String> {
    NOTE_NAMES
        .iter()
        .position(|n| *n == root)
        .map(|p| p as i64)
        .or_else(|| {
            let flats = [("Db", 1), ("Eb", 3), ("Gb", 6), ("Ab", 8), ("Bb", 10), ("Cb", 11), ("Fb", 4), ("E#", 5), ("B#", 0)];
            flats.iter().find(|(n, _)| *n == root).map(|(_, p)| *p)
        })
        .ok_or_else(|| format!("song.key: unknown root '{root}'"))
}

/// The token for MIDI key `key`, and whether it is outside the scale.
fn token(key: u8, root: i64, clip_octave: i64, steps: &[i64]) -> (String, bool) {
    let rel = key as i64 - (12 * (clip_octave + 1) + root);
    let (o, r) = (rel.div_euclid(12), rel.rem_euclid(12));
    let marks = |o: i64| -> String {
        if o >= 0 {
            "'".repeat(o as usize)
        } else {
            ",".repeat((-o) as usize)
        }
    };
    if let Some(k) = steps.iter().position(|s| *s == r) {
        return (format!("{}{}", k + 1, marks(o)), false);
    }
    // outside the scale: a major degree with a flat or a sharp
    if let Some(k) = MAJOR.iter().position(|m| *m == r + 1) {
        return (format!("b{}{}", k + 1, marks(o)), true);
    }
    let k = MAJOR.iter().position(|m| *m == r - 1).expect("every semitone is next to a major step");
    (format!("#{}{}", k + 1, marks(o)), true)
}

/// Export a take. Fails when the key or the grid is not one the model accepts.
pub fn to_note_text(take: &MidiTake, ctx: &TextContext) -> Result<NoteTextExport, String> {
    if !TOKENS_PER_BAR.contains(&ctx.steps_per_bar) {
        return Err(format!("a bar needs one of {} steps, not {}", TOKENS_PER_BAR.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "), ctx.steps_per_bar));
    }
    let (root_name, mode) = key_root_mode(&ctx.key)?;
    let steps = theory::scale(&mode).ok_or_else(|| format!("song.key: unknown mode '{mode}'"))?;
    let root = root_pc(&root_name)?;
    let step = 4.0 / ctx.steps_per_bar as f64;
    let clip = &take.clip;
    let start_beat = ctx.tempo.beat_of_frame(clip.start as f64);
    let bar0 = (start_beat / 4.0 + 1e-9).floor() as i64;
    let b0 = bar0 as f64 * 4.0;
    let end_beat = ctx.tempo.beat_of_frame(clip.end() as f64);
    let bars = (((end_beat - b0) / 4.0 - 1e-9).ceil() as i64).max(1) as usize;
    let total = bars * ctx.steps_per_bar;

    struct N {
        s: usize,
        e: usize,
        key: u8,
        tok: String,
    }
    let mut out = NoteTextExport { voices: vec![], first_bar: bar0 + 1, bars, notes: 0, max_snap_beats: 0.0, out_of_scale: 0, dropped: 0 };
    let mut notes: Vec<N> = vec![];
    for n in &clip.notes {
        let sb = ctx.tempo.beat_of_frame((clip.start + n.start as i64) as f64) - b0;
        let eb = ctx.tempo.beat_of_frame((clip.start + (n.start + n.length) as i64) as f64) - b0;
        let s = (sb / step).round().max(0.0) as usize;
        let e = ((eb / step).round() as usize).max(s + 1);
        if s >= total {
            out.dropped += 1;
            continue;
        }
        out.max_snap_beats = out.max_snap_beats.max((s as f64 * step - sb).abs());
        let (tok, outside) = token(n.key, root, ctx.clip_octave, steps);
        if outside {
            out.out_of_scale += 1;
        }
        notes.push(N { s, e: e.min(total), key: n.key, tok });
    }
    notes.sort_by(|a, b| a.s.cmp(&b.s).then(a.key.cmp(&b.key)));
    out.notes = notes.len();
    // voices: each note goes to the first voice that is free at its start
    let mut voices: Vec<(usize, Vec<String>)> = vec![];
    for n in notes {
        let v = match voices.iter().position(|(end, _)| n.s >= *end) {
            Some(v) => v,
            None => {
                if voices.len() >= ctx.max_voices.max(1) {
                    out.dropped += 1;
                    out.notes -= 1;
                    continue;
                }
                voices.push((0, vec!["-".to_string(); total]));
                voices.len() - 1
            }
        };
        let (end, toks) = &mut voices[v];
        toks[n.s] = n.tok;
        for t in toks.iter_mut().take(n.e).skip(n.s + 1) {
            *t = ".".into();
        }
        *end = n.e;
    }
    if voices.is_empty() {
        voices.push((0, vec!["-".to_string(); total]));
    }
    for (_, toks) in voices {
        let bars_text: Vec<String> = toks.chunks(ctx.steps_per_bar).map(|c| c.join(" ")).collect();
        out.voices.push(bars_text.join(" | "));
    }
    Ok(out)
}
