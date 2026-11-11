//! The built-in instruments a user loads by a plain name (`track set <t> instrument="Grand
//! piano"`): the instrument files (`instfile.rs`) and the generated instruments. One list, so the
//! name lookup, the `instruments` search and the instrument picker treat both kinds alike.
//!
//! To add a generated instrument, give it an entry in `builtin::GENERATED`: the id its song table
//! has, a name, a family, search words, its keys. Nothing else here, in the commands or in the
//! picker changes.

use crate::instfile::{self, Def, Kind};
use crate::settings::Settings;
use std::sync::Arc;

/// One instrument with a name.
#[derive(Clone, Debug)]
pub struct Named {
    /// The `id` of its `[plugins.<key>]` table in a song (`format = "builtin"`).
    pub plugin_id: String,
    /// The name a user sees and loads it by.
    pub name: String,
    /// Lower case: `piano`, `strings`, `drums`.
    pub family: String,
    /// More words a search finds it by.
    pub words: Vec<String>,
    /// General MIDI programs it stands for, 0 to 127.
    pub programs: Vec<u8>,
    /// A drum kit: each key is its own sound.
    pub kit: bool,
    /// The keys it plays, as text: `A0-C8`, or a kit's keys with their names.
    pub keys: String,
    /// The instrument file, for one that is a file.
    pub file: Option<Arc<Def>>,
}

impl Named {
    pub fn of_file(d: &Arc<Def>) -> Named {
        Named { plugin_id: d.plugin_id(), name: d.name.clone(), family: d.family.clone(), words: d.words.clone(), programs: d.programs.clone(), kit: d.kind == Kind::Kit, keys: d.keys_text(), file: Some(d.clone()) }
    }

    /// The command that loads it on `track`.
    pub fn load_command(&self, track: &str) -> String {
        format!("track set {track} instrument=\"{}\"", self.name)
    }
}

/// The generated instruments (devices that make their sound, no audio files): one `Named` for
/// each entry of `builtin::GENERATED`, with `file: None`.
pub fn generated() -> Vec<Named> {
    crate::builtin::GENERATED
        .iter()
        .map(|g| Named {
            plugin_id: g.id.to_string(),
            name: g.name.to_string(),
            family: g.family.to_string(),
            words: g.words.iter().map(|w| w.to_string()).collect(),
            programs: g.programs.to_vec(),
            kit: false,
            keys: format!("{}-{}", instfile::key_name(g.range.0), instfile::key_name(g.range.1)),
            file: None,
        })
        .collect()
}

fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// Letters changed, added or left out to get from `a` to `b`.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut prev = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let cur = row[j];
            row[j] = if a[i - 1] == b[j - 1] { prev } else { 1 + prev.min(row[j]).min(row[j - 1]) };
            prev = cur;
        }
    }
    row[b.len()]
}

/// The named instruments, in name order.
#[derive(Clone, Debug, Default)]
pub struct List {
    pub items: Vec<Named>,
}

impl List {
    /// Instrument files first, then the generated ones; a name an earlier one has is left out.
    pub fn new(files: &[Arc<Def>], generated: Vec<Named>) -> List {
        let mut items: Vec<Named> = files.iter().map(Named::of_file).collect();
        for g in generated {
            if !items.iter().any(|o| o.plugin_id == g.plugin_id || plain(&o.name) == plain(&g.name)) {
                items.push(g);
            }
        }
        items.sort_by_key(|a| plain(&a.name));
        List { items }
    }

    /// The instrument a song's plugin id names.
    pub fn of_plugin(&self, plugin_id: &str) -> Option<&Named> {
        self.items.iter().find(|n| n.plugin_id == plugin_id)
    }

    /// The instrument with this name, any case (or the id of an instrument file).
    pub fn exact(&self, text: &str) -> Option<&Named> {
        let t = plain(text);
        self.items.iter().find(|n| plain(&n.name) == t || n.file.as_ref().is_some_and(|d| d.id == t))
    }

    /// Names close to `text`: they share a word, or a word is a letter or two off.
    pub fn close(&self, text: &str) -> Vec<String> {
        let t = plain(text);
        let ws: Vec<&str> = t.split(' ').filter(|w| w.len() >= 2).collect();
        let near = |d: &Named| {
            let name = plain(&d.name);
            if name.contains(&t) || distance(&name, &t) <= 2 {
                return true;
            }
            let hit = name.split(' ').chain([d.family.as_str()]).any(|n| ws.iter().any(|w| n.starts_with(w) || w.starts_with(n) && n.len() >= 3 || (w.len() >= 4 && distance(n, w) <= 2)));
            hit
        };
        self.items.iter().filter(|d| near(d)).map(|d| format!("\"{}\"", d.name)).take(8).collect()
    }

    /// Find an instrument by the name a user typed: the whole name, or a start only one name
    /// has. The error says what is close.
    pub fn find(&self, text: &str) -> Result<&Named, String> {
        if let Some(d) = self.exact(text) {
            return Ok(d);
        }
        let t = plain(text);
        let starts: Vec<&Named> = if t.is_empty() { vec![] } else { self.items.iter().filter(|d| plain(&d.name).starts_with(&t)).collect() };
        match starts.as_slice() {
            [one] => Ok(one),
            [] => {
                let close = self.close(text);
                Err(if close.is_empty() {
                    format!("no instrument '{text}'; instruments <words> lists the ones that fit")
                } else {
                    format!("no instrument '{text}'; close: {}", close.join(", "))
                })
            }
            many => Err(format!("'{text}' is the start of {} instruments: {}; give more of the name", many.len(), many.iter().take(8).map(|d| format!("\"{}\"", d.name)).collect::<Vec<_>>().join(", "))),
        }
    }

    /// The family names, in name order, each with its instruments.
    pub fn by_family(&self) -> Vec<(String, Vec<&Named>)> {
        let mut out: Vec<(String, Vec<&Named>)> = vec![];
        for d in &self.items {
            match out.iter_mut().find(|f| f.0 == d.family) {
                Some(f) => f.1.push(d),
                None => out.push((d.family.clone(), vec![d])),
            }
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }
}

/// Lowest and highest base octave of a note clip.
const OCTAVES: (i64, i64) = (-1, 8);

/// The base octave of notes written without one on an instrument that plays the keys `range`,
/// in `key`: the octave (the key's first degree and the eleven semitones above it) whose middle
/// is nearest the middle of the range; of two equally near, the lower. It depends on the
/// instrument and the key alone, so degree 1 is the same pitch in every clip of a track.
pub fn octave_in_range(range: (u8, u8), key: &str) -> Option<i64> {
    let key = crate::roll::Key::parse(key).ok()?;
    let first = crate::roll::Pitch { degree: 1, alter: 0, octave: 0, explicit: false };
    // twice the distance between the two middles, to stay in whole numbers
    (OCTAVES.0..=OCTAVES.1).min_by_key(|o| (2 * key.midi(&first, *o) + 11 - range.0 as i64 - range.1 as i64).abs())
}

/// The base octave a new note clip or pattern part gets on a track that plays plugin `plugin_id`
/// when the command gives none. A pitched instrument file or a generated instrument:
/// `octave_in_range` of its range. None for everything else (the synth, the drums, the sampler, a
/// kit, a plugin, an instrument that isn't installed): those keep octave 1.
pub fn default_octave(settings: &Settings, plugin_id: &str, key: &str) -> Option<i64> {
    if let Some(g) = crate::builtin::generated(plugin_id) {
        return octave_in_range(g.range, key);
    }
    let lib = instfile::library_in(settings);
    let def = lib.of_plugin(plugin_id)?;
    if def.kind != Kind::Pitched {
        return None;
    }
    octave_in_range(def.range, key)
}

/// The named instruments a session with these settings has.
pub fn list_in(settings: &Settings) -> List {
    List::new(&instfile::library_in(settings).defs, generated())
}

/// The named instruments of this program (`instfile::library`).
pub fn list() -> List {
    List::new(&instfile::library().defs, generated())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn list(names: &[&str]) -> List {
        let defs: Vec<Arc<Def>> = names
            .iter()
            .map(|n| {
                let id = n.to_lowercase().replace(' ', "_");
                let text = format!("name = \"{n}\"\nfamily = \"{}\"\nkind = \"pitched\"\nlicence = \"CC0-1.0\"\n[[zones]]\nfile = \"a.wav\"\nroot = 60\n", n.split(' ').next_back().unwrap());
                Arc::new(instfile::parse(&text, Path::new(&id)).unwrap())
            })
            .collect();
        List::new(&defs, vec![])
    }

    #[test]
    fn an_instrument_is_found_by_name_by_start_and_close_names_are_offered() {
        let l = list(&["Grand piano", "Grand organ", "Electric piano", "Trombone"]);
        assert_eq!(l.find("grand PIANO").unwrap().plugin_id, "builtin:inst:grand_piano");
        assert_eq!(l.find("  Grand   piano ").unwrap().name, "Grand piano");
        assert_eq!(l.find("electric_piano").unwrap().name, "Electric piano");
        assert_eq!(l.find("tromb").unwrap().name, "Trombone");
        assert_eq!(l.find("Grand p").unwrap().name, "Grand piano");
        assert_eq!(l.find("grand").unwrap_err(), "'grand' is the start of 2 instruments: \"Grand organ\", \"Grand piano\"; give more of the name");
        assert_eq!(l.find("piano").unwrap_err(), "no instrument 'piano'; close: \"Electric piano\", \"Grand piano\"");
        assert_eq!(l.find("trombon e").unwrap_err(), "no instrument 'trombon e'; close: \"Trombone\"");
        assert_eq!(l.find("grand pino").unwrap_err(), "no instrument 'grand pino'; close: \"Electric piano\", \"Grand organ\", \"Grand piano\"");
        assert_eq!(l.find("zither").unwrap_err(), "no instrument 'zither'; instruments <words> lists the ones that fit");
        assert!(l.find("").is_err());
    }

    #[test]
    fn notes_without_an_octave_get_the_octave_in_the_middle_of_the_range() {
        // the trombone, A#1-F4: C3 to B3 is its middle octave in C, G2 to F#3 in G
        assert_eq!(octave_in_range((34, 65), "C major"), Some(3));
        assert_eq!(octave_in_range((34, 65), "G major"), Some(2));
        assert_eq!(octave_in_range((34, 65), "A minor"), Some(2));
        // a grand piano, a piccolo, a tuba, one key
        assert_eq!(octave_in_range((21, 108), "C major"), Some(4));
        assert_eq!(octave_in_range((74, 105), "C major"), Some(6));
        assert_eq!(octave_in_range((26, 58), "C major"), Some(2));
        assert_eq!(octave_in_range((60, 60), "C major"), Some(4));
        // equally near two octaves: the lower
        assert_eq!(octave_in_range((50, 69), "C major"), Some(3));
        assert_eq!(octave_in_range((34, 65), "no key"), None);
    }

    #[test]
    fn a_generated_instrument_joins_the_list_and_is_found_the_same_way() {
        let mut l = list(&["Grand piano", "Trombone"]);
        let g = Named { plugin_id: "builtin:gen:marimba".into(), name: "Marimba".into(), family: "mallets".into(), words: vec!["wood".into()], programs: vec![12], kit: false, keys: "C2-C7".into(), file: None };
        // a second one with a name that is taken is left out
        let clash = Named { plugin_id: "builtin:gen:trombone".into(), name: "trombone".into(), ..g.clone() };
        l = List::new(&l.items.iter().filter_map(|n| n.file.clone()).collect::<Vec<_>>(), vec![g, clash]);
        assert_eq!(l.items.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Grand piano", "Marimba", "Trombone"]);
        assert_eq!(l.find("marim").unwrap().plugin_id, "builtin:gen:marimba");
        assert_eq!(l.find("Trombone").unwrap().plugin_id, "builtin:inst:trombone");
        assert_eq!(l.find("marimba").unwrap().load_command("keys"), "track set keys instrument=\"Marimba\"");
        assert_eq!(l.by_family().iter().map(|f| (f.0.as_str(), f.1.len())).collect::<Vec<_>>(), [("mallets", 1), ("piano", 1), ("trombone", 1)]);
    }
}
