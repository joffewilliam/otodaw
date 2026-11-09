//! The `words` command: a private word bank of vocals cut into one file per word, and lines placed
//! from it as ordinary audio clips. It exists only where `<tools>/word_bank_venv` exists and the
//! program has the audio side, so it is in neither `COMMANDS` nor plain `help`.
//!
//! Choosing takes and placing them live here; audio, Python and the folders are behind
//! `seams::WordBank`.

use super::cmds::{place, resolve_from, Cmd};
use super::{bad, parse_where, CmdError, Env, Session, CR};
use crate::seams::{make_word_bank, word_bank_on, WordBank, WordSource, WordTake};
use crate::song::{Clip, Num};
use crate::theory::scale_pcs;
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Below this confidence a word is kept but hidden unless `all` is given.
pub const MIN_CONFIDENCE: f64 = 0.5;
/// What clean edges are worth against confidence when ranking takes.
const CLEAN_BONUS: f64 = 0.15;
/// Repeats of a word rotate through takes this close to the best, at most `POOL` of them.
const POOL_SPREAD: f64 = 0.2;
const POOL: usize = 5;
const FIND_N: usize = 10;

const ABOUT: &str = "The word bank: vocals cut into one file per word, to write new lines from. Sources are separated, transcribed and cut in the background, one at a time. words lists them with their status (queued, downloading, separating, transcribing, cutting, ready, failed). add takes a file, a folder or a YouTube link; raw skips separating the vocals. vocab lists every word and how many takes it has: write lines using only those. find lists a word's takes, best first. place puts one word per step on a track as audio clips, in one undo step: - is a rest, word#3 picks take 3. Repeats of a word use different takes, the same way every time; seed= picks another order. tune moves each pitched word to the nearest note of the song's key. A line longer than the song runs on and makes the song longer. Words under 0.5 confidence stay hidden unless all is given.";
const USAGE: &[&str] = &[
    "words",
    "words add \"<file, folder or YouTube link>\" [raw]",
    "words remove <source>",
    "words vocab [<letters>] [source=<s>] [all]",
    "words find <word> [source=<s>] [n=<n>] [all]",
    "words place <track> <bar[:beat]> \"<line>\" [step=1/8] [source=<s>] [tune] [seed=<n>]",
];
const EXAMPLES: &[&str] = &["words add \"C:/vocals\"", "words vocab b", "words find hello n=5", "words place vox 9 \"hello - hello world\" step=1/4 tune"];

static READ: Cmd = Cmd { name: "words", usage: USAGE, examples: EXAMPLES, about: ABOUT, mutates: false, writes: false, f: c_words };
static PLACE: Cmd = Cmd { name: "words", usage: USAGE, examples: EXAMPLES, about: ABOUT, mutates: true, writes: false, f: c_words };

/// The word bank is on: its Python folder exists, and this program has the audio side.
pub(crate) fn enabled(env: &Env) -> bool {
    word_bank_on(&env.settings.tools)
}

/// The `words` command for these tokens, when it is on. Only `place` changes the song.
pub(super) fn command(env: &Env, toks: &[String]) -> Option<&'static Cmd> {
    if toks.first().map(|t| crate::py::lower(t)).as_deref() != Some("words") || !enabled(env) {
        return None;
    }
    Some(if toks.get(1).map(|s| s.as_str()) == Some("place") { &PLACE } else { &READ })
}

/// `help` with the word bank in it, or None when plain `help` is right.
pub(super) fn help(env: &Env, a: &[String]) -> Option<Vec<String>> {
    if !enabled(env) {
        return None;
    }
    match a.first().map(|w| crate::py::lower(w)).as_deref() {
        Some("words") => {
            let mut out = vec![format!("words: {ABOUT}")];
            out.extend(USAGE.iter().map(|u| format!("  {u}")));
            out.push("examples:".into());
            out.extend(EXAMPLES.iter().map(|e| format!("  {e}")));
            Some(out)
        }
        None => {
            let mut lines = super::cmds::help_lines(a).ok()?;
            let at = lines.len().saturating_sub(1);
            lines.insert(at, format!("  {}", USAGE[1]));
            lines.insert(at, format!("  {}", USAGE[0]));
            Some(lines)
        }
        _ => None,
    }
}

/// A word for lookups: lower case, letters and digits only.
pub fn norm(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
}

/// How good a take is: its confidence, and a bit more for clean edges.
fn score(t: &WordTake) -> f64 {
    t.confidence + if t.clean { CLEAN_BONUS } else { 0.0 }
}

/// Takes best first; the same order every time.
pub fn rank(takes: &mut [WordTake]) {
    takes.sort_by(|a, b| score(b).total_cmp(&score(a)).then_with(|| a.source.cmp(&b.source)).then_with(|| a.time.total_cmp(&b.time)).then_with(|| a.id.cmp(&b.id)));
}

fn fnv(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Which of a word's ranked takes its n-th use in a line gets. No seed: the best one first, then
/// down the close ones in order. A seed starts each word somewhere else in them.
pub fn choose(ranked: &[WordTake], word: &str, occurrence: usize, seed: u64) -> usize {
    let best = score(&ranked[0]);
    let pool = ranked.iter().take(POOL).take_while(|t| score(t) >= best - POOL_SPREAD).count().max(1);
    let start = if seed == 0 { 0 } else { (fnv(&format!("{seed}/{word}")) % pool as u64) as usize };
    (start + occurrence) % pool
}

/// Every take by word, ranked. Hidden words only with `all`.
fn index(takes: Vec<WordTake>, all: bool) -> BTreeMap<String, Vec<WordTake>> {
    let mut m: BTreeMap<String, Vec<WordTake>> = BTreeMap::new();
    for t in takes {
        if all || t.confidence >= MIN_CONFIDENCE {
            m.entry(norm(&t.text)).or_default().push(t);
        }
    }
    for v in m.values_mut() {
        rank(v);
    }
    m
}

/// The display form most takes of a word use.
fn display(takes: &[WordTake]) -> String {
    let mut n: BTreeMap<String, usize> = BTreeMap::new();
    for t in takes {
        *n.entry(t.text.trim_matches(|c: char| !c.is_alphanumeric()).to_string()).or_default() += 1;
    }
    let top = n.values().copied().max().unwrap_or(0);
    n.into_iter().find(|(_, c)| *c == top).map(|(t, _)| t).unwrap_or_default()
}

struct Opts {
    pos: Vec<String>,
    source: Option<String>,
    n: usize,
    all: bool,
    step: Option<String>,
    tune: bool,
    seed: u64,
}

fn opts(a: &[String]) -> CR<Opts> {
    let mut o = Opts { pos: vec![], source: None, n: FIND_N, all: false, step: None, tune: false, seed: 0 };
    for t in a {
        match t.split_once('=') {
            Some(("source", v)) => o.source = Some(v.to_string()),
            Some(("step", v)) => o.step = Some(v.to_string()),
            Some(("n", v)) => match v.parse::<usize>() {
                Ok(x) if x > 0 => o.n = x,
                _ => return bad(format!("n '{v}': use a whole number above 0")),
            },
            Some(("seed", v)) => match v.parse::<u64>() {
                Ok(x) => o.seed = x,
                _ => return bad(format!("seed '{v}': use a whole number")),
            },
            _ if t == "all" => o.all = true,
            _ if t == "tune" => o.tune = true,
            _ => o.pos.push(t.clone()),
        }
    }
    Ok(o)
}

fn pitch_text(p: Option<f64>) -> String {
    match p {
        Some(m) => {
            let k = m.round() as i64;
            format!("{}{}", crate::theory::NOTE_NAMES[k.rem_euclid(12) as usize], k.div_euclid(12) - 1)
        }
        None => "-".into(),
    }
}

fn list(sources: &[WordSource]) -> Vec<String> {
    if sources.is_empty() {
        return vec!["no sources yet (words add \"<file, folder or YouTube link>\")".into()];
    }
    sources
        .iter()
        .map(|s| {
            let count = if s.status == "ready" { format!(", {} words", s.words) } else { String::new() };
            let why = if s.error.is_empty() { String::new() } else { format!(": {}", s.error) };
            format!("{}: {}{count}{why}", s.name, s.status)
        })
        .collect()
}

fn check_source(bank: &mut dyn WordBank, source: &Option<String>) -> CR<()> {
    if let Some(s) = source {
        let all = bank.sources()?;
        if !all.iter().any(|x| &x.name == s) {
            return bad(format!("no source '{s}' (words lists them)"));
        }
    }
    Ok(())
}

fn vocab(bank: &mut dyn WordBank, o: &Opts) -> CR<Vec<String>> {
    if o.pos.len() > 1 {
        return bad("words vocab [<letters>] [source=<s>] [all]");
    }
    check_source(bank, &o.source)?;
    let letters = o.pos.first().map(|l| norm(l)).unwrap_or_default();
    let by = index(bank.takes(o.source.as_deref())?, o.all);
    let rows: Vec<String> = by.iter().filter(|(w, _)| w.starts_with(&letters)).map(|(_, v)| format!("{}:{}", display(v), v.len())).collect();
    let takes: usize = by.iter().filter(|(w, _)| w.starts_with(&letters)).map(|(_, v)| v.len()).sum();
    let mut out = vec![format!("{} words, {takes} takes (word:takes)", rows.len())];
    let mut line = String::new();
    for r in rows {
        if line.len() + r.len() > 110 {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(&r);
    }
    if !line.is_empty() {
        out.push(line);
    }
    Ok(out)
}

fn find(bank: &mut dyn WordBank, o: &Opts) -> CR<Vec<String>> {
    let [word] = o.pos.as_slice() else { return bad("words find <word> [source=<s>] [n=<n>] [all]") };
    check_source(bank, &o.source)?;
    let by = index(bank.takes(o.source.as_deref())?, o.all);
    let key = norm(word);
    let Some(v) = by.get(&key) else { return bad(missing_text(&[word.clone()], &by)) };
    let mut out = vec![format!("{word}: {} takes", v.len())];
    for (i, t) in v.iter().take(o.n).enumerate() {
        out.push(format!(
            "#{} {} {} at {} s, {} s, pitch {}, confidence {}{}",
            i + 1,
            t.id,
            t.source,
            crate::py::f(t.time, 2),
            crate::py::f(t.length, 2),
            pitch_text(t.pitch),
            crate::py::f(t.confidence, 2),
            if t.clean { "" } else { ", rough edges" }
        ));
    }
    Ok(out)
}

fn missing_text(words: &[String], by: &BTreeMap<String, Vec<WordTake>>) -> String {
    let all: Vec<&str> = by.keys().map(|s| s.as_str()).collect();
    let bits: Vec<String> = words
        .iter()
        .map(|w| {
            let close = crate::difflib::get_close_matches(&norm(w), &all, 3, 0.6);
            if close.is_empty() {
                w.clone()
            } else {
                format!("{w} (close: {})", close.join(", "))
            }
        })
        .collect();
    format!("no takes of: {}; nothing was changed", bits.join(", "))
}

/// A step like 1/8 or 1/8T, in quarter-note beats.
fn step_beats(text: &str) -> CR<f64> {
    let Some(m) = crate::commands::rx!(r"\A1/(\d+)([tT]?)\z").captures(text) else { return bad("step= is a note value like 1/8, 1/16 or 1/8T") };
    let dn: f64 = m[1].parse().unwrap_or(0.0);
    if dn < 1.0 || dn > 128.0 {
        return bad("step= is a note value like 1/8, 1/16 or 1/8T");
    }
    Ok(4.0 / dn * if m[2].is_empty() { 1.0 } else { 2.0 / 3.0 })
}

/// One step of a line.
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Rest,
    Word { key: String, shown: String, take: Option<usize> },
}

fn parse_line(line: &str) -> Vec<Step> {
    line.split_whitespace()
        .map(|t| {
            if t == "-" {
                return Step::Rest;
            }
            let (word, take) = match t.rsplit_once('#') {
                Some((w, n)) if !w.is_empty() && n.parse::<usize>().is_ok() => (w, n.parse::<usize>().ok()),
                _ => (t, None),
            };
            Step::Word { key: norm(word), shown: word.to_string(), take }
        })
        .collect()
}

/// The semitones that move a pitch to the nearest note in the key (the lower one on a tie).
pub fn tune_shift(midi: f64, key: &str) -> Result<f64, String> {
    let (_, pcs) = scale_pcs(key)?;
    let base = midi.round() as i64;
    let mut best: Option<i64> = None;
    for k in (base - 12)..=(base + 12) {
        if pcs.contains(&k.rem_euclid(12)) && best.is_none_or(|b| (k as f64 - midi).abs() < (b as f64 - midi).abs() - 1e-9) {
            best = Some(k);
        }
    }
    let k = best.ok_or("the key has no notes")?;
    Ok(((k as f64 - midi) * 100.0).round() / 100.0)
}

/// The folder a song's word cuts are copied to, so it still plays after `words remove`.
fn cuts_folder(s: &Session) -> PathBuf {
    if crate::layout::is_project(&s.path) {
        return s.path.parent().map(|p| p.to_path_buf()).unwrap_or_default().join("samples").join("words");
    }
    let name = s.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.strip_suffix(".song.toml").or_else(|| name.strip_suffix(".toml")).unwrap_or(&name).to_string();
    s.path.with_file_name(format!("{stem}.words"))
}

/// A bar and beat for a position in quarter-note beats from the start of the song.
fn bar_beat(tm: &crate::timing::Timing, abs: f64) -> (i64, f64) {
    let bar = (tm.bar_at_beat(abs) + 1e-9).floor() as i64;
    let beat = (abs - tm.beat_at(bar as f64) + 1.0).max(1.0);
    (bar, (beat * 1e6).round() / 1e6)
}

fn place_line(s: &mut Session, bank: &mut dyn WordBank, o: &Opts) -> CR<Vec<String>> {
    let [track, at, line] = o.pos.as_slice() else { return bad("words place <track> <bar[:beat]> \"<line>\" [step=1/8] [source=<s>] [tune] [seed=<n>]") };
    if o.all {
        return bad("words place uses words at 0.5 confidence or more; all is for vocab and find");
    }
    let step = step_beats(o.step.as_deref().unwrap_or("1/8"))?;
    let song = s.need()?;
    song.need_tempo()?;
    let kind = song.track(track)?.kind.clone();
    if kind != "track" {
        return bad(format!("'{track}' is a {kind} track; clips go on plain tracks"));
    }
    if o.tune && song.info.key.is_empty() {
        return bad("tune needs the song's key: song key=\"F minor\"");
    }
    let (first, _, beat) = parse_where(at, song)?;
    if first < 1 || beat < 1.0 {
        return bad(format!("'{at}' is not a place in the song"));
    }
    let steps = parse_line(line);
    if !steps.iter().any(|x| matches!(x, Step::Word { .. })) {
        return bad("the line has no words");
    }
    check_source(bank, &o.source)?;
    let by = index(bank.takes(o.source.as_deref())?, false);
    // every word must be there before anything changes
    let mut missing: Vec<String> = vec![];
    let mut wrong: Vec<String> = vec![];
    for x in &steps {
        let Step::Word { key, shown, take } = x else { continue };
        match by.get(key) {
            None => {
                if !missing.contains(shown) {
                    missing.push(shown.clone());
                }
            }
            Some(v) => {
                if take.is_some_and(|n| n == 0 || n > v.len()) {
                    wrong.push(format!("{shown}#{} ({} has {} takes)", take.unwrap(), shown, v.len()));
                }
            }
        }
    }
    if !missing.is_empty() {
        return bad(missing_text(&missing, &by));
    }
    if !wrong.is_empty() {
        return bad(format!("no such take: {}; nothing was changed", wrong.join(", ")));
    }
    // choose the takes
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    let mut chosen: Vec<Option<(WordTake, usize)>> = vec![];
    for x in &steps {
        let Step::Word { key, take, .. } = x else {
            chosen.push(None);
            continue;
        };
        let v = &by[key];
        let i = match take {
            Some(n) => n - 1,
            None => {
                let n = seen.entry(key.clone()).or_default();
                let i = choose(v, key, *n, o.seed);
                *n += 1;
                i
            }
        };
        chosen.push(Some((v[i].clone(), i + 1)));
    }
    // the cuts go beside the song
    let folder = cuts_folder(s);
    std::fs::create_dir_all(&folder).map_err(|e| CmdError::Bad(format!("{}: {e}", folder.display())))?;
    let mut names: BTreeMap<String, (String, String)> = BTreeMap::new();
    for c in chosen.iter().flatten() {
        let t = &c.0;
        let k = format!("{}/{}", t.source, t.id);
        if names.contains_key(&k) {
            continue;
        }
        let base = format!("wb_{:08x}_{}", fnv(&t.source) as u32, t.id);
        let wav = bank.wav(t)?;
        // a source can be removed and another take its name: reuse a file only if it is this word
        let (mut sample, mut n) = (base.clone(), 2);
        let target = loop {
            let target = folder.join(format!("{sample}.wav"));
            if !target.is_file() {
                std::fs::copy(&wav, &target).map_err(|e| CmdError::Bad(format!("{}: {e}", wav.display())))?;
                break target;
            }
            if std::fs::read(&target).ok() == std::fs::read(&wav).ok() {
                break target;
            }
            sample = format!("{base}_{n}");
            n += 1;
        };
        let from = resolve_from(s, &target.to_string_lossy())?;
        names.insert(k, (sample, from));
    }
    // place them
    let tm = s.need()?.timing();
    let key = s.need()?.info.key.clone();
    let start = tm.beat_at(first as f64) + beat - 1.0;
    let mut clips: Vec<Clip> = vec![];
    let mut over = 0;
    let mut tuned = 0;
    let mut end_bar = first;
    let mut used: Vec<String> = vec![];
    for (i, c) in chosen.iter().enumerate() {
        let Some((t, n)) = c else {
            used.push("-".into());
            continue;
        };
        let abs = start + i as f64 * step;
        let (bar, b) = bar_beat(&tm, abs);
        let beats = (tm.time_beat(tm.beat_time(abs) + t.length) - abs).max(1.0 / 64.0);
        let beats = (beats * 1e6).ceil() / 1e6;
        if beats > step + 1e-6 {
            over += 1;
        }
        let (sample, _) = &names[&format!("{}/{}", t.source, t.id)];
        let bars = place(&tm, bar, bar, b, Some(beats));
        end_bar = end_bar.max(bars[1]);
        let mut clip = Clip::new(track, bars, sample);
        clip.beat = Num::f(b);
        clip.beats = Some(Num::f(beats));
        clip.name = t.text.trim_matches(|c: char| !c.is_alphanumeric()).to_string();
        if o.tune {
            if let Some(p) = t.pitch {
                let here = s.need()?.key_at_bar(bars[0]).to_string();
                let shift = tune_shift(p, if here.is_empty() { &key } else { &here }).map_err(CmdError::Bad)?;
                if shift != 0.0 {
                    clip.transpose = Num::f(shift);
                    tuned += 1;
                }
            }
        }
        clips.push(clip);
        used.push(format!("{}#{n}", norm(&t.text)));
    }
    let song = s.need_mut()?;
    let grown = end_bar > song.info.bars;
    if grown {
        song.set_song(None, None, None, None, Some(end_bar))?;
    }
    for (_, (sample, from)) in &names {
        if !song.samples.contains_key(sample) {
            song.set_sample(sample, from, vec![])?;
        }
    }
    let placed = clips.len();
    for c in clips {
        song.add_clip(c)?;
    }
    let (last_bar, last_beat) = bar_beat(&tm, start + steps.len() as f64 * step);
    let mut out = vec![format!("placed {placed} word{} on {track} from bar {first} beat {}; the line ends at bar {last_bar} beat {}", if placed == 1 { "" } else { "s" }, crate::py::g(beat), crate::py::g(last_beat))];
    out.push(format!("takes: {}", used.join(" ")));
    if over > 0 {
        out.push(format!("{over} word{} run past their step", if over == 1 { "" } else { "s" }));
    }
    if o.tune {
        out.push(format!("tuned {tuned} word{} to {key}", if tuned == 1 { "" } else { "s" }));
    }
    if grown {
        out.push(format!("the song is now {end_bar} bars"));
    }
    Ok(out)
}

fn c_words(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let Some(mut bank) = make_word_bank(&s.env.settings.tools) else { return bad("the word bank needs the Rust engine") };
    let sub = a.first().map(|x| x.as_str()).unwrap_or("");
    let rest = &a[1.min(a.len())..];
    match sub {
        "" => Ok(list(&bank.sources()?)),
        "add" => {
            let o = opts(rest)?;
            let raw = o.pos.iter().any(|p| p == "raw");
            let targets: Vec<&String> = o.pos.iter().filter(|p| *p != "raw").collect();
            let [target] = targets.as_slice() else { return bad("words add \"<file, folder or YouTube link>\" [raw]") };
            Ok(bank.add(target, raw)?)
        }
        "remove" => {
            let [source] = rest else { return bad("words remove <source>") };
            bank.remove(source)?;
            Ok(vec![format!("removed {source}")])
        }
        "vocab" => vocab(bank.as_mut(), &opts(rest)?),
        "find" => find(bank.as_mut(), &opts(rest)?),
        "place" => place_line(s, bank.as_mut(), &opts(rest)?),
        other => bad(format!("words {other}: use add, remove, vocab, find or place")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(id: &str, conf: f64, clean: bool) -> WordTake {
        WordTake { id: id.into(), source: "s".into(), text: "Word".into(), time: 1.0, length: 0.2, confidence: conf, pitch: None, clean }
    }

    #[test]
    fn words_text_is_normalized_for_lookups() {
        assert_eq!(norm("Don't,"), "dont");
        assert_eq!(norm("HELLO!"), "hello");
        assert_eq!(norm("..."), "");
    }

    #[test]
    fn words_ranking_prefers_confidence_and_clean_edges() {
        let mut v = vec![take("a", 0.7, false), take("b", 0.7, true), take("c", 0.9, false)];
        rank(&mut v);
        assert_eq!(v.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["c", "b", "a"]);
    }

    #[test]
    fn words_repeats_vary_and_stay_the_same_every_time() {
        let mut v = vec![take("a", 0.9, true), take("b", 0.85, true), take("c", 0.8, true), take("d", 0.2, false)];
        rank(&mut v);
        // no seed: best first, down the close takes, the far one never
        assert_eq!((0..4).map(|n| choose(&v, "w", n, 0)).collect::<Vec<_>>(), [0, 1, 2, 0]);
        let a: Vec<usize> = (0..6).map(|n| choose(&v, "w", n, 7)).collect();
        let b: Vec<usize> = (0..6).map(|n| choose(&v, "w", n, 7)).collect();
        assert_eq!(a, b);
        assert!((1..50).any(|s| choose(&v, "w", 0, s) != 0), "a seed varies the takes");
    }

    #[test]
    fn words_lines_parse_rests_and_take_numbers() {
        assert_eq!(
            parse_line("Hello, - world#3"),
            [
                Step::Word { key: "hello".into(), shown: "Hello,".into(), take: None },
                Step::Rest,
                Step::Word { key: "world".into(), shown: "world".into(), take: Some(3) },
            ]
        );
    }

    #[test]
    fn words_steps_are_note_values() {
        assert_eq!(step_beats("1/8").unwrap(), 0.5);
        assert_eq!(step_beats("1/4").unwrap(), 1.0);
        assert!((step_beats("1/8T").unwrap() - 1.0 / 3.0).abs() < 1e-9);
        assert!(step_beats("bar").is_err());
        assert!(step_beats("1/0").is_err());
    }

    #[test]
    fn words_tune_moves_to_the_nearest_note_in_the_key() {
        // C major has no C#: 60.8 is nearer C, 61.4 is nearer D
        assert_eq!(tune_shift(60.8, "C major").unwrap(), -0.8);
        assert_eq!(tune_shift(61.4, "C major").unwrap(), 0.6);
        // already on a note
        assert_eq!(tune_shift(62.0, "C major").unwrap(), 0.0);
        // A minor has no G#: a little sharp of G goes down
        assert_eq!(tune_shift(67.3, "A minor").unwrap(), -0.3);
    }
}
