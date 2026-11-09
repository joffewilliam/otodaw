//! Cutting words out of a vocal: Whisper's word times are rough, so each edge moves to the quietest
//! point near it, then gets a short pad, and a cut never reaches the loudest point of the word
//! beside it.

use music_model::seams::WordTake;

/// A word as the transcriber gave it.
#[derive(Clone, Debug, PartialEq)]
pub struct RawWord {
    pub start: f64,
    pub end: f64,
    pub text: String,
    pub confidence: f64,
}

/// The transcriber's JSON: `{"words": [{"start", "end", "text", "confidence"}]}`. Words with no
/// letters or digits are left out, in time order.
pub fn parse_transcript(text: &str) -> Result<Vec<RawWord>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("bad transcript: {e}"))?;
    let list = v.get("words").and_then(|w| w.as_array()).ok_or("bad transcript: no words list")?;
    let mut out = Vec::with_capacity(list.len());
    for (i, w) in list.iter().enumerate() {
        let num = |k: &str| w.get(k).and_then(|x| x.as_f64()).ok_or(format!("bad transcript: word {i} has no {k}"));
        let text = w.get("text").and_then(|x| x.as_str()).ok_or(format!("bad transcript: word {i} has no text"))?.trim().to_string();
        let (start, end, confidence) = (num("start")?, num("end")?, num("confidence")?);
        if !start.is_finite() || !end.is_finite() || start < 0.0 {
            return Err(format!("bad transcript: word {i} has a bad time"));
        }
        if !text.chars().any(char::is_alphanumeric) {
            continue;
        }
        out.push(RawWord { start, end: end.max(start), text, confidence: confidence.clamp(0.0, 1.0) });
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(out)
}

/// Frames per step of the energy envelope (1 ms at 48 kHz).
pub const HOP: usize = 48;
/// How far an edge may move, in steps.
pub const SEARCH_MS: usize = 40;
/// The window the energy at an edge is measured over, in steps.
const WINDOW_MS: usize = 5;
/// Added outside each refined edge, in steps.
pub const PAD_MS: usize = 8;
/// Fade at each end of a cut, in frames (4 ms).
pub const FADE: usize = 192;
/// A cut keeps this far, in steps, from the loudest point of the next word.
const GUARD_MS: usize = 3;
/// The shortest refined word, in steps.
const MIN_WORD_MS: usize = 30;
/// An edge is clean when the audio there is this far below the word's loudest point.
const CLEAN_DB: f64 = 20.0;

/// The energy of a mono signal, per 1 ms step.
pub struct Envelope {
    e: Vec<f64>,
}

impl Envelope {
    pub fn new(left: &[f32], right: &[f32]) -> Envelope {
        let n = left.len().min(right.len());
        let e = (0..n.div_ceil(HOP))
            .map(|i| {
                let a = i * HOP;
                (a..(a + HOP).min(n)).map(|k| ((left[k] + right[k]) as f64 * 0.5).powi(2)).sum()
            })
            .collect();
        Envelope { e }
    }

    pub fn len(&self) -> usize {
        self.e.len()
    }

    pub fn is_empty(&self) -> bool {
        self.e.is_empty()
    }

    /// Mean energy of the window centred on step `at`.
    fn level(&self, at: usize) -> f64 {
        let a = at.saturating_sub(WINDOW_MS / 2);
        let b = (at + WINDOW_MS / 2 + 1).min(self.e.len());
        if b <= a {
            return 0.0;
        }
        self.e[a..b].iter().sum::<f64>() / (b - a) as f64
    }

    /// The quietest step within `SEARCH_MS` of `at` (the nearest one when several tie).
    pub fn refine(&self, at: usize) -> usize {
        let a = at.saturating_sub(SEARCH_MS);
        let b = (at + SEARCH_MS).min(self.e.len().saturating_sub(1));
        let mut best = at.min(b);
        let mut low = f64::INFINITY;
        for c in a..=b {
            let l = self.level(c);
            if l < low - 1e-15 || ((l - low).abs() <= 1e-15 && c.abs_diff(at) < best.abs_diff(at)) {
                low = l;
                best = c;
            }
        }
        best
    }

    /// The loudest step in [a, b).
    fn peak(&self, a: usize, b: usize) -> usize {
        let b = b.min(self.e.len());
        let mut best = a;
        for c in a..b {
            if self.level(c) > self.level(best) {
                best = c;
            }
        }
        best
    }
}

/// Where one word is cut, in frames, and whether both edges fall in quiet audio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cut {
    pub start: usize,
    pub end: usize,
    pub clean: bool,
}

/// One cut per word.
pub fn plan_cuts(env: &Envelope, words: &[RawWord], rate: f64) -> Vec<Cut> {
    let step = |t: f64| ((t * rate / HOP as f64).round() as usize).min(env.len());
    // the quietest point near each edge; a word the search would collapse keeps its given times
    let edges: Vec<(usize, usize)> = words
        .iter()
        .map(|w| {
            let (a0, b0) = (step(w.start), step(w.end).max(step(w.start) + MIN_WORD_MS));
            let (a, b) = (env.refine(a0), env.refine(b0));
            if b >= a + MIN_WORD_MS {
                (a, b)
            } else {
                (a0, b0.min(env.len()))
            }
        })
        .collect();
    let peaks: Vec<usize> = edges.iter().map(|&(a, b)| env.peak(a, b.max(a + 1))).collect();
    let mut out = Vec::with_capacity(words.len());
    for (i, &(a, b)) in edges.iter().enumerate() {
        let lo = if i > 0 { (peaks[i - 1] + GUARD_MS).min(peaks[i]) } else { 0 };
        let hi = if i + 1 < peaks.len() { peaks[i + 1].saturating_sub(GUARD_MS).max(peaks[i] + 1) } else { env.len() };
        let start = a.saturating_sub(PAD_MS).max(lo);
        let end = (b + PAD_MS).min(hi).min(env.len()).max(start + 1);
        let top = env.level(peaks[i]).max(1e-20);
        let quiet = |at: usize| 10.0 * (env.level(at).max(1e-20) / top).log10() <= -CLEAN_DB;
        let clamped = a < lo || b > hi;
        out.push(Cut { start: start * HOP, end: end * HOP, clean: !clamped && quiet(a) && quiet(b.min(env.len().saturating_sub(1))) });
    }
    out
}

/// Fade both ends of a cut in place.
pub fn fade(x: &mut [f32]) {
    let n = FADE.min(x.len() / 2);
    let len = x.len();
    for i in 0..n {
        let g = (i as f32 + 0.5) / n as f32;
        x[i] *= g;
        x[len - 1 - i] *= g;
    }
}

/// The audio's RMS level in dB, the two channels together.
pub fn rms_db(ch: [&[f32]; 2]) -> f64 {
    let n = ch[0].len().min(ch[1].len());
    if n == 0 {
        return -240.0;
    }
    let s: f64 = (0..n).map(|i| (ch[0][i] as f64).powi(2) + (ch[1][i] as f64).powi(2)).sum();
    10.0 * (s / (2 * n) as f64).max(1e-24).log10()
}

/// The stem left after taking the vocals out is this far below the original or more: the file was
/// already an acapella, so separating it could only hurt.
pub const ACAPELLA_DB: f64 = 30.0;

/// Keep the original audio instead of the vocal stem?
pub fn is_acapella(original: [&[f32]; 2], rest: [&[f32]; 2]) -> bool {
    rms_db(rest) <= rms_db(original) - ACAPELLA_DB
}

/// Cut every word of a vocal into `dir/<id>.wav`, measure each, and return their records.
pub fn cut_words(left: &[f32], right: &[f32], words: &[RawWord], source: &str, dir: &std::path::Path) -> Result<Vec<WordTake>, String> {
    use crate::samples::{write_wav, SR};
    let rate = SR as f64;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let env = Envelope::new(left, right);
    let cuts = plan_cuts(&env, words, rate);
    let mut out = Vec::with_capacity(words.len());
    for (i, (w, c)) in words.iter().zip(&cuts).enumerate() {
        let end = c.end.min(left.len());
        if c.start >= end {
            continue;
        }
        let (mut l, mut r) = (left[c.start..end].to_vec(), right[c.start..end].to_vec());
        fade(&mut l);
        fade(&mut r);
        let id = format!("w{:05}", i + 1);
        let pitch = crate::analysis::pitch::measure_root([&l, &r], rate);
        write_wav(&dir.join(format!("{id}.wav")), [&l, &r], 24)?;
        out.push(WordTake {
            id,
            source: source.to_string(),
            text: w.text.clone(),
            time: c.start as f64 / rate,
            length: l.len() as f64 / rate,
            confidence: w.confidence,
            pitch,
            clean: c.clean,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(start: f64, end: f64) -> RawWord {
        RawWord { start, end, text: "x".into(), confidence: 0.9 }
    }

    /// `(from s, to s)` bursts of a 300 Hz tone in silence, one second per 48000 frames.
    fn signal(secs: f64, bursts: &[(f64, f64)]) -> Vec<f32> {
        let n = (secs * 48000.0) as usize;
        (0..n)
            .map(|i| {
                let t = i as f64 / 48000.0;
                if bursts.iter().any(|&(a, b)| t >= a && t < b) {
                    (0.5 * (t * 300.0 * std::f64::consts::TAU).sin()) as f32
                } else {
                    0.0
                }
            })
            .collect()
    }

    #[test]
    fn words_transcript_parses_and_drops_punctuation_only_words() {
        let t = r#"{"words":[{"start":1.5,"end":1.9,"text":" Later ","confidence":0.8},{"start":0.1,"end":0.4,"text":"Hi,","confidence":1.4},{"start":2.0,"end":2.1,"text":"...","confidence":0.9}]}"#;
        let w = parse_transcript(t).unwrap();
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].text, "Hi,");
        assert_eq!(w[0].confidence, 1.0);
        assert_eq!(w[1].text, "Later");
    }

    #[test]
    fn words_transcript_refuses_bad_json() {
        assert!(parse_transcript("not json").unwrap_err().contains("bad transcript"));
        assert!(parse_transcript(r#"{"words":[{"start":1}]}"#).unwrap_err().contains("word 0"));
        assert!(parse_transcript(r#"{"nope":1}"#).unwrap_err().contains("no words"));
    }

    #[test]
    fn words_edge_moves_to_the_quiet_point_within_40_ms() {
        // the word sounds from 0.500 s; the transcriber said 0.470 s and 0.530 s
        let x = signal(1.0, &[(0.5, 0.8)]);
        let env = Envelope::new(&x, &x);
        for said in [470usize, 530] {
            let at = env.refine(said);
            assert!(at <= 500, "{said} -> {at}");
            assert!(at + 40 >= said, "{said} -> {at}: moved too far");
        }
        // nothing quiet within reach: it can't leave the search window
        let loud = signal(1.0, &[(0.0, 1.0)]);
        let env = Envelope::new(&loud, &loud);
        let at = env.refine(500);
        assert!(at.abs_diff(500) <= SEARCH_MS);
    }

    #[test]
    fn words_cuts_are_padded_clean_and_stay_off_the_neighbours_peak() {
        let x = signal(2.0, &[(0.2, 0.5), (1.0, 1.3)]);
        let env = Envelope::new(&x, &x);
        let c = plan_cuts(&env, &[raw(0.21, 0.49), raw(1.02, 1.28)], 48000.0);
        assert!(c[0].clean && c[1].clean, "{c:?}");
        assert!(c[0].start <= (0.2 * 48000.0) as usize);
        assert!(c[0].end >= (0.5 * 48000.0) as usize);
        // two words that touch: neither cut reaches the other's loudest point
        let mut y = signal(2.0, &[(0.2, 0.7)]);
        for (i, v) in y.iter_mut().enumerate() {
            let t = i as f64 / 48000.0;
            *v *= if t < 0.45 { 1.0 - 0.8 * ((t - 0.3).abs() / 0.15) as f32 } else { 1.0 - 0.8 * ((t - 0.6).abs() / 0.15) as f32 };
        }
        let env = Envelope::new(&y, &y);
        let c = plan_cuts(&env, &[raw(0.2, 0.45), raw(0.45, 0.7)], 48000.0);
        assert!(c[0].end < (0.6 * 48000.0) as usize, "{c:?}");
        assert!(c[1].start > (0.3 * 48000.0) as usize, "{c:?}");
    }

    #[test]
    fn words_a_cut_in_loud_audio_is_not_clean() {
        let x = signal(1.0, &[(0.0, 1.0)]);
        let env = Envelope::new(&x, &x);
        assert!(!plan_cuts(&env, &[raw(0.3, 0.6)], 48000.0)[0].clean);
    }

    #[test]
    fn words_fades_reach_zero_at_both_ends() {
        let mut x = vec![1.0f32; 2000];
        fade(&mut x);
        assert!(x[0] < 0.01 && x[1999] < 0.01);
        assert_eq!(x[1000], 1.0);
        // a cut shorter than two fades is still faded
        let mut s = vec![1.0f32; 20];
        fade(&mut s);
        assert!(s[0] < 0.2);
    }

    #[test]
    fn words_acapella_is_decided_by_how_quiet_the_rest_is() {
        let original = signal(1.0, &[(0.0, 1.0)]);
        let quiet: Vec<f32> = original.iter().map(|v| v * 0.01).collect(); // -40 dB
        let loud: Vec<f32> = original.iter().map(|v| v * 0.3).collect(); // about -10 dB
        let edge: Vec<f32> = original.iter().map(|v| v * 0.04).collect(); // about -28 dB
        assert!(is_acapella([&original, &original], [&quiet, &quiet]));
        assert!(!is_acapella([&original, &original], [&loud, &loud]));
        assert!(!is_acapella([&original, &original], [&edge, &edge]));
    }

    #[test]
    fn words_cut_words_writes_one_file_per_word() {
        let x = signal(1.0, &[(0.1, 0.4), (0.6, 0.9)]);
        let dir = std::env::temp_dir().join(format!("wb_cut_{}", std::process::id()));
        let got = cut_words(&x, &x, &[raw(0.1, 0.4), raw(0.6, 0.9)], "src", &dir).unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].id, "w00001");
        assert!(dir.join("w00002.wav").is_file());
        // a 300 Hz tone reads as its pitch
        let p = got[0].pitch.unwrap();
        assert!((p - (69.0 + 12.0 * (300.0f64 / 440.0).log2())).abs() < 0.5, "{p}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
