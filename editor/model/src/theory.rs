//! Keys, scales and note text (port of the parts of framework/plan.py and compose.py the song
//! model checks with).

use crate::py;
use regex::Regex;
use std::sync::OnceLock;

pub const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
pub const TOKENS_PER_BAR: [usize; 10] = [1, 2, 3, 4, 6, 8, 12, 16, 24, 48];

/// compose.SCALES, in its own order.
pub const SCALES: [(&str, &[i64]); 14] = [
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

/// commands.key_fits: a measured key fits the song key (same root, or the relative major/minor).
pub fn key_fits(pc: i64, mode: &str, key: &str) -> Result<bool, String> {
    let (rpc, _) = scale_pcs(key)?;
    let (_, smode) = parse_key(key).map_err(|e| format!("song.key: {e}"))?;
    if pc == rpc {
        return Ok(true);
    }
    if mode == "minor" && ["major", "ionian", "lydian", "mixolydian"].contains(&smode.as_str()) {
        return Ok((pc + 3) % 12 == rpc);
    }
    if mode == "major" && ["minor", "aeolian", "dorian", "phrygian", "harmonic_minor", "melodic_minor"].contains(&smode.as_str()) {
        return Ok((pc + 9) % 12 == rpc);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_notes() {
        assert_eq!(parse_key("D# minor").unwrap(), ("D#".into(), "minor".into()));
        assert_eq!(parse_key("Eb harmonic minor").unwrap().1, "harmonic_minor");
        assert!(parse_key("H minor").unwrap_err().contains("write a root and a mode"));
        assert!(parse_key("F mixed").unwrap_err().contains("unknown mode 'mixed'; known: aeolian, blues"));
        assert_eq!(note_name(Some(27.12), true), "D#1 +12c");
        assert_eq!(note_name(Some(60.0), true), "C4");
        assert_eq!(key_note(Some(61.0), "C minor").unwrap(), "not in C minor: pitch -1.00 puts it on C");
        assert_eq!(key_note(Some(60.4), "C minor").unwrap(), "+40 cents off the grid: pitch -0.40");
    }
}
