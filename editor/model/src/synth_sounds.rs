//! What each synth preset sounds like, as the sound test measures it: the description the
//! `instruments` search shows and ranks a preset by.
//!
//! The measurements are in `synth_sounds.txt`, one preset a line. They are made by playing the
//! presets (`songrender::builtins::synth_preset_sound`), and `songrender/tests/synth_preset_sounds.rs`
//! fails when a line no longer says what its preset measures as. To write the file again after a
//! preset changed, from `editor/`:
//!
//!   WRITE_SYNTH_SOUNDS=1 cargo test -p music-songrender --test synth_preset_sounds

use crate::seams::SoundFacts;
use std::sync::OnceLock;

const TEXT: &str = include_str!("synth_sounds.txt");

/// One line of the file for a preset.
pub fn line(name: &str, f: &SoundFacts) -> String {
    format!("{name}|{}|{}|{}|{}|{}|{:.0}|{}|{:.2}|{}|{}|{:.0}", f.low, f.high, f.attack_ms, f.sustains, f.tone, f.mean_hz, f.decay_ms, f.noise, f.pitch, f.off_semis, f.off_cents)
}

fn parse(l: &str) -> Option<(String, SoundFacts)> {
    let p: Vec<&str> = l.split('|').collect();
    if p.len() != 12 {
        return None;
    }
    Some((
        p[0].to_string(),
        SoundFacts {
            sounds: true,
            low: p[1].parse().ok()?,
            high: p[2].parse().ok()?,
            attack_ms: p[3].parse().ok()?,
            sustains: p[4].parse().ok()?,
            tone: p[5].to_string(),
            mean_hz: p[6].parse().ok()?,
            decay_ms: p[7].parse().ok()?,
            noise: p[8].parse().ok()?,
            pitch: p[9].to_string(),
            off_semis: p[10].parse().ok()?,
            off_cents: p[11].parse().ok()?,
            ..Default::default()
        },
    ))
}

/// Every preset in the file with what it measured as.
pub fn all() -> &'static Vec<(String, SoundFacts)> {
    static ALL: OnceLock<Vec<(String, SoundFacts)>> = OnceLock::new();
    ALL.get_or_init(|| TEXT.lines().filter(|l| !l.trim().is_empty()).map(|l| parse(l).unwrap_or_else(|| panic!("synth_sounds.txt: bad line '{l}'"))).collect())
}

/// What synth preset `preset` measured as. None for a name the file doesn't have.
pub fn of(preset: &str) -> Option<SoundFacts> {
    all().iter().find(|x| x.0 == preset).map(|x| x.1.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_has_a_line_for_every_preset_and_no_other() {
        let names: Vec<&str> = all().iter().map(|x| x.0.as_str()).collect();
        assert_eq!(names, instruments::synth::presets::NAMES);
        for (name, f) in all() {
            assert!(f.sounds && f.low <= f.high && !f.tone.is_empty(), "{name}: {f:?}");
            assert_eq!(parse(&line(name, f)).unwrap().1, *f, "{name}: a line reads back as it was written");
        }
    }
}
