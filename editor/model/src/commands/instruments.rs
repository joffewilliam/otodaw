//! `instruments <what the part needs>`: what on this computer can play a part. Installed plugins
//! and their presets come first, then sampled instruments, then the built-in instruments. It only
//! lists what the `Plugins` seam reports, so it works with whatever each user has installed.

use super::*;
use crate::seams::{PluginDesc, SampledDesc};

const MAX_PLUGINS: usize = 10;
const MAX_SAMPLED: usize = 8;
const MAX_BUILT_IN: usize = 3;

/// Words that say nothing about a sound.
const IGNORED: [&str; 12] = ["a", "an", "and", "the", "for", "with", "of", "in", "sound", "sounds", "instrument", "part"];

/// Presets that are starting points or lessons, not sounds.
const NOT_SOUNDS: [&str; 3] = ["template", "tutorial", "init"];

/// Words for the same kind of instrument. A plugin rarely names a preset the way a genre file
/// names its part: "electric piano" is "EP" in one and "Rhodes" in another.
const RELATED: [&[&str]; 17] = [
    &["piano", "key", "grand", "upright", "ep", "rhodes", "wurli", "wurlitzer", "epiano", "clav", "clavisynth"],
    &["electric", "ep", "rhodes", "wurli", "wurlitzer", "epiano"],
    &["organ", "hammond", "key"],
    &["bass", "sub", "reese", "bassline"],
    &["pad", "atmosphere", "ambient", "drone"],
    &["lead", "melody", "solo", "hook"],
    &["pluck", "pizz", "pizzicato", "stab", "stac", "staccato"],
    &["brass", "trumpet", "trombone", "horn", "tuba"],
    &["string", "violin", "viola", "cello", "orchestral"],
    &["woodwind", "wind", "flute", "clarinet", "oboe", "bassoon", "sax", "saxophone", "recorder", "ocarina"],
    &["drum", "kit", "percussion", "kick", "snare", "hat", "hihat", "clap", "bongo", "djembe", "cajon"],
    &["bell", "mallet", "glockenspiel", "vibraphone", "marimba", "xylophone", "kalimba"],
    &["guitar", "strum", "strumstick", "banjo", "ukulele", "nylon"],
    &["choir", "vox", "voice", "vocal", "ooh", "aah"],
    &["fx", "riser", "impact", "sweep", "noise"],
    &["chord", "polysynth", "poly"],
    &["synth", "polysynth"],
];

/// A word without its plural `s`.
fn word(w: &str) -> String {
    let w = w.to_lowercase();
    if w.ends_with("sses") {
        return w[..w.len() - 2].to_string();
    }
    if w.len() > 3 && w.ends_with('s') && !w.ends_with("ss") {
        return w[..w.len() - 1].to_string();
    }
    w
}

/// The words in a name: split at anything that isn't a letter or digit, and at camelCase.
fn words(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut after_lower = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if c.is_uppercase() && after_lower {
                out.push(word(&cur));
                cur.clear();
            }
            cur.push(c);
            after_lower = c.is_lowercase();
        } else {
            if !cur.is_empty() {
                out.push(word(&cur));
                cur.clear();
            }
            after_lower = false;
        }
    }
    if !cur.is_empty() {
        out.push(word(&cur));
    }
    out
}

fn groups_of(w: &str) -> Vec<&'static [&'static str]> {
    RELATED.iter().filter(|g| g.contains(&w)).copied().collect()
}

/// How well `have` fits `want`. An instrument word counts more than a describing word like
/// "warm", so a "Warm" pad doesn't tie with an electric piano when the part needs a warm electric
/// piano.
fn score(want: &[String], have: &[String]) -> u32 {
    want.iter()
        .map(|w| {
            let groups = groups_of(w);
            let exact = have.contains(w);
            match (exact, groups.is_empty()) {
                (true, true) => 1,
                (true, false) => 3,
                (false, _) if groups.iter().any(|g| have.iter().any(|h| g.contains(&h.as_str()))) => 2,
                _ => 0,
            }
        })
        .sum()
}

/// The best rows, best first, name order within a score. Rows under half the best score go.
fn best(mut rows: Vec<(u32, String)>, max: usize) -> Vec<String> {
    rows.retain(|r| r.0 > 0);
    rows.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let top = rows.first().map(|r| r.0).unwrap_or(0);
    rows.into_iter().filter(|r| r.0 * 2 >= top).take(max).map(|r| format!("  {}", r.1)).collect()
}

fn plugin_cmd(plugin: &str, preset: Option<&str>) -> String {
    match preset {
        Some(p) => format!("track set <track> instrument=plugin:\"{plugin}\" preset=\"{p}\""),
        None => format!("track set <track> instrument=plugin:\"{plugin}\""),
    }
}

/// Plugins with a matching preset or name, and the names of those with no preset list.
fn search_plugins(s: &Session, want: &[String]) -> (Vec<String>, Vec<String>) {
    let mut list: Vec<PluginDesc> = s.plugins.borrow_mut().list().unwrap_or_default();
    list.retain(|d| d.kind == "instrument" && !d.name.to_lowercase().starts_with("sfizz"));
    list.sort_by_key(|d| d.format != "vst3");
    let mut seen: Vec<String> = vec![];
    let mut rows = vec![];
    let mut unlisted = vec![];
    for d in list {
        if seen.contains(&d.name) {
            continue;
        }
        seen.push(d.name.clone());
        let own = words(&format!("{} {}", d.name, d.category));
        let presets = s.plugins.borrow_mut().presets(&d.id).unwrap_or_default();
        if presets.is_empty() {
            let n = score(want, &own);
            if n > 0 {
                rows.push((n, plugin_cmd(&d.name, None)));
            } else {
                unlisted.push(d.name.clone());
            }
            continue;
        }
        for p in &presets {
            let mut have = words(p);
            if have.iter().any(|w| NOT_SOUNDS.contains(&w.as_str())) {
                continue;
            }
            have.extend(own.iter().cloned());
            rows.push((score(want, &have), plugin_cmd(&d.name, Some(p))));
        }
    }
    (best(rows, MAX_PLUGINS), unlisted)
}

fn sampled_row(want: &[String], d: &SampledDesc) -> (u32, String) {
    let have = words(&format!("{} {}", d.name, d.about));
    let mut what: Vec<&str> = vec![&d.name];
    if !d.about.is_empty() {
        what.push(&d.about);
    }
    let keys = format!("MIDI notes {}", d.keys);
    if !d.keys.is_empty() {
        what.push(&keys);
    }
    (score(want, &have), format!("{}: {}", what.join(", "), plugin_cmd(&d.plugin, Some(&d.name))))
}

fn search_built_in(want: &[String]) -> Vec<String> {
    let mut rows: Vec<(u32, String)> = crate::builtin::presets("synth")
        .into_iter()
        .map(|p| {
            let mut have = words(p);
            have.push("synth".into());
            (score(want, &have), format!("track set <track> instrument=synth preset=\"{p}\""))
        })
        .collect();
    rows.push((score(want, &words("drum kit percussion")), "track set <track> instrument=drums".into()));
    rows.push((score(want, &words("sampler sample one shot")), "track set <track> instrument=sampler sample=<sample>".into()));
    best(rows, MAX_BUILT_IN)
}

fn or_none(mut rows: Vec<String>) -> Vec<String> {
    if rows.is_empty() {
        rows.push("  none".into());
    }
    rows
}

pub(super) fn c_instruments(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let want: Vec<String> = words(&a.join(" ")).into_iter().filter(|w| !IGNORED.contains(&w.as_str())).collect();
    if want.is_empty() {
        return bad("say what the part needs, like: instruments warm electric piano");
    }
    let (plugins, unlisted) = search_plugins(s, &want);
    let sampled: Vec<SampledDesc> = s.plugins.borrow_mut().sampled().unwrap_or_default();
    let sampled = best(sampled.iter().map(|d| sampled_row(&want, d)).collect(), MAX_SAMPLED);
    let mut out = vec!["Plugins:".to_string()];
    out.extend(or_none(plugins));
    if !unlisted.is_empty() {
        out.push(format!("Other instrument plugins with no preset list. They may be silent until the user picks a sound in the plugin's window: {}", unlisted.join(", ")));
    }
    out.push("Sampled instruments:".into());
    out.extend(or_none(sampled));
    out.push("Built-in, only if nothing above fits. Say why in done:".into());
    out.extend(or_none(search_built_in(&want)));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(text: &str) -> Vec<String> {
        words(text)
    }

    #[test]
    fn names_split_into_words() {
        assert_eq!(w("Keys/EP Dream"), ["key", "ep", "dream"]);
        assert_eq!(w("trumpet_stac"), ["trumpet", "stac"]);
        assert_eq!(w("WarmPads"), ["warm", "pad"]);
        assert_eq!(w("Bass Basses"), ["bass", "bass"]);
    }

    #[test]
    fn a_short_word_is_not_found_inside_another() {
        assert_eq!(score(&w("ep"), &w("Deep Step")), 0);
        assert!(score(&w("ep"), &w("Keys/EP")) > 0);
    }

    #[test]
    fn the_instrument_counts_more_than_the_description() {
        let want = w("warm electric piano");
        let ep = score(&want, &w("Keys/Mellow EP"));
        let pad = score(&want, &w("Pads/Warm Thing"));
        assert!(ep >= pad * 2, "{ep} {pad}");
        assert!(score(&want, &w("Keys/Warm EP")) > ep);
    }

    #[test]
    fn weak_matches_are_dropped_and_the_best_come_first() {
        let rows = vec![(1, "c".to_string()), (4, "b".to_string()), (5, "a".to_string()), (0, "d".to_string())];
        assert_eq!(best(rows, 10), ["  a", "  b"]);
    }
}
