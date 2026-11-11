//! The song agent guide (`docs/guide/*.md`) against the commands themselves.
//!
//! - `examples_run`: every command the guide shows is run on a fixture song, in the order the
//!   topic shows them, each topic on a fresh copy. A command passes when it works, or when it
//!   stops only because this test has no audio engine and no sample library.
//! - `every_command_is_in_the_guide`: every command, and every action word of its usage forms, is
//!   shown in some topic.
//! - `instrument_names_exist`: every `instrument="<name>"` the guide loads is an instrument the
//!   app has.
//!
//! What counts as a command in a topic:
//! - a line of a fenced block with no language (text after two or more spaces is a comment; a
//!   block of output is fenced as `text`);
//! - a code span, in a table or in prose, whose first word is a command.
//!
//! A command with a placeholder (`<`, `...`, `[`) is a form: only its command name is checked.
//! `done`, `new`, `levels` and `guide` are checked by form too (see `FORM_ONLY`).
//!
//! Marks in a topic, on a line of their own (the guide loader takes them out before an agent
//! reads the topic):
//! - `<!-- test-setup: <command> -->` runs a command the examples after it need.
//! - `<!-- test-skip: <command> :: <reason> -->` leaves one command out, with the reason.
//! - `<!-- test-song: empty -->` starts the topic on a song with no tracks: for a topic that is
//!   one worked example from an empty song.
//!
//! Run: cargo test -p music-model --test guide_examples

use music_model::commands::COMMANDS;
use music_model::commands::{tokenize, Env, Session};
use music_model::seams::*;
use music_model::settings::{self, Settings};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

static N: AtomicUsize = AtomicUsize::new(0);

fn code() -> PathBuf {
    std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// Commands checked by form only, with the reason.
const FORM_ONLY: &[(&str, &str)] = &[
    ("done", "ends the turn and commits the song's files"),
    ("new", "the fixture song's file exists"),
    ("levels", "runs in the app's server, not in the command set"),
    ("guide", "runs in the app's server, not in the command set"),
    ("words", "only where a word bank is set up"),
];

/// Action words of usage forms the guide leaves out on purpose, with the reason.
const NOT_IN_GUIDE: &[(&str, &str)] = &[
    ("time clips", "prints JSON for the editor's own use"),
    ("note add", "the editor's: the user writes notes"),
    ("note edit", "the editor's: the user writes notes"),
    ("note remove", "the editor's: the user writes notes"),
    ("pick", "the editor's: the user picks an option"),
];

// ------------------------------------------------------------------ instruments
/// The names of the recorded instruments, from their source definitions.
fn recorded() -> Vec<(String, toml::Table)> {
    let mut out = vec![];
    let mut files: Vec<_> = std::fs::read_dir(code().join("instruments_src")).unwrap().flatten().map(|e| e.path()).collect();
    files.sort();
    for f in files {
        if f.extension().and_then(|e| e.to_str()) != Some("toml") {
            continue;
        }
        let t: toml::Table = toml::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        out.push((f.file_stem().unwrap().to_string_lossy().to_string(), t));
    }
    out
}

/// One folder with a definition for every recorded instrument: names and keys, no audio.
fn instruments() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("daw_rs_guide_{}_instruments", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (id, t) in recorded() {
            let name = t["name"].as_str().unwrap();
            let family = t.get("family").and_then(|v| v.as_str()).unwrap_or("other");
            let mut text;
            if t.get("kind").and_then(|v| v.as_str()) == Some("kit") {
                text = format!("name = \"{name}\"\nfamily = \"{family}\"\nkind = \"kit\"\nlicence = \"CC0-1.0\"\n\n[key_names]\n");
                let keys: Vec<(i64, String)> = t
                    .get("keys")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|k| Some((k.get("key")?.as_integer()?, k.get("name")?.as_str()?.to_string()))).collect())
                    .unwrap_or_default();
                let mut seen = BTreeSet::new();
                for (k, n) in &keys {
                    if seen.insert(*k) {
                        text += &format!("{k} = \"{n}\"\n");
                    }
                }
                for k in &seen {
                    text += &format!("\n[[zones]]\nfile = \"k{k}.wav\"\nroot = {k}\n");
                }
            } else {
                text = format!(
                    "name = \"{name}\"\nfamily = \"{family}\"\nkind = \"pitched\"\nrange = [21, 108]\nlicence = \"CC0-1.0\"\ngain_db = -6\n\n[envelope]\nattack_ms = 3\nrelease_ms = 300\n\n[[zones]]\nfile = \"a.wav\"\nroot = 60\nkeys = [21, 108]\n"
                );
            }
            std::fs::create_dir_all(dir.join(&id)).unwrap();
            std::fs::write(dir.join(&id).join("instrument.toml"), text).unwrap();
        }
        music_model::instfile::set_folders(Some(vec![dir.clone()]));
        dir
    })
}

// ------------------------------------------------------------------ the fixture song
/// A song with the samples the guide's examples name. The sample files don't exist: nothing here
/// plays audio.
const BASE: &str = r#"[song]
name = "t"
bpm = 120
key = "A minor"
bars = 64

[samples.kick]
from = "kick.wav"

[samples.snare]
from = "snare.wav"

[samples.clap]
from = "clap.wav"

[samples.hat]
from = "hat.wav"

[samples.ohat]
from = "ohat.wav"

[samples.crash]
from = "crash.wav"

[samples.loop]
from = "loop.wav"

[samples.break]
from = "break.wav"

[samples.vox]
from = "vox.wav"

[samples.riser]
from = "riser.wav"

[samples.rev]
from = "rev.wav"

[samples.808]
from = "808.wav"

[samples.growl]
from = "growl.wav"
edits = ["chop beats 1"]

[samples.amb]
from = "amb.wav"

[samples.growl_up]
from = "growl.wav"
edits = ["chop beats 1"]

[samples.bass]
from = "bass.wav"

"#;

/// The audio clips of the fixture: placing one by command needs the audio engine.
const AUDIO: &str = r#"
[[tracks]]
name = "vox"

[[tracks]]
name = "drumloop"

[[clips]]
track = "vox"
bars = [9, 12]
sample = "vox"

[[clips]]
track = "drumloop"
bars = [33, 36]
sample = "loop"
"#;

/// The tracks, sections and clips the examples build on.
const SETUP: &str = r#"section intro 1-8 verse 9-24 build 25-32 drop 33-48 break 49-56 outro 57-64
track add kick
track add snare
track add clap
track add hat
track add ohat
track add bass
track set bass instrument="Synth bass 1"
track add lead
track set lead instrument="Saw lead"
track add pad
track set pad instrument="Warm pad"
track add keys
track set keys instrument="Grand piano"
track add strings
track set strings instrument="String section"
track add drum_kit
track set drum_kit instrument="Drum kit"
track add fx
group drums kick snare clap hat ohat
return verb reverb size=70% wet=100%
return echo delay time=0.75 feedback=40% wet=100%
pattern kick 9-48 kick "x - - - x - - - x - - - x - - -"
pattern hat 9-48 hat "- - x - - - x - - - x - - - x -"
clip bass 9-24 notes "1 - - 1 - - 1 - | 6, - - 6, - - 6, -" octave=2
clip lead 9-16 notes "5 - 3 - 1 - - - | 7, - 1 - 3 - - -" octave=4
clip pad 9-24 notes "1 . . . | 6, . . . ; 3 . . . | 1 . . . ; 5 . . . | 3 . . ." octave=4
clip keys 9-16 notes "1 - 3 - 5 - 3 -" octave=4
clip strings 25-32 notes "1 . . . | 4 . . ." octave=3
"#;

struct T {
    s: Session,
}

impl T {
    /// `setup`: with the tracks, sections and clips of `SETUP`; without, only the samples.
    fn new(name: &str, setup: bool) -> T {
        instruments();
        let dir = std::env::temp_dir().join(format!("daw_rs_guide_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let st = Settings {
            tools: dir.join("tools"),
            projects: dir.join("projects"),
            sample_folders: vec![],
            instrument_folders: vec![],
            plugin_folders: vec![],
            song_folders: vec![dir.clone()],
            reports: dir.join("reports"),
            mcp_port: settings::MCP_PORT,
            // beside this file go the user's own files (templates, sample tags): keep them in the test folder
            file: Some(dir.join("settings.toml")),
            code: code(),
        };
        let mut env = Env::new(st);
        env.cache = dir.join("cache");
        let path = dir.join("t.song.toml");
        std::fs::write(&path, if setup { format!("{BASE}{AUDIO}") } else { BASE.to_string() }).unwrap();
        let s = Session::new(&path, Some("claude"), Rc::new(env), Rc::new(RefCell::new(Backends::none()))).unwrap();
        let mut t = T { s };
        for line in SETUP.lines().filter(|l| setup && !l.trim().is_empty()) {
            if let Err(e) = t.run(line) {
                panic!("fixture: {line}\n  {e}");
            }
        }
        t
    }
    fn run(&mut self, line: &str) -> Result<Vec<String>, String> {
        let toks = tokenize(line).map_err(|e| format!("{e:?}"))?;
        self.s.run(&toks)
    }
}

// ------------------------------------------------------------------ reading the topics
fn topics() -> Vec<(String, String)> {
    let mut out = vec![];
    let mut files: Vec<_> = std::fs::read_dir(code().join("docs/guide")).unwrap().flatten().map(|e| e.path()).collect();
    files.sort();
    for f in files {
        if f.extension().and_then(|e| e.to_str()) == Some("md") {
            out.push((f.file_stem().unwrap().to_string_lossy().to_string(), std::fs::read_to_string(&f).unwrap()));
        }
    }
    out
}

fn command_names() -> BTreeSet<&'static str> {
    let mut s: BTreeSet<&'static str> = COMMANDS.iter().map(|c| c.name).collect();
    s.extend(["words", "levels", "guide"]);
    s
}

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Setup(String),
    Skip(String),
    /// A command and whether it came from a fenced block (a block line must be a command).
    Command(String, bool),
}

/// Cut a block line at its comment: text after two or more spaces outside quotes.
fn cut_comment(line: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut spaces = 0;
    for c in line.chars() {
        if c == '"' {
            quoted = !quoted;
        }
        if c == ' ' && !quoted {
            spaces += 1;
            if spaces >= 2 {
                break;
            }
        } else {
            spaces = 0;
        }
        out.push(c);
    }
    out.trim().to_string()
}

/// The code spans of one line of prose or of a table.
fn spans(line: &str) -> Vec<String> {
    let mut out = vec![];
    let mut rest = line;
    while let Some(a) = rest.find('`') {
        let after = &rest[a + 1..];
        let Some(b) = after.find('`') else { break };
        out.push(after[..b].replace("\\|", "|").trim().to_string());
        rest = &after[b + 1..];
    }
    out
}

/// Every command of a topic, in the order it shows them, with the line number.
fn items(text: &str) -> Vec<(usize, Item)> {
    let names = command_names();
    let mut out = vec![];
    let mut fence: Option<String> = None;
    for (i, raw) in text.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if let Some(lang) = line.strip_prefix("```") {
            fence = match fence {
                Some(_) => None,
                None => Some(lang.trim().to_string()),
            };
            continue;
        }
        if let Some(lang) = &fence {
            if lang.is_empty() && !line.is_empty() && !line.starts_with('#') {
                out.push((n, Item::Command(cut_comment(line), true)));
            }
            continue;
        }
        if let Some(m) = line.strip_prefix("<!-- test-setup:").and_then(|m| m.strip_suffix("-->")) {
            out.push((n, Item::Setup(m.trim().to_string())));
            continue;
        }
        if let Some(m) = line.strip_prefix("<!-- test-skip:").and_then(|m| m.strip_suffix("-->")) {
            let (cmd, reason) = m.split_once("::").unwrap_or_else(|| panic!("line {n}: test-skip needs ':: <reason>'"));
            assert!(!reason.trim().is_empty(), "line {n}: test-skip needs a reason");
            out.push((n, Item::Skip(cmd.trim().to_string())));
            continue;
        }
        for s in spans(line) {
            let first = s.split_whitespace().next().unwrap_or("");
            if names.contains(first) {
                out.push((n, Item::Command(s, false)));
            }
        }
    }
    out
}

fn is_form(cmd: &str) -> bool {
    cmd.contains('<') || cmd.contains("...") || cmd.contains('[') || cmd.contains('…')
}

/// One or two bare words: `clip copy`, `repeats all`. It may name a form rather than be a command.
fn bare_words(cmd: &str) -> bool {
    let w: Vec<&str> = cmd.split_whitespace().collect();
    w.len() <= 2 && w.iter().all(|t| t.chars().all(|c| c.is_ascii_lowercase() || c == '_'))
}

fn usage_has_word(cmd: &str, word: &str) -> bool {
    COMMANDS.iter().filter(|c| c.name == cmd).any(|c| {
        c.usage.iter().any(|u| u.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')).any(|w| w == word))
    })
}

#[test]
fn examples_run() {
    let names = command_names();
    let form_only: BTreeSet<&str> = FORM_ONLY.iter().map(|(c, _)| *c).collect();
    let all = topics();
    let topic_names: BTreeSet<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
    let mut failures = vec![];
    let mut ran = 0;
    let mut no_audio = 0;
    let mut skipped = 0;
    for (topic, text) in &all {
        let mut t = T::new(topic, !text.contains("<!-- test-song: empty -->"));
        let mut skip: Vec<String> = vec![];
        let list = items(text);
        for (_, it) in &list {
            if let Item::Skip(c) = it {
                skip.push(c.clone());
            }
        }
        let mut used_skips = BTreeSet::new();
        for (n, it) in list {
            match it {
                Item::Skip(_) => {}
                Item::Setup(c) => {
                    if let Err(e) = t.run(&c) {
                        failures.push(format!("{topic}.md:{n}: test-setup: {c}\n    {e}"));
                    }
                }
                Item::Command(c, block) => {
                    let first = c.split_whitespace().next().unwrap_or("");
                    if !names.contains(first) {
                        if block {
                            failures.push(format!("{topic}.md:{n}: {c}\n    not a command (fence output as ```text)"));
                        }
                        continue;
                    }
                    if skip.contains(&c) {
                        used_skips.insert(c.clone());
                        skipped += 1;
                        continue;
                    }
                    if first == "guide" {
                        if let Some(name) = c.split_whitespace().nth(1) {
                            if !is_form(&c) && !topic_names.contains(name) {
                                failures.push(format!("{topic}.md:{n}: {c}\n    no topic '{name}'"));
                            }
                        }
                        continue;
                    }
                    if is_form(&c) || form_only.contains(first) || c.split_whitespace().count() == 1 {
                        continue;
                    }
                    ran += 1;
                    match t.run(&c) {
                        Ok(_) => {}
                        Err(e) if e.contains(NO_AUDIO) => no_audio += 1,
                        Err(e) => {
                            let second = c.split_whitespace().nth(1).unwrap_or("");
                            if !block && bare_words(&c) && usage_has_word(first, second) {
                                continue;
                            }
                            failures.push(format!("{topic}.md:{n}: {c}\n    {}", e.lines().take(2).collect::<Vec<_>>().join(" / ")));
                        }
                    }
                }
            }
        }
        for s in skip {
            if !used_skips.contains(&s) {
                failures.push(format!("{topic}.md: test-skip names a command the topic doesn't show: {s}"));
            }
        }
    }
    println!("guide examples: {ran} run, {no_audio} of them stopped only for the missing audio engine, {skipped} skipped by a mark");
    assert!(failures.is_empty(), "{} guide examples fail:\n{}", failures.len(), failures.join("\n"));
    assert!(ran > 300, "only {ran} examples ran: the reader lost most of them");
}

#[test]
fn every_command_is_in_the_guide() {
    let mut shown = String::new();
    for (_, text) in topics() {
        for (_, it) in items(&text) {
            if let Item::Command(c, _) = it {
                shown.push_str(&c);
                shown.push('\n');
            }
        }
    }
    let lines: Vec<&str> = shown.lines().collect();
    let has = |cmd: &str, word: Option<&str>| {
        lines.iter().any(|l| {
            let mut w = l.split_whitespace();
            w.next() == Some(cmd)
                && match word {
                    None => true,
                    Some(x) => l.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_')).any(|t| t == x),
                }
        })
    };
    let left_out: BTreeSet<&str> = NOT_IN_GUIDE.iter().map(|(c, _)| *c).collect();
    let mut missing = vec![];
    for c in COMMANDS {
        if !has(c.name, None) {
            if !left_out.contains(c.name) {
                missing.push(c.name.to_string());
            }
            continue;
        }
        for u in c.usage {
            // the literal words of the form: `clip move|copy <track> ...` has move and copy
            for tok in u.split_whitespace().skip(1) {
                if tok.contains('<') || tok.contains('[') || tok.contains('=') || tok.contains('"') || tok.contains(']') {
                    break;
                }
                for word in tok.split('|') {
                    if word.is_empty() || !word.chars().all(|ch| ch.is_ascii_lowercase() || ch == '_') {
                        continue;
                    }
                    let key = format!("{} {word}", c.name);
                    if !left_out.contains(key.as_str()) && !has(c.name, Some(word)) {
                        missing.push(key);
                    }
                }
            }
        }
    }
    missing.sort();
    missing.dedup();
    assert!(missing.is_empty(), "no topic of docs/guide shows these commands or forms:\n{}", missing.join("\n"));
}

#[test]
fn instrument_names_exist() {
    let mut known: BTreeSet<String> = recorded().iter().map(|(_, t)| t["name"].as_str().unwrap().to_lowercase()).collect();
    for g in music_model::builtin::GENERATED.iter() {
        known.insert(g.name.to_lowercase());
    }
    for p in music_model::builtin::presets("synth") {
        known.insert(p.to_lowercase());
    }
    for (word, _, _) in music_model::builtin::KINDS {
        known.insert(word.to_string());
    }
    let re = regex::Regex::new(r#"instrument="([^"<]+)""#).unwrap();
    let mut bad = vec![];
    let mut n = 0;
    for (topic, text) in topics() {
        for m in re.captures_iter(&text) {
            n += 1;
            let name = m[1].to_lowercase();
            if name.starts_with("plugin:") {
                continue;
            }
            if !known.contains(&name) {
                bad.push(format!("{topic}.md: instrument=\"{}\"", &m[1]));
            }
        }
    }
    assert!(bad.is_empty(), "the guide loads instruments the app doesn't have:\n{}", bad.join("\n"));
    assert!(n > 10, "only {n} instrument names read");
}
