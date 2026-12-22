//! Keys, scales and note text (port of the parts of framework/plan.py and compose.py the song
//! model checks with).

use crate::py;
use regex::Regex;
use std::sync::OnceLock;

pub const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
pub const TOKENS_PER_BAR: [usize; 10] = [1, 2, 3, 4, 6, 8, 12, 16, 24, 48];

/// The scales a key can name: compose.SCALES in its own order, then the ones added since.
pub const SCALES: [(&str, &[i64]); 26] = [
    ("major", &[0, 2, 4, 5, 7, 9, 11]),
    ("ionian", &[0, 2, 4, 5, 7, 9, 11]),
    ("dorian", &[0, 2, 3, 5, 7, 9, 10]),
    ("phrygian", &[0, 1, 3, 5, 7, 8, 10]),
    ("lydian", &[0, 2, 4, 6, 7, 9, 11]),
    ("mixolydian", &[0, 2, 4, 5, 7, 9, 10]),
    ("minor", &[0, 2, 3, 5, 7, 8, 10]),
    ("aeolian", &[0, 2, 3, 5, 7, 8, 10]),
    ("locrian", &[0, 1, 3, 5, 6, 8, 10]),
    ("harmonic_minor", &[0, 2, 3, 5, 7, 8, 11]),
    ("melodic_minor", &[0, 2, 3, 5, 7, 9, 11]),
    ("major_pentatonic", &[0, 2, 4, 7, 9]),
    ("minor_pentatonic", &[0, 3, 5, 7, 10]),
    ("blues", &[0, 3, 5, 6, 7, 10]),
    ("phrygian_dominant", &[0, 1, 4, 5, 7, 8, 10]),
    ("lydian_dominant", &[0, 2, 4, 6, 7, 9, 10]),
    ("harmonic_major", &[0, 2, 4, 5, 7, 8, 11]),
    ("double_harmonic", &[0, 1, 4, 5, 7, 8, 11]),
    ("hungarian_minor", &[0, 2, 3, 6, 7, 8, 11]),
    ("neapolitan_minor", &[0, 1, 3, 5, 7, 8, 11]),
    ("altered", &[0, 1, 3, 4, 6, 8, 10]),
    ("whole_tone", &[0, 2, 4, 6, 8, 10]),
    ("diminished", &[0, 2, 3, 5, 6, 8, 9, 11]),
    ("major_blues", &[0, 2, 3, 4, 7, 9]),
    ("hirajoshi", &[0, 2, 3, 7, 8]),
    ("in_sen", &[0, 1, 5, 7, 10]),
];

pub fn scale(mode: &str) -> Option<&'static [i64]> {
    SCALES.iter().find(|(n, _)| *n == mode).map(|(_, s)| *s)
}

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).unwrap())
}

/// plan.parse_key: 'F minor' -> ("F", "minor"). The error is PlanError's text.
pub fn parse_key(text: &str) -> Result<(String, String), String> {
    static R: OnceLock<Regex> = OnceLock::new();
    let r = re(&R, r"^\s*([A-G])([#b]?)\s+([a-z_ ]+?)\s*$");
    let Some(m) = r.captures(text) else {
        return Err(format!("key '{text}': write a root and a mode, like 'F minor' or 'F# phrygian'"));
    };
    let mode = m[3].replace(' ', "_");
    if scale(&mode).is_none() {
        let mut known: Vec<&str> = SCALES.iter().map(|(n, _)| *n).collect();
        known.sort();
        return Err(format!("key '{text}': unknown mode '{mode}'; known: {}", known.join(", ")));
    }
    Ok((format!("{}{}", &m[1], &m[2]), mode))
}

/// commands.note_name: a MIDI number (with cents) as a name: 'D#1 +12c'.
pub fn note_name(midi: Option<f64>, cents: bool) -> String {
    let Some(m) = midi else { return "no clear pitch".into() };
    let k = py::round0(m);
    let c = py::round0((m - k as f64) * 100.0);
    let base = format!("{}{}", NOTE_NAMES[k.rem_euclid(12) as usize], py::floordiv(k, 12) - 1);
    if cents && c.abs() >= 5 {
        format!("{base} {}{}c", if c >= 0 { "+" } else { "" }, c)
    } else {
        base
    }
}

/// commands.scale_pcs: (root pitch class, pitch classes of the scale).
pub fn scale_pcs(key: &str) -> Result<(i64, Vec<i64>), String> {
    let (root, mode) = parse_key(key).map_err(|e| format!("song.key: {e}"))?;
    let flat = |r: &str| -> String {
        match r {
            "Db" => "C#", "Eb" => "D#", "Gb" => "F#", "Ab" => "G#", "Bb" => "A#", "Cb" => "B", "Fb" => "E",
            x => x,
        }
        .to_string()
    };
    let r = if NOTE_NAMES.contains(&root.as_str()) { root.clone() } else { flat(&root) };
    let Some(rpc) = NOTE_NAMES.iter().position(|n| *n == r) else {
        // Python: tuple.index raises ValueError
        return Err(format!("tuple.index(x): x not in tuple"));
    };
    let rpc = rpc as i64;
    let pcs = scale(&mode).unwrap().iter().map(|s| (rpc + s) % 12).collect();
    Ok((rpc, pcs))
}

/// commands.key_note: '' when in key, else a short fix.
pub fn key_note(midi: Option<f64>, key: &str) -> Result<String, String> {
    let Some(m) = midi else { return Ok(String::new()) };
    let k = py::round0(m);
    let off = (m - k as f64) * 100.0;
    let (_, pcs) = scale_pcs(key)?;
    let inkey = |p: i64| pcs.contains(&p.rem_euclid(12));
    if inkey(k) && off.abs() < 35.0 {
        return Ok(String::new());
    }
    if inkey(k) {
        return Ok(format!("{} cents off the grid: pitch {}", py::pf(off, 0), py::pf(-off / 100.0, 2)));
    }
    for d in [-1i64, 1, -2, 2] {
        if inkey(k + d) {
            return Ok(format!(
                "not in {key}: pitch {} puts it on {}",
                py::pf(d as f64 - off / 100.0, 2),
                NOTE_NAMES[(k + d).rem_euclid(12) as usize]
            ));
        }
    }
    Ok(format!("not in {key}"))
}

/// Energy of the 12 pitch classes of a sound, C first.
pub type Pcs = [f64; 12];

/// A sound has a clear pitch when its steady tones hold at least this share of its energy.
pub const CLEAR_PITCH: f64 = 0.5;
/// A sound is out of key when at least this share of the energy of its tones is outside the
/// scale (`outside_share`). A note of its own outside the scale, as loud as one of four notes
/// inside it, reaches it; overtones, tails and short passing notes stay under it.
pub const OUT_OF_KEY: f64 = 0.2;

/// What the tones of a built sample read as (`SampleBuilder::pitch_classes`).
#[derive(Clone, Debug, PartialEq)]
pub struct PitchRead {
    /// Energy of the steady tones by pitch class, C first.
    pub pcs: Pcs,
    /// The share of the sound's energy in steady tones, 0 to 1.
    pub pitched: f64,
    /// The share in tones held for about 0.25 s or more.
    pub held: f64,
    /// Cents the tones sit off concert pitch, and how well they agree on it (0 to 1).
    pub cents: f64,
    pub agree: f64,
}

/// The pitch classes of a key's scale, C first.
pub fn scale_mask(key: &str) -> Result<[bool; 12], String> {
    let (_, pcs) = scale_pcs(key)?;
    let mut m = [false; 12];
    for p in pcs {
        m[p.rem_euclid(12) as usize] = true;
    }
    Ok(m)
}

/// `C#, F#` for pitch classes.
pub fn pc_names(pcs: &[usize]) -> String {
    pcs.iter().map(|p| NOTE_NAMES[p % 12]).collect::<Vec<_>>().join(", ")
}

/// How much energy an overtone of a note can add at another pitch class, as a share of the note's
/// own energy: its third harmonic sounds a fifth up, its fifth harmonic a major third up. A tone
/// read with its fundamental missing leaves that much there; a note of its own is stronger.
pub const FIFTH_OVERTONE: f64 = 0.5;
pub const THIRD_OVERTONE: f64 = 0.25;

/// A note that sounds under this MIDI note (C3, 131 Hz) is low. A cello, a double bass or a tuba
/// puts little of a low note's energy on its fundamental: the third harmonic of a cello's C2 is
/// read five times as strong as the C. So the overtones of a low note that is heard may hold up
/// to these many times its own energy.
pub const LOW_NOTE: i64 = 48;
pub const LOW_FIFTH_OVERTONE: f64 = 8.0;
pub const LOW_THIRD_OVERTONE: f64 = 2.0;

/// The energy in `heard` that the `allowed` pitch classes do not explain, by pitch class: what
/// sits outside them, less what the overtones of the allowed notes heard can put there.
pub fn unexplained(heard: &Pcs, allowed: &[bool; 12]) -> Pcs {
    unexplained_low(heard, allowed, &[false; 12])
}

/// `unexplained`, where the `low` pitch classes among the allowed ones are notes written low
/// (`LOW_NOTE`): their overtones may be stronger than they are.
pub fn unexplained_low(heard: &Pcs, allowed: &[bool; 12], low: &[bool; 12]) -> Pcs {
    let mut out = [0.0; 12];
    for pc in 0..12 {
        if allowed[pc] || heard[pc] <= 0.0 {
            continue;
        }
        let from = |down: usize, share: f64, low_share: f64| {
            let src = (pc + 12 - down) % 12;
            match (allowed[src], low[src]) {
                (true, true) => low_share * heard[src],
                (true, false) => share * heard[src],
                _ => 0.0,
            }
        };
        out[pc] = (heard[pc] - from(7, FIFTH_OVERTONE, LOW_FIFTH_OVERTONE) - from(4, THIRD_OVERTONE, LOW_THIRD_OVERTONE)).max(0.0);
    }
    out
}

/// The share (0 to 1) of the energy in `heard` that `allowed` does not explain (`unexplained`).
pub fn outside_share(heard: &Pcs, allowed: &[bool; 12]) -> f64 {
    let all: f64 = heard.iter().sum();
    if all <= 0.0 {
        return 0.0;
    }
    unexplained(heard, allowed).iter().sum::<f64>() / all
}

/// The pitch classes that hold at least `least` (a share, 0 to 1) of the energy, strongest first.
pub fn strong_pcs(e: &Pcs, least: f64) -> Vec<usize> {
    let all: f64 = e.iter().sum();
    let mut v: Vec<usize> = (0..12).filter(|p| all > 0.0 && e[*p] / all >= least).collect();
    v.sort_by(|a, b| e[*b].partial_cmp(&e[*a]).unwrap_or(std::cmp::Ordering::Equal));
    v
}

/// The shift in semitones (-6 to 6, never 0) that puts the most of `heard` inside `allowed`, and
/// the share still outside after it. Ties go to the smaller shift, then to down.
pub fn best_shift(heard: &Pcs, allowed: &[bool; 12]) -> (i64, f64) {
    let mut best = (0i64, f64::INFINITY);
    for k in [-1i64, 1, -2, 2, -3, 3, -4, 4, -5, 5, -6, 6] {
        let mut moved = [0.0; 12];
        for pc in 0..12 {
            moved[(pc as i64 + k).rem_euclid(12) as usize] = heard[pc];
        }
        let s = outside_share(&moved, allowed);
        if s < best.1 - 1e-9 {
            best = (k, s);
        }
    }
    best
}

/// Words in a track, group, sample or file name that say the sound is a drum or an effect.
pub const DRUM_WORDS: [&str; 18] = [
    "kick", "clap", "snare", "hat", "perc", "drum", "cymbal", "crash", "ride", "shaker", "tom", "fx", "noise", "riser", "impact", "sweep", "zap", "fill",
];

/// One of the names holds a drum word as a whole word: `kick_a`, `Hat 2`, `drums`, `SnareTop`.
/// A word inside another word does not count (`bottom`, `chat`, `override`). A name is cut into
/// words at anything that is not a letter and where a capital follows a small letter; a plural
/// `s` is dropped, and `hihat` and `hihats` count as `hat`.
pub fn names_drum(names: &[&str]) -> bool {
    let mut words: Vec<String> = vec![];
    for n in names {
        let mut cur = String::new();
        let mut last_lower = false;
        for ch in n.chars() {
            if !ch.is_alphabetic() || (ch.is_uppercase() && last_lower) {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            }
            if ch.is_alphabetic() {
                cur.extend(ch.to_lowercase());
            }
            last_lower = ch.is_lowercase();
        }
        if !cur.is_empty() {
            words.push(cur);
        }
    }
    words.iter().any(|w| {
        let one = w.strip_suffix('s').unwrap_or(w);
        let one = if one == "hihat" { "hat" } else { one };
        DRUM_WORDS.contains(&one) || DRUM_WORDS.contains(&w.as_str()) || w.strip_suffix("es").is_some_and(|x| DRUM_WORDS.contains(&x))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_notes() {
        assert_eq!(parse_key("D# minor").unwrap(), ("D#".into(), "minor".into()));
        assert_eq!(parse_key("Eb harmonic minor").unwrap().1, "harmonic_minor");
        assert!(parse_key("H minor").unwrap_err().contains("write a root and a mode"));
        assert!(parse_key("F mixed").unwrap_err().contains("unknown mode 'mixed'; known: aeolian, altered, blues"));
        assert_eq!(note_name(Some(27.12), true), "D#1 +12c");
        assert_eq!(note_name(Some(60.0), true), "C4");
        assert_eq!(key_note(Some(61.0), "C minor").unwrap(), "not in C minor: pitch -1.00 puts it on C");
        assert_eq!(key_note(Some(60.4), "C minor").unwrap(), "+40 cents off the grid: pitch -0.40");
    }

    fn pcs(on: &[(usize, f64)]) -> Pcs {
        let mut e = [0.0; 12];
        for (p, v) in on {
            e[*p] = *v;
        }
        e
    }

    #[test]
    fn a_scale_is_judged_by_its_own_notes_in_every_mode() {
        // D dorian has the notes of C major: a loop on them is inside both
        let white = pcs(&[(0, 1.0), (2, 1.0), (4, 1.0), (5, 1.0), (7, 1.0), (9, 1.0), (11, 1.0)]);
        assert_eq!(outside_share(&white, &scale_mask("D dorian").unwrap()), 0.0);
        assert_eq!(outside_share(&white, &scale_mask("C major").unwrap()), 0.0);
        assert_eq!(outside_share(&white, &scale_mask("A minor").unwrap()), 0.0);
        // the same root in another mode does not pass: C major against C minor has E, A and B outside
        let out = unexplained(&white, &scale_mask("C minor").unwrap());
        assert!(out[4] > 0.0 && out[9] > 0.0 && out[11] > 0.0, "{out:?}");
        assert!(outside_share(&white, &scale_mask("C minor").unwrap()) > 0.2);
        // five notes of a pentatonic scale sit inside the seven-note scale around them
        let penta = pcs(&[(9, 1.0), (0, 1.0), (2, 1.0), (4, 1.0), (7, 1.0)]);
        assert_eq!(outside_share(&penta, &scale_mask("A minor").unwrap()), 0.0);
        assert_eq!(outside_share(&penta, &scale_mask("A minor pentatonic").unwrap()), 0.0);
        assert_eq!(scale_mask("F# phrygian").unwrap().iter().filter(|x| **x).count(), 7);
    }

    #[test]
    fn overtones_of_notes_in_the_key_are_not_notes_outside_it() {
        let c_minor = scale_mask("C minor").unwrap();
        // D is in C minor. Its third harmonic is an A, its fifth an F#: neither is in the key.
        let d = pcs(&[(2, 1.0), (9, 0.3), (6, 0.1)]);
        assert_eq!(outside_share(&d, &c_minor), 0.0);
        // an A as loud as the D is a note of its own
        let both = pcs(&[(2, 1.0), (9, 1.0)]);
        assert!((outside_share(&both, &c_minor) - 0.25).abs() < 1e-9);
        // nothing in the key explains a lone F#
        assert_eq!(outside_share(&pcs(&[(6, 1.0)]), &c_minor), 1.0);
        assert_eq!(outside_share(&[0.0; 12], &c_minor), 0.0);
    }

    #[test]
    fn the_shift_that_puts_a_sound_in_the_key() {
        // C# minor triad against C minor: one semitone down fits
        let heard = pcs(&[(1, 1.0), (4, 1.0), (8, 1.0)]);
        assert_eq!(best_shift(&heard, &scale_mask("C minor").unwrap()), (-1, 0.0));
        assert_eq!(strong_pcs(&pcs(&[(1, 0.5), (4, 3.0), (8, 0.01)]), 0.05), [4, 1]);
        assert_eq!(pc_names(&[4, 1]), "E, C#");
    }

    #[test]
    fn drum_words_are_whole_words() {
        for n in ["kick_a", "Hat 2", "drums", "SnareTop", "808Kick", "hihat_open", "HiHats", "crashes", "FX", "tom-low", "perc 3"] {
            assert!(names_drum(&[n]), "{n}");
        }
        for n in ["bottom_pad", "chat_vox", "override", "atomic", "percent", "filler", "bride", "bass", "that_lead", "sfx_lead", "custom"] {
            assert!(!names_drum(&[n]), "{n}");
        }
        assert!(names_drum(&["bass", "drums"]));
        assert!(!names_drum(&["bass", "", "pad.wav"]));
    }
}
