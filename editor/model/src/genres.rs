//! Genre files. Some ship with the editor. For any other genre, the agent researches it and
//! writes its own into the `Genres` folder in the projects folder. A shipped file wins.
use std::path::{Path, PathBuf};

pub const FOLDER: &str = "Genres";

/// Sections a genre file has to fill in.
const REQUIRED: [&str; 9] = ["drums", "bass", "harmony", "melody", "layers", "arrangement", "mix", "rules", "sources"];

/// Lower-case letters, digits and `_`, so an id can't leave the genre folders.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The file for `id`: the shipped one if there is one, else the one in `own`.
pub fn file_in(built_in: &Path, own: &Path, id: &str) -> PathBuf {
    let shipped = built_in.join(format!("{id}.toml"));
    let mine = own.join(format!("{id}.toml"));
    if !shipped.is_file() && mine.is_file() {
        mine
    } else {
        shipped
    }
}

/// `file_in` for code that has no settings of its own (rendering and measuring).
pub fn file(built_in: &Path, id: &str) -> PathBuf {
    match crate::settings::load(None) {
        Ok(s) => file_in(built_in, &s.projects.join(FOLDER), id),
        Err(_) => built_in.join(format!("{id}.toml")),
    }
}

/// The genre ids in `folders`, sorted, each once.
pub fn names(folders: &[&Path]) -> Vec<String> {
    let mut v: Vec<String> = folders
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().to_string()))
        .collect();
    v.sort();
    v.dedup();
    v
}

fn number(v: Option<&toml::Value>) -> Option<f64> {
    v.and_then(|x| x.as_float().or_else(|| x.as_integer().map(|i| i as f64)))
}

/// What's missing from a genre file before the editor can use it. Empty means it's fine.
pub fn problems(text: &str, id: &str) -> Vec<String> {
    let g: toml::Table = match text.parse() {
        Ok(t) => t,
        Err(e) => return vec![format!("not valid TOML: {e}")],
    };
    let mut out = vec![];
    if g.get("meta").and_then(|m| m.get("id")).and_then(|v| v.as_str()) != Some(id) {
        out.push(format!("[meta] id must be \"{id}\""));
    }
    let bpm = g.get("tempo").and_then(|t| t.get("bpm"));
    let part = |k: &str| number(bpm.and_then(|b| b.get(k)));
    match (part("min"), part("common"), part("max")) {
        (Some(a), Some(c), Some(b)) if a > 0.0 && a <= c && c <= b => {}
        _ => out.push("[tempo] bpm needs min, common and max, in that order and above 0".into()),
    }
    let lufs = number(g.get("mix").and_then(|m| m.get("loudness_lufs")).and_then(|l| l.get("common")));
    if !lufs.is_some_and(|l| l < 0.0) {
        out.push("[mix] loudness_lufs needs a common value below 0".into());
    }
    for name in REQUIRED {
        if g.get(name).and_then(|s| s.as_table()).is_none_or(|t| t.is_empty()) {
            out.push(format!("[{name}] is missing or empty"));
        }
    }
    let sources = g.get("sources").and_then(|s| s.get("list")).and_then(|l| l.as_array());
    if sources.is_none_or(|l| l.is_empty()) {
        out.push("[sources] list must name where the facts came from".into());
    }
    out
}

/// The most characters `summary` gives.
pub const SUMMARY_MAX: usize = 6000;

/// Each line of a genre file with the section it is in (`[bass]` and `[[bass.recipes]]` open
/// `bass`; None before the first section). A line inside a long string opens nothing.
fn by_section<'a>(text: &'a str, roots: &[String]) -> Vec<(Option<&'a str>, &'a str)> {
    let mut at: Option<&str> = None;
    let mut in_string: Option<&str> = None;
    let mut out = vec![];
    for line in text.lines() {
        if in_string.is_none() {
            let head = line.strip_prefix('[').map(|r| r.trim_start_matches('[')).and_then(|n| {
                let end = n.find(']')?;
                let after = n[end..].trim_start_matches(']').trim();
                (after.is_empty() || after.starts_with('#')).then_some(&n[..end])
            });
            if let Some(root) = head.map(|h| h.split('.').next().unwrap_or_default().trim()).filter(|r| roots.iter().any(|x| x == r)) {
                at = Some(root);
            }
        }
        // a long string runs until its own quotes come again
        for quotes in ["\"\"\"", "'''"] {
            if in_string.is_none_or(|q| q == quotes) && line.matches(quotes).count() % 2 == 1 {
                in_string = if in_string.is_some() { None } else { Some(quotes) };
                break;
            }
        }
        out.push((at, line));
    }
    out
}

/// The parts of a genre file `genre show <id> <part>` gives: its sections, in the file's order.
pub fn parts(text: &str) -> Vec<String> {
    let Ok(g) = text.parse::<toml::Table>() else { return vec![] };
    let roots: Vec<String> = g.iter().filter(|(_, v)| v.is_table() || v.is_array()).map(|(k, _)| k.clone()).collect();
    let mut out: Vec<String> = vec![];
    for (root, _) in by_section(text, &roots) {
        if let Some(root) = root.filter(|r| !out.iter().any(|o| o == r)) {
            out.push(root.to_string());
        }
    }
    out
}

/// The most characters one part of `genre show <id> all` gives.
pub const ALL_PART_CHARS: usize = 20_000;

/// The whole genre file in parts of at most `ALL_PART_CHARS` characters, cut between its sections
/// (a section longer than that is cut before one of its tables, else between lines). One part
/// when the file fits.
pub fn all_parts(text: &str) -> Vec<String> {
    if text.chars().count() <= ALL_PART_CHARS {
        return vec![text.to_string()];
    }
    let roots = parts(text);
    // the file's sections in order, each as its lines (what comes before the first goes with it)
    let mut chunks: Vec<Vec<&str>> = vec![];
    let mut last: Option<Option<&str>> = None;
    for (root, line) in by_section(text, &roots) {
        if last.is_some_and(|l| l != root && root.is_some()) || chunks.is_empty() {
            chunks.push(vec![]);
        }
        chunks.last_mut().unwrap().push(line);
        last = Some(root);
    }
    let size = |ls: &[&str]| ls.iter().map(|l| l.chars().count() + 1).sum::<usize>();
    // a section too long for one part: cut it before a table where it can, else between lines
    let mut pieces: Vec<Vec<&str>> = vec![];
    for c in chunks {
        let mut cur: Vec<&str> = vec![];
        for (i, l) in c.iter().enumerate() {
            let table_next = i + 1 < c.len() && c[i + 1].starts_with('[');
            cur.push(l);
            let full = size(&cur) >= ALL_PART_CHARS * 3 / 4;
            if (full && table_next) || size(&cur) >= ALL_PART_CHARS - 200 {
                pieces.push(std::mem::take(&mut cur));
            }
        }
        if !cur.is_empty() {
            pieces.push(cur);
        }
    }
    let mut out: Vec<Vec<&str>> = vec![];
    for p in pieces {
        match out.last_mut() {
            Some(o) if size(o) + size(&p) <= ALL_PART_CHARS => o.extend(p),
            _ => out.push(p),
        }
    }
    out.into_iter().map(|ls| ls.join("\n") + "\n").collect()
}

/// `genre show <id> all [<n>]`: the whole file, or part `n` of it (1 when left out) when it is too
/// long for one reply. A part starts with a comment line that says which part it is and the
/// sections it holds, and ends with one naming the next part.
pub fn all_part(text: &str, id: &str, n: usize) -> Result<String, String> {
    let ps = all_parts(text);
    let count = ps.len();
    if n == 0 || n > count {
        return Err(if count == 1 { format!("genre {id} all is one part: genre show {id} all") } else { format!("genre {id} all has parts 1 to {count}") });
    }
    if count == 1 {
        return Ok(ps[0].clone());
    }
    let roots = parts(text);
    let mut held: Vec<&str> = vec![];
    for (root, _) in by_section(&ps[n - 1], &roots) {
        if let Some(r) = root.filter(|r| !held.contains(r)) {
            held.push(r);
        }
    }
    let mut out = format!("# genre {id}, part {n} of {count}: {}\n", if held.is_empty() { "the start".to_string() } else { held.join(", ") });
    out.push_str(&ps[n - 1]);
    if n < count {
        out.push_str(&format!("# the rest: genre show {id} all {}\n", n + 1));
    }
    Ok(out)
}

/// How the short form names the whole file: `all`, or `all 1` to `all <n>` when it is in parts.
fn all_word(text: &str, id: &str) -> String {
    match all_parts(text).len() {
        1 => "all".to_string(),
        n => format!("all (the whole file in {n} parts: genre show {id} all 1 to all {n})"),
    }
}

/// One section of a genre file as it is written, None when the file has no such section.
pub fn part(text: &str, name: &str) -> Option<String> {
    let roots = parts(text);
    if !roots.iter().any(|r| r == name) {
        return None;
    }
    let lines: Vec<&str> = by_section(text, &roots).into_iter().filter(|(root, _)| *root == Some(name)).map(|(_, l)| l).collect();
    Some(lines.join("\n").trim_end().to_string() + "\n")
}

fn plain(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// '112 to 127, most often 122' for a `{ min, max, common }` (or `median`) table.
fn span(v: Option<&toml::Value>) -> Option<String> {
    let t = v?.as_table()?;
    let (a, b) = (number(t.get("min"))?, number(t.get("max"))?);
    let mid = number(t.get("common")).or_else(|| number(t.get("median")));
    Some(match mid {
        Some(m) => format!("{} to {}, most often {}", plain(a), plain(b), plain(m)),
        None => format!("{} to {}", plain(a), plain(b)),
    })
}

/// `text` on one line, cut after its first sentences that fit `max` characters. A cut text ends
/// with '...'.
fn cut(text: &str, max: usize) -> String {
    let one: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= max {
        return one;
    }
    let head: String = one.chars().take(max).collect();
    let end = head.rfind(". ").map(|i| i + 1).filter(|i| *i >= max / 2).or_else(|| head.rfind(' ')).unwrap_or(head.len());
    format!("{} ...", head[..end].trim_end_matches([',', ';', ':', ' ']))
}

/// A genre file in short, under `SUMMARY_MAX` characters: what the genre is, its tempo and keys,
/// the layers and their roles, the sections, the numbers the checks compare a render with, and
/// the rules that always hold. The rest of the file is in its parts (`part`).
pub fn summary(text: &str, id: &str) -> Result<String, String> {
    let g: toml::Table = text.parse().map_err(|e| format!("genre file {id} is not valid TOML: {e}"))?;
    let mut out = String::new();
    for max in [150, 120, 90, 60, 30] {
        out = summary_with(&g, text, id, max);
        if out.chars().count() < SUMMARY_MAX {
            break;
        }
    }
    Ok(out)
}

fn summary_with(g: &toml::Table, text: &str, id: &str, max: usize) -> String {
    let get = |sec: &str, k: &str| g.get(sec).and_then(|t| t.get(k));
    let word = |sec: &str, k: &str| get(sec, k).and_then(|v| v.as_str()).map(str::trim).filter(|x| !x.is_empty());
    let list = |sec: &str, k: &str| get(sec, k).and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let field = |e: &toml::Value, k: &str| e.get(k).and_then(|v| v.as_str()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    // 'name (0.6)' for each entry of a weighted list
    let weighted = |sec: &str, k: &str, name: &str| -> Vec<String> {
        list(sec, k)
            .iter()
            .filter_map(|e| {
                let n = field(e, name)?;
                Some(match number(e.get("weight")) {
                    Some(w) => format!("{n} ({})", plain(w)),
                    None => n,
                })
            })
            .collect()
    };
    let mut l: Vec<String> = vec![];
    let name = word("meta", "name").unwrap_or(id);
    let parent = word("meta", "parent").map(|p| format!(", a kind of {p}")).unwrap_or_default();
    l.push(format!("{name} ({id}){parent}: {}", word("meta", "summary").unwrap_or("no summary in the file")));

    if let Some(bpm) = span(get("tempo", "bpm")) {
        l.push(format!("tempo: {bpm} BPM{}", word("tempo", "feel").map(|f| format!(". {}", cut(f, max))).unwrap_or_default()));
    }
    let meters = weighted("tempo", "meters", "meter");
    if !meters.is_empty() {
        l.push(format!("meters (share of tracks): {}", meters.join(", ")));
    }
    if let Some(sw) = span(get("tempo", "swing")) {
        l.push(format!("swing: {sw} (0 is straight 16ths, 1 is a full triplet)"));
    }
    if let Some(k) = word("harmony", "keys") {
        l.push(format!("keys: {}", cut(k, max)));
    }
    let modes = weighted("harmony", "modes", "mode");
    if !modes.is_empty() {
        l.push(format!("modes (share of tracks): {}", modes.join(", ")));
    }
    if let Some(len) = span(get("arrangement", "song_length_s")) {
        l.push(format!("length: {len} seconds"));
    }
    let kit: Vec<String> = list("drums", "kit").iter().filter_map(|e| field(e, "piece").or_else(|| field(e, "name"))).collect();
    if !kit.is_empty() {
        l.push(format!("drums: {}", kit.join(", ")));
    }
    for sec in ["bass", "melody"] {
        let reg = get(sec, "register").and_then(|r| Some(format!("MIDI {} to {}", plain(number(r.get("low_midi"))?), plain(number(r.get("high_midi"))?))));
        let role = word(sec, "role").map(|r| cut(r, max));
        let both: Vec<String> = [reg, role].into_iter().flatten().collect();
        if !both.is_empty() {
            l.push(format!("{sec}: {}", both.join(". ")));
        }
    }

    let layers = list("layers", "parts");
    if !layers.is_empty() {
        l.push(String::new());
        l.push(format!("layers (how usual, share of tracks). Recipes: genre show {id} layers"));
        for e in &layers {
            let Some(p) = field(e, "part") else { continue };
            let how: Vec<String> = [field(e, "level"), number(e.get("prob")).map(plain)].into_iter().flatten().collect();
            let how = if how.is_empty() { String::new() } else { format!(" ({})", how.join(", ")) };
            l.push(format!("  {p}{how}: {}", field(e, "role").map(|r| cut(&r, max)).unwrap_or_default()));
        }
    }

    let sections = list("arrangement", "sections");
    if !sections.is_empty() {
        l.push(String::new());
        l.push("sections".to_string());
        for e in &sections {
            let Some(n) = field(e, "name") else { continue };
            let bars = span(e.get("bars")).map(|b| format!(" {b} bars")).unwrap_or_default();
            let energy = number(e.get("energy")).map(|x| format!(", energy {}", plain(x))).unwrap_or_default();
            l.push(format!("  {n}:{bars}{energy}. {}", field(e, "what_plays").map(|w| cut(&w, max)).unwrap_or_default()));
        }
        let orders = weighted("arrangement", "orders", "order");
        if !orders.is_empty() {
            l.push("orders (share of tracks)".to_string());
            l.extend(orders.iter().take(2).map(|o| format!("  {o}")));
            if orders.len() > 2 {
                l.push(format!("  {} more: genre show {id} arrangement", orders.len() - 2));
            }
        }
    }

    l.push(String::new());
    if let Some(lufs) = span(get("mix", "loudness_lufs")) {
        l.push(format!("loudness: {lufs} LUFS"));
    }
    // every range of [measured]: the genre check of measure compares a render with these
    let measured: Vec<String> = g
        .get("measured")
        .and_then(|m| m.as_table())
        .map(|m| m.iter().filter_map(|(k, v)| Some(format!("{k} {} to {}", plain(number(v.get("min"))?), plain(number(v.get("max"))?)))).collect())
        .unwrap_or_default();
    if !measured.is_empty() {
        l.push(format!("measure checks a render against these ranges, measured from reference tracks: {}", measured.join("; ")));
    }

    let rules = list("rules", "list");
    let required: Vec<String> = rules.iter().filter(|r| field(r, "level").as_deref() == Some("required")).filter_map(|r| field(r, "rule")).collect();
    if !rules.is_empty() {
        l.push(String::new());
        if !required.is_empty() {
            l.push("rules that always hold".to_string());
            l.extend(required.iter().map(|r| format!("  {}", cut(r, max.max(120)))));
        }
        let rest = rules.len() - required.len();
        if rest > 0 {
            l.push(format!("{rest} more rules, each with how usual it is and ways to break it: genre show {id} rules"));
        }
    }

    l.push(String::new());
    l.push(format!(
        "This is the short form: a line that ends with ... is cut. The whole file is in its parts. genre show {id} <part>, part one of: {}, {}",
        parts(text).join(", "),
        all_word(text, id)
    ));
    l.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = r#"
[meta]
id = "dubstep"
[tempo]
bpm = { min = 138, max = 145, common = 140 }
[drums]
a = 1
[bass]
a = 1
[harmony]
a = 1
[melody]
a = 1
[layers]
a = 1
[arrangement]
a = 1
[mix]
loudness_lufs = { min = -10, max = -6, common = -8 }
[rules]
a = 1
[measured]
tracks = []
[sources]
list = [ { title = "x", url = "https://example.com", used_for = "tempo" } ]
"#;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("genres_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("built")).unwrap();
        std::fs::create_dir_all(d.join("own")).unwrap();
        d
    }

    #[test]
    fn ids_cant_leave_the_folder() {
        assert!(valid_id("deep_house") && valid_id("dnb2"));
        for bad in ["", "../x", "a/b", "a\\b", "Dubstep", "a.b"] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn a_shipped_genre_wins_and_a_missing_one_comes_from_the_users_folder() {
        let d = scratch("find");
        let (b, o) = (d.join("built"), d.join("own"));
        std::fs::write(b.join("riddim.toml"), "x").unwrap();
        std::fs::write(o.join("riddim.toml"), "x").unwrap();
        std::fs::write(o.join("dubstep.toml"), "x").unwrap();
        assert_eq!(file_in(&b, &o, "riddim"), b.join("riddim.toml"));
        assert_eq!(file_in(&b, &o, "dubstep"), o.join("dubstep.toml"));
        assert!(!file_in(&b, &o, "polka").exists());
        assert_eq!(names(&[&b, &o]), ["dubstep", "riddim"]);
    }

    #[test]
    fn a_complete_file_has_no_problems() {
        assert_eq!(problems(GOOD, "dubstep"), Vec::<String>::new());
    }

    #[test]
    fn an_unfilled_template_is_refused() {
        let text = GOOD.replace("common = 140", "common = 0").replace("common = -8", "common = 0").replace("list = [ { title = \"x\", url = \"https://example.com\", used_for = \"tempo\" } ]", "list = [ ]");
        let p = problems(&text, "dubstep");
        assert!(p.iter().any(|l| l.contains("bpm")), "{p:?}");
        assert!(p.iter().any(|l| l.contains("loudness_lufs")), "{p:?}");
        assert!(p.iter().any(|l| l.contains("sources")), "{p:?}");
        assert!(problems(GOOD, "riddim").iter().any(|l| l.contains("id")));
        assert!(problems(&GOOD.replace("[rules]\na = 1\n", ""), "dubstep").iter().any(|l| l.contains("[rules]")));
        assert_eq!(problems("not toml [", "dubstep").len(), 1);
    }

    const FULL: &str = r#"# a comment above everything
[meta]
id = "dubstep"
name = "Dubstep"
parent = "bass_music"
summary = "Half-time drums and a moving bass."
[tempo]
bpm = { min = 138, max = 145, common = 140 }
feel = "half-time"
meters = [ { meter = "4/4", weight = 1.0 } ]
[harmony]
keys = "Minor keys. F minor and E minor put the sub at its strongest."
notes = """
[1] a line of a long string that looks like a header
[bass] and one that names a section
[bass]
"""
[bass]
register = { low_midi = 28, high_midi = 52 }
role = "The lead voice."
[[bass.recipes]]
name = "growl"
[layers]
parts = [ { part = "pad", level = "common", prob = 0.5, role = "A quiet wash.", recipe = "two saws" } ]
[arrangement]
sections = [ { name = "drop", bars = { min = 8, max = 16, common = 16 }, energy = 9, what_plays = "Everything." } ]
orders = [ { order = "intro - drop", weight = 0.6 } ]
[mix]
loudness_lufs = { min = -10, max = -6, common = -8 }
[rules]
list = [
  { rule = "Snare on beat 3.", level = "required" },
  { rule = "A riser before the drop.", level = "common" },
]
[measured]
band_sub_percent = { min = 10.5, max = 30, median = 20 }
tracks = [ "a" ]
[sources]
list = [ { title = "x", url = "https://example.com", used_for = "tempo" } ]
"#;

    #[test]
    fn the_summary_gives_the_main_facts_and_names_every_part() {
        let s = summary(FULL, "dubstep").unwrap();
        for want in [
            "Dubstep (dubstep), a kind of bass_music: Half-time drums and a moving bass.",
            "tempo: 138 to 145, most often 140 BPM. half-time",
            "meters (share of tracks): 4/4 (1)",
            "keys: Minor keys.",
            "bass: MIDI 28 to 52. The lead voice.",
            "  pad (common, 0.5): A quiet wash.",
            "  drop: 8 to 16, most often 16 bars, energy 9. Everything.",
            "  intro - drop (0.6)",
            "loudness: -10 to -6, most often -8 LUFS",
            "band_sub_percent 10.5 to 30",
            "  Snare on beat 3.",
            "1 more rules, each with how usual it is and ways to break it: genre show dubstep rules",
            "part one of: meta, tempo, harmony, bass, layers, arrangement, mix, rules, measured, sources, all",
        ] {
            assert!(s.contains(want), "no '{want}' in:\n{s}");
        }
        // what the short form leaves to the parts
        assert!(!s.contains("two saws") && !s.contains("A riser before the drop"), "{s}");
    }

    #[test]
    fn the_parts_together_hold_every_line_of_the_file() {
        let names = parts(FULL);
        assert_eq!(names, ["meta", "tempo", "harmony", "bass", "layers", "arrangement", "mix", "rules", "measured", "sources"]);
        let all: String = names.iter().map(|n| part(FULL, n).unwrap()).collect();
        for line in FULL.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')) {
            assert!(all.lines().any(|l| l == line), "'{line}' is in no part");
        }
        // a sub-table belongs to its section, and a long string's lines stay in theirs
        assert!(part(FULL, "bass").unwrap().ends_with("[[bass.recipes]]\nname = \"growl\"\n"));
        assert!(part(FULL, "harmony").unwrap().contains("[bass] and one that names a section\n[bass]\n\"\"\""));
        assert_eq!(part(FULL, "drums"), None);
    }

    #[test]
    fn a_long_text_is_cut_at_a_sentence_and_marked() {
        assert_eq!(cut("One. Two is longer than that. Three.", 40), "One. Two is longer than that. Three.");
        assert_eq!(cut("One sentence here. Two is longer than that.", 30), "One sentence here. ...");
        assert_eq!(cut("a very long run of words with no full stop", 20), "a very long run of ...");
    }

    #[test]
    fn every_shipped_genre_has_a_short_summary_and_whole_parts() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/music_research/genres");
        for id in names(&[&d]) {
            let text = std::fs::read_to_string(d.join(format!("{id}.toml"))).unwrap();
            let s = summary(&text, &id).unwrap();
            assert!(s.chars().count() < SUMMARY_MAX, "{id}: {} characters", s.chars().count());
            for want in ["tempo:", "layers (", "sections", "loudness:", "measure checks", "rules that always hold"] {
                assert!(s.contains(want), "{id}: no '{want}'");
            }
            let all: String = parts(&text).iter().map(|n| part(&text, n).unwrap()).collect();
            let first = text.lines().position(|l| l.starts_with('[')).unwrap();
            for line in text.lines().skip(first).filter(|l| !l.trim().is_empty()) {
                assert!(all.contains(line), "{id}: '{line}' is in no part");
            }
        }
    }

    #[test]
    fn the_whole_file_comes_in_parts_that_fit_a_reply() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/music_research/genres");
        let mut split = 0;
        for id in names(&[&d]) {
            let text = std::fs::read_to_string(d.join(format!("{id}.toml"))).unwrap();
            let ps = all_parts(&text);
            // in order, they are the file, line for line
            assert_eq!(ps.concat().trim_end(), text.trim_end(), "{id}");
            let n = ps.len();
            let mut joined = String::new();
            for k in 1..=n {
                let p = all_part(&text, &id, k).unwrap();
                assert!(p.chars().count() <= ALL_PART_CHARS + 200, "{id} part {k}: {} characters", p.chars().count());
                let lines: Vec<&str> = p.lines().collect();
                if n > 1 {
                    assert!(lines[0].starts_with(&format!("# genre {id}, part {k} of {n}: ")), "{id}: {}", lines[0]);
                    let tail = format!("# the rest: genre show {id} all {}", k + 1);
                    assert_eq!(*lines.last().unwrap() == tail, k < n, "{id} part {k}");
                }
                for l in lines.iter().filter(|l| !(n > 1 && (l.starts_with(&format!("# genre {id}, part")) || l.starts_with("# the rest: genre show")))) {
                    joined.push_str(l);
                    joined.push('\n');
                }
            }
            assert_eq!(joined.trim_end(), text.trim_end(), "{id}");
            // the short form names the parts
            let s = summary(&text, &id).unwrap();
            if n > 1 {
                split += 1;
                assert!(s.ends_with(&format!("all (the whole file in {n} parts: genre show {id} all 1 to all {n})")), "{id}: {s}");
            } else {
                assert!(s.ends_with(", all"), "{id}");
            }
            assert!(all_part(&text, &id, n + 1).is_err());
        }
        assert!(split > 0, "no shipped genre is long enough to need parts");
    }

    #[test]
    fn every_shipped_genre_passes_the_same_check() {
        let d = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/music_research/genres");
        for id in names(&[&d]) {
            let text = std::fs::read_to_string(d.join(format!("{id}.toml"))).unwrap();
            assert_eq!(problems(&text, &id), Vec::<String>::new(), "{id}");
        }
    }
}
