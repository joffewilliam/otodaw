//! "What you have": the part of the agent's instructions that lists everything the editor gives
//! it to make a song sound good, each with what it is for in the music and the guide topic that
//! covers it.
//!
//! The text is built when it is asked for, from the program's own lists, so it can't name what
//! the program lacks or leave out what it has:
//! - the recorded instruments are counted from the instrument folders of this computer;
//! - the generated instruments, the synth's presets and the effects come from their registries
//!   (`builtin::GENERATED`, `builtin::preset_groups`, `fx::EFFECTS`);
//! - samples and plugins differ on every computer, so their lines say where they come from and
//!   which command lists them, and name no count.
//!
//! The tests fail when an effect has no row in `EFFECT_USES`, and when a guide topic is named
//! nowhere in the instructions (see `guide::tests`).

use super::guide;
use crate::settings::Settings;
use music_model::{builtin, instfile};
use std::collections::BTreeMap;

/// What each effect is for: (the use, what it does for the song, the effects). Every effect of
/// `fx::EFFECTS` is in exactly one row.
pub const EFFECT_USES: &[(&str, &str, &[&str])] = &[
    ("Space", "puts the parts in one room, near or far. On a return track, with a send from each part", &["reverb", "plate", "convolution", "delay"]),
    ("Level", "holds a part steady, tightens a group, shapes a hit", &["comp", "multiband", "ott", "limiter", "gate", "transient", "clip", "gain"]),
    ("Tone", "gives each part its own range and character", &["eq", "filter", "sat", "drive", "tape", "crush"]),
    ("Movement", "keeps a held sound alive", &["chorus", "flanger", "phaser", "tremolo", "autopan", "stepgate"]),
    ("Stereo", "puts supporting parts wide and keeps kick, bass and the main line in the middle", &["width", "midside"]),
    ("Pitch and voice", "tunes a vocal, shifts a sound, makes a pad speak", &["pitchfix", "pitch", "vocoder"]),
    ("Bands and meters", "splits a sound into bands, shows its spectrum", &["splitter", "spectrum"]),
];

/// The families of the recorded instruments with their counts, the largest first: `strings 14,
/// woodwind 10`. Drum kits are counted apart.
fn recorded(s: &Settings) -> (usize, usize, String) {
    let mut folders = vec![s.code.join(instfile::FOLDER)];
    for f in &s.instrument_folders {
        if !folders.contains(f) {
            folders.push(f.clone());
        }
    }
    let lib = instfile::library_of(&folders);
    let mut by_family: BTreeMap<String, usize> = BTreeMap::new();
    let (mut pitched, mut kits) = (0, 0);
    for d in &lib.defs {
        if matches!(d.kind, instfile::Kind::Pitched) {
            pitched += 1;
            *by_family.entry(d.family.clone()).or_default() += 1;
        } else {
            kits += 1;
        }
    }
    let mut fams: Vec<(String, usize)> = by_family.into_iter().collect();
    fams.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    (pitched, kits, fams.iter().map(|(f, n)| format!("{f} {n}")).collect::<Vec<_>>().join(", "))
}

/// The "What you have" text for these settings.
pub fn text(s: &Settings) -> String {
    let mut t = String::from(
        "## What you have\n\n\
         Everything here is for making the song sound good, and a finished song uses most of it. \
         Each line names the topic of the guide to read first.\n\nSounds:\n",
    );
    let (pitched, kits, families) = recorded(s);
    if pitched + kits > 0 {
        t.push_str(&format!(
            "- Recorded instruments: {pitched} pitched ({families}) and {kits} drum kits. instruments <words> searches them by how \
             they sound and gives each one's range, its attack and whether it holds or fades (guide topic sounds).\n"
        ));
    } else {
        t.push_str("- Recorded instruments: instruments <words> lists the ones on this computer (guide topic sounds).\n");
    }
    let generated: Vec<&str> = builtin::GENERATED.iter().map(|g| g.word).collect();
    t.push_str(&format!(
        "- Generated instruments: {}. Use one when the part needs what a recording can't do, such as a harder mallet or other \
         drawbars (guide topic sounds).\n",
        generated.join(", ")
    ));
    let groups = builtin::preset_groups("synth");
    let presets: usize = groups.iter().map(|g| g.1.len()).sum();
    let group_text: Vec<String> = groups.iter().map(|(g, p)| format!("{} {}", g.to_lowercase(), p.len())).collect();
    t.push_str(&format!(
        "- The synth: three oscillators with wavetables, FM and unison, a sub and noise, two filters, three envelopes, two LFOs and mod \
         slots. {presets} presets ({}) to start from, or build a sound from nothing. A preset is a start: shape it for this song \
         (guide topics synth, synth_recipes and synth_drums).\n",
        group_text.join(", ")
    ));
    t.push_str(
        "- Samples: the library scanned from this computer's sample folders (Settings): one-shot drums, loops, vocal phrases, textures, \
         impacts. find <words> searches it by how each sample measures and says how many fit (guide topic samples). Cut a loop into \
         slices and play them as notes (guide topic slices). Stretch, warp and transpose audio (guide topic audio_clips).\n\
         - Plugins: the VST3 and CLAP instruments and effects the scan found on this computer. plugins lists them, and instruments \
         <words> lists their presets beside the built-in sounds (guide topic sounds).\n\
         - Several instruments under one part, key splits and the arpeggiator (guide topic layers).\n\
         - A recorded vocal: tuning and mixing (guide topic vocals).\n",
    );
    if crate::word_bank::available(s) {
        t.push_str("- New vocal lines from single recorded words (guide topic word_bank).\n");
    }
    t.push_str("\nEffects (guide topics effects and effect_types; fx list prints every setting):\n");
    for (name, what, effects) in EFFECT_USES {
        t.push_str(&format!("- {name}: {}. {}.\n", effects.join(", "), capital(what)));
    }
    t.push_str(
        "- sidechain ducks one part when another hits, so kick and bass don't cover each other.\n\
         \nMixer and movement:\n\
         - Groups, returns and sends, pan, width, freeze and bounce (guide topic tracks). How to balance, eq by role and place parts in a \
         room (guide topic mixing).\n\
         - Automation moves any fader, pan, send, effect setting or instrument control over time, as drawn lines, LFOs or clips you can \
         place again: sweeps, swells, rides, throws (guide topic automation).\n\
         \nNotes and time:\n\
         - Note text with velocity, pan, fine pitch, slides, chords as voices, swing and accents (guide topic notes). Parts that develop \
         (guide topic writing).\n\
         - Chords by name with smooth voices, and a check of the harmony (guide topic chords).\n\
         - Edits on written notes: legato, humanize, strum, arpeggio, quantize, single notes, and mod wheel and pressure lanes (guide \
         topic roll).\n\
         - Drum steps with a velocity on each hit (guide topics patterns and named_patterns).\n\
         - Clips: copy, change, split, loop (guide topic clips). Entries, builds, fills and transitions (guide topic arranging).\n\
         - Tempo and time signature changes, sections and a key for each section (guide topic song). What a genre needs (guide topic \
         genres). A riddim song (guide topic riddim).\n\
         \nMeasuring:\n\
         - levels, render and measure stand in for hearing (guide topics levels and render). What a line about the key means (guide \
         topic key). What done checks (guide topic done). When a batch fails (guide topic running).\n\
         \nA finished song has all of these, each for its musical reason:\n\
         - Space: reverb or delay on return tracks, so the parts sound like they are in one room and some are nearer than others.\n\
         - Levels under control: faders set first, then compression only where a part jumps or a group needs to hold together.\n\
         - Eq by role: each part cut below its own lowest note, and room made where two parts cover each other.\n\
         - Movement: automation that makes sections rise, fall and lead into each other.\n\
         - Sounds shaped for this song: the envelope, the brightness, how it answers velocity.\n\
         A dry mix of presets as loaded is not finished. Don't add any of these to get past a check: add what the part needs and \
         measure what it did.",
    );
    t
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// The topics a text names: the names after each "guide topic" or "guide topics", as far as the
/// list goes (`guide topics synth, synth_recipes and synth_drums`).
#[cfg(test)]
pub fn topics_named(text: &str) -> Vec<String> {
    let mut out = vec![];
    for (i, _) in text.match_indices("guide topic") {
        let rest = &text[i + "guide topic".len()..];
        let rest = rest.strip_prefix('s').unwrap_or(rest);
        let list: String = rest.chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_' || *c == ',' || c.is_whitespace()).collect();
        for word in list.split(|c: char| c == ',' || c.is_whitespace()).filter(|w| !w.is_empty() && *w != "and") {
            out.push(word.to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use music_model::fx;
    use std::path::Path;

    fn settings(tag: &str, code: Option<&Path>, word_bank: bool) -> (Settings, std::path::PathBuf) {
        let d = std::env::temp_dir().join(format!("inventory_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        if word_bank {
            std::fs::create_dir_all(d.join("word_bank_venv")).unwrap();
        }
        let mut s = Settings::load_from(&d.join("none.toml"), &d).unwrap();
        s.tools = d.clone();
        if let Some(c) = code {
            s.code = c.to_path_buf();
        }
        (s, d)
    }

    /// An effect added to the program has to be given a use here, or the agents never learn of it.
    #[test]
    fn every_effect_has_one_use() {
        let listed: Vec<&str> = EFFECT_USES.iter().flat_map(|r| r.2.iter().copied()).collect();
        for k in fx::EFFECTS {
            assert_eq!(listed.iter().filter(|n| **n == k.name).count(), 1, "the effect '{}' must be in exactly one row of EFFECT_USES", k.name);
        }
        for n in &listed {
            assert!(fx::kind(n).is_some(), "EFFECT_USES names '{n}', which is not an effect");
        }
        let (s, d) = settings("fx", None, false);
        let t = text(&s);
        for k in fx::EFFECTS {
            assert!(t.contains(k.name), "the text lacks the effect {}", k.name);
        }
        let _ = std::fs::remove_dir_all(d);
    }

    /// The counts are what the instrument folders hold, the generated instruments and the synth's
    /// presets what the program has.
    #[test]
    fn the_sounds_are_counted_from_what_is_there() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let (s, d) = settings("sounds", Some(&repo), false);
        let t = text(&s);
        // `cargo test -p music-editor-core --lib inventory -- --nocapture` shows the text as an agent gets it
        println!("{t}");
        let (mut pitched, mut kits) = (0, 0);
        let mut families = std::collections::BTreeSet::new();
        for e in std::fs::read_dir(repo.join("instruments")).into_iter().flatten().flatten() {
            let Ok(file) = std::fs::read_to_string(e.path().join("instrument.toml")) else { continue };
            let def: toml::Table = toml::from_str(&file).unwrap();
            if def.get("kind").and_then(|k| k.as_str()) == Some("kit") {
                kits += 1;
            } else {
                pitched += 1;
                families.insert(def["family"].as_str().unwrap().to_string());
            }
        }
        // instruments/ is built by tools/music/build_instruments.py and not committed
        if pitched + kits == 0 {
            use std::io::Write;
            let _ = writeln!(std::io::stderr(), "SKIPPED the recorded instrument counts: none are built in instruments/");
        } else {
            assert!(pitched > 50 && kits > 3, "{pitched} pitched, {kits} kits");
            assert!(t.contains(&format!("Recorded instruments: {pitched} pitched (")) && t.contains(&format!(") and {kits} drum kits.")), "{t}");
            for f in families {
                assert!(t.contains(&format!("{f} ")), "the text lacks the family {f}");
            }
        }
        for g in builtin::GENERATED {
            assert!(t.contains(g.word), "the text lacks {}", g.word);
        }
        assert!(t.contains(&format!("{} presets (bass ", builtin::presets("synth").len())), "{t}");
        let _ = std::fs::remove_dir_all(d);
        // a computer with no instrument folder gets no made-up count
        let (s, d) = settings("none", None, false);
        assert!(text(&s).contains("Recorded instruments: instruments <words> lists the ones on this computer"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn it_names_only_topics_that_exist_and_hides_the_word_bank_where_it_is_off() {
        let (off, d) = settings("wb_off", None, false);
        let t = text(&off);
        let have = guide::topics(&off);
        let named = topics_named(&t);
        assert!(named.len() > 25, "{named:?}");
        for n in &named {
            assert!(have.contains(n), "the text names the topic '{n}', which the guide lacks");
        }
        assert!(!t.contains("word_bank") && !t.contains("recorded words"));
        assert!(t.chars().count() <= 4500, "the text has {} characters", t.chars().count());
        let _ = std::fs::remove_dir_all(d);
        let (on, d) = settings("wb_on", None, true);
        assert!(topics_named(&text(&on)).contains(&"word_bank".to_string()));
        let _ = std::fs::remove_dir_all(d);
        assert_eq!(topics_named("the (guide topics synth, synth_recipes and\n synth_drums). Then guide topic key."), ["synth", "synth_recipes", "synth_drums", "key"]);
    }
}
