//! `instruments <what the part needs>`: what on this computer can play a part. Installed plugins
//! and their presets come first, then sampled instruments, then the built-in instruments. It only
//! lists what the `Plugins` seam reports, so it works with whatever each user has installed.

use super::*;
use crate::seams::{PluginDesc, SampledDesc, SoundFacts};

const MAX_PLUGINS: usize = 10;
const MAX_SAMPLED: usize = 8;
const MAX_BUILT_IN: usize = 3;
const MAX_PER_INSTRUMENT: usize = 3;
/// How long one section of a search may spend testing sounds. Agents' tool calls time out.
const TEST_TIME: std::time::Duration = std::time::Duration::from_secs(15);

/// Words that say nothing about a sound.
const IGNORED: [&str; 12] = ["a", "an", "and", "the", "for", "with", "of", "in", "sound", "sounds", "instrument", "part"];

/// Presets that are starting points or lessons, not sounds.
const NOT_SOUNDS: [&str; 3] = ["template", "tutorial", "init"];

/// A preset that is a starting point or a lesson, not a sound a search offers.
pub fn not_a_sound(preset: &str) -> bool {
    words(preset).iter().any(|w| NOT_SOUNDS.contains(&w.as_str()))
}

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

/// One search result.
struct Row {
    score: u32,
    text: String,
    /// The plugin and preset to test, or None for a built-in instrument.
    test: Option<(String, Option<String>)>,
}

/// Rows that fit, best first, name order within a score. Rows under half the best score go.
fn ranked(mut rows: Vec<Row>) -> Vec<Row> {
    rows.retain(|r| r.score > 0);
    // the shortest name first: `Violins - Long` is the plain form of `Violins - Long Flautando`
    rows.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.text.len().cmp(&b.text.len())).then_with(|| a.text.cmp(&b.text)));
    let top = rows.first().map(|r| r.score).unwrap_or(0);
    rows.retain(|r| r.score * 2 >= top);
    rows
}

/// At most a few articulations of one instrument, so one instrument doesn't fill the results:
/// `Violins 1 - Long` and `Violins 1 - Short` are one instrument played two ways.
fn few_of_each(rows: Vec<Row>) -> Vec<Row> {
    let mut seen: std::collections::HashMap<String, usize> = Default::default();
    rows.into_iter()
        .filter(|r| {
            let Some((_, Some(preset))) = &r.test else { return true };
            let Some((instrument, _)) = preset.rsplit_once(" - ") else { return true };
            let n = seen.entry(instrument.to_lowercase()).or_default();
            *n += 1;
            *n <= MAX_PER_INSTRUMENT
        })
        .collect()
}

fn facts_text(f: &SoundFacts) -> String {
    format!(
        "{}, {}, attack {} ms, plays notes {}-{}",
        f.tone,
        if f.sustains { "sustains" } else { "fades" },
        f.attack_ms,
        f.low,
        f.high
    )
}

/// What a search found, and whether it ran out of time before testing every sound.
#[derive(Default)]
struct Found {
    rows: Vec<String>,
    cut_short: bool,
}

/// The first `max` rows that play. Each is tested with a real note. A silent one is left out, and
/// so is one that plays the same audio as a row already shown. Results of tests are kept, so a
/// search that runs out of time gets further the next time.
fn playing(s: &Session, rows: Vec<Row>, max: usize) -> Found {
    let mut out = Found::default();
    let mut heard = std::collections::HashSet::new();
    let t0 = std::time::Instant::now();
    for r in rows.into_iter().take(max * 3) {
        if out.rows.len() == max {
            break;
        }
        if t0.elapsed() > TEST_TIME {
            out.cut_short = true;
            break;
        }
        let facts = match &r.test {
            // a sound that fails to load is no more use than a silent one
            Some((id, preset)) => match s.plugins.borrow_mut().check_sound(id, preset.as_deref()) {
                Ok(f) => f,
                Err(_) => continue,
            },
            None => None,
        };
        match facts {
            Some(f) if !f.sounds => {}
            Some(f) if !heard.insert((r.test.as_ref().map(|t| t.0.clone()), f.fingerprint.clone())) => {}
            Some(f) => out.rows.push(format!("  {} ({})", r.text, facts_text(&f))),
            None => out.rows.push(format!("  {}", r.text)),
        }
    }
    out
}

fn plugin_cmd(plugin: &str, preset: Option<&str>) -> String {
    match preset {
        Some(p) => format!("track set <track> instrument=plugin:\"{plugin}\" preset=\"{p}\""),
        None => format!("track set <track> instrument=plugin:\"{plugin}\""),
    }
}

/// Plugins with a matching preset or name, and the other plugins with no preset list.
fn search_plugins(s: &Session, want: &[String]) -> (Found, Vec<PluginDesc>) {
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
                rows.push(Row { score: n, text: plugin_cmd(&d.name, None), test: Some((d.id.clone(), None)) });
            } else {
                unlisted.push(d.clone());
            }
            continue;
        }
        for p in &presets {
            let mut have = words(p);
            if have.iter().any(|w| NOT_SOUNDS.contains(&w.as_str())) {
                continue;
            }
            have.extend(own.iter().cloned());
            rows.push(Row { score: score(want, &have), text: plugin_cmd(&d.name, Some(p)), test: Some((d.id.clone(), Some(p.clone()))) });
        }
    }
    (playing(s, few_of_each(ranked(rows)), MAX_PLUGINS), unlisted)
}

fn sampled_row(want: &[String], d: &SampledDesc) -> Row {
    let have = words(&format!("{} {}", d.name, d.about));
    let mut what: Vec<&str> = vec![&d.name];
    if !d.about.is_empty() {
        what.push(&d.about);
    }
    let keys = format!("MIDI notes {}", d.keys);
    if !d.keys.is_empty() {
        what.push(&keys);
    }
    Row { score: score(want, &have), text: format!("{}: {}", what.join(", "), plugin_cmd(&d.plugin, Some(&d.name))), test: Some((d.plugin_id.clone(), Some(d.name.clone()))) }
}

fn search_built_in(want: &[String]) -> Vec<String> {
    let mut rows: Vec<Row> = crate::builtin::presets("synth")
        .into_iter()
        .map(|p| {
            let mut have = words(p);
            have.push("synth".into());
            Row { score: score(want, &have), text: format!("track set <track> instrument=synth preset=\"{p}\""), test: None }
        })
        .collect();
    rows.push(Row { score: score(want, &words("drum kit percussion")), text: "track set <track> instrument=drums".into(), test: None });
    rows.push(Row { score: score(want, &words("sampler sample one shot")), text: "track set <track> instrument=sampler sample=<sample>".into(), test: None });
    ranked(rows).into_iter().take(MAX_BUILT_IN).map(|r| format!("  {}", r.text)).collect()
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
    let sampled = playing(s, ranked(sampled.iter().map(|d| sampled_row(&want, d)).collect()), MAX_SAMPLED);
    let mut cut_short = plugins.cut_short || sampled.cut_short;
    let mut out = vec!["Plugins:".to_string()];
    out.extend(or_none(plugins.rows));
    let defaults: Vec<Row> = unlisted.iter().map(|d| Row { score: 1, text: plugin_cmd(&d.name, None), test: Some((d.id.clone(), None)) }).collect();
    let defaults = playing(s, defaults, unlisted.len());
    cut_short |= defaults.cut_short;
    if !defaults.rows.is_empty() {
        out.push("Other plugins, their default sound only:".into());
        out.extend(defaults.rows);
    }
    out.push("Sampled instruments:".into());
    out.extend(or_none(sampled.rows));
    out.push("Built-in, only if nothing above fits. Say why in done:".into());
    out.extend(or_none(search_built_in(&want)));
    if cut_short {
        out.push("Some sounds aren't tested yet. Run the same search again for more.".into());
    }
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
        let row = |score, text: &str| Row { score, text: text.into(), test: None };
        let rows = vec![row(1, "c"), row(4, "b"), row(5, "a"), row(0, "d")];
        let got: Vec<String> = ranked(rows).into_iter().map(|r| r.text).collect();
        assert_eq!(got, ["a", "b"]);
    }
}
