//! The command guide for the agent (docs/guide): a small index, and one file per topic. The
//! `guide` tool gives the index, or one topic by name. Each file is built into the program; the
//! code folder's copy is read first, so the guide stays current while the tools change. The
//! word bank parts are hidden where the word bank is off (`word_bank::visible_guide`).
//!
//! A topic file may hold marks for the test that runs the guide's examples
//! (`model/tests/guide_examples.rs`): lines that start with `<!-- test-`. They are taken out
//! before an agent reads the topic, and the size limits count what is left.

use crate::settings::Settings;

/// The longest index the `guide` tool may give, in characters. It is the last part of every
/// agent's instructions, so it stays a list: one line a topic.
pub const INDEX_LIMIT: usize = 4500;
/// The longest `tools::INSTRUCTIONS`, in characters. It was 3500 while it held only the tool
/// rules. It now also holds what makes music sound played and arranged (parts, register, harmony,
/// melody, playing, rhythm, balance, form): eight short lists that every model needs before its
/// first note, because a model that doesn't know to look for a topic never reads it. The whole
/// text (`tools::instructions`: this, what the computer has, the index) stays under
/// `WHOLE_LIMIT`, about 4,500 tokens, sent once a session.
pub const INSTRUCTIONS_LIMIT: usize = 9000;
/// The longest whole text an agent works from, in characters.
pub const WHOLE_LIMIT: usize = 18000;
/// The longest topic file, in characters.
pub const TOPIC_LIMIT: usize = 9000;

const INDEX: &str = include_str!("../../../../docs/guide/index.md");

macro_rules! topics {
    ($($name:literal),+ $(,)?) => {
        &[$(($name, include_str!(concat!("../../../../docs/guide/", $name, ".md")))),+]
    };
}

/// The topics as built, in the index's order.
const TOPICS: &[(&str, &str)] = topics![
    "running",
    "song",
    "plan",
    "theory",
    "chords",
    "orchestration",
    "genres",
    "riddim",
    "sounds",
    "synth",
    "synth_recipes",
    "synth_drums",
    "layers",
    "samples",
    "slices",
    "tracks",
    "clips",
    "audio_clips",
    "notes",
    "writing",
    "performance",
    "roll",
    "patterns",
    "named_patterns",
    "arranging",
    "effects",
    "effect_types",
    "automation",
    "mixing",
    "render",
    "levels",
    "key",
    "done",
    "vocals",
    "word_bank",
    "user",
    "projects",
];

fn folder(s: &Settings) -> std::path::PathBuf {
    s.code.join("docs").join("guide")
}

/// A topic name is lower-case letters, digits and `_`, so it can't name a file outside the folder.
fn is_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// One file as these settings may show it: the code folder's copy, else the built one. None when
/// there is no such file, or nothing of it is left to show.
fn read(s: &Settings, name: &str, built: Option<&str>) -> Option<String> {
    let text = std::fs::read_to_string(folder(s).join(format!("{name}.md"))).ok().or_else(|| built.map(str::to_string))?;
    let text = without_test_marks(&crate::word_bank::visible_guide(s, text));
    (!text.trim().is_empty()).then_some(text)
}

/// `text` without the lines that are marks for the examples test (`<!-- test-... -->`), and
/// without the empty line a block of them leaves behind.
pub fn without_test_marks(text: &str) -> String {
    if !text.contains("<!-- test-") {
        return text.to_string();
    }
    let mut out: Vec<&str> = vec![];
    let mut cut = false;
    for line in text.split('\n') {
        if line.trim_start().starts_with("<!-- test-") {
            cut = true;
            continue;
        }
        // one empty line stays between what was above the marks and what is below them
        if cut && line.trim().is_empty() && out.last().is_some_and(|l| l.trim().is_empty()) {
            continue;
        }
        cut = false;
        out.push(line);
    }
    out.join("\n")
}

fn built(name: &str) -> Option<&'static str> {
    TOPICS.iter().find(|(n, _)| *n == name).map(|(_, t)| *t)
}

/// The index: how commands are run, the order of work and the list of topics.
pub fn index(s: &Settings) -> String {
    read(s, "index", Some(INDEX)).unwrap_or_default()
}

/// The topics these settings can show: the built ones in the index's order, then any other file
/// in the code folder's `docs/guide`.
pub fn topics(s: &Settings) -> Vec<String> {
    let mut names: Vec<String> = TOPICS.iter().map(|(n, _)| n.to_string()).collect();
    let mut more: Vec<String> = std::fs::read_dir(folder(s))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let stem = p.file_stem()?.to_str()?.to_string();
            (p.extension().and_then(|x| x.to_str()) == Some("md") && is_name(&stem) && stem != "index" && !names.contains(&stem)).then_some(stem)
        })
        .collect();
    more.sort();
    names.extend(more);
    names.retain(|n| read(s, n, built(n)).is_some());
    names
}

/// One topic's text, or an error that lists the topic names.
pub fn topic(s: &Settings, name: &str) -> Result<String, String> {
    let name = name.trim().trim_end_matches(".md").to_ascii_lowercase().replace([' ', '-'], "_");
    if name == "index" {
        return Ok(index(s));
    }
    // not a file: the agent's whole instructions again, for a session that has lost them
    if name == "instructions" {
        return Ok(super::tools::instructions(s));
    }
    is_name(&name)
        .then(|| read(s, &name, built(&name)))
        .flatten()
        .ok_or_else(|| format!("No guide topic '{name}'. The topics are: {}.", topics(s).join(", ")))
}

/// The topic names an index's list names: its lines that start with "- `name`:".
pub fn listed(index: &str) -> Vec<String> {
    index.lines().filter_map(|l| l.strip_prefix("- `")?.split_once("`:").map(|(n, _)| n.to_string())).filter(|n| is_name(n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Settings with an empty code folder (so the built files are read) and the word bank on or off.
    fn settings(tag: &str, word_bank: bool) -> (Settings, PathBuf) {
        let d = std::env::temp_dir().join(format!("guide_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        if word_bank {
            std::fs::create_dir_all(d.join("word_bank_venv")).unwrap();
        }
        let mut s = Settings::load_from(&d.join("none.toml"), &d).unwrap();
        s.tools = d.clone();
        (s, d)
    }

    #[test]
    fn the_index_is_small_and_names_every_topic() {
        for on in [false, true] {
            let (s, d) = settings(if on { "index_on" } else { "index_off" }, on);
            let i = index(&s);
            assert!(i.starts_with("# Song agent guide"), "{}", &i[..40.min(i.len())]);
            assert!(i.chars().count() <= INDEX_LIMIT, "the index has {} characters", i.chars().count());
            for part in ["## Run commands", "## Order of work", "## Topics", "`help <command>` prints the usage and examples", "`guide <topic>` and `levels <bars|section|all>` also work as lines of a batch."] {
                assert!(i.contains(part), "the index lacks {part}");
            }
            // the index lists exactly the topics there are, and each one has text
            assert_eq!(listed(&i), topics(&s));
            for name in listed(&i) {
                let t = topic(&s, &name).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert!(t.trim_start().trim_start_matches("<!-- word-bank -->").trim_start().starts_with("# "), "{name} has no title");
            }
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn every_topic_file_is_short() {
        assert_eq!(TOPICS.len(), 37);
        for (name, text) in TOPICS {
            let n = without_test_marks(text).chars().count();
            assert!(n <= TOPIC_LIMIT, "{name} has {n} characters");
            assert!(n > 200, "{name} is nearly empty");
        }
    }

    /// The instructions are in every agent's context for the whole session.
    #[test]
    fn the_instructions_are_short_and_name_topics_that_exist() {
        let ins = crate::mcp::tools::INSTRUCTIONS;
        assert!(ins.chars().count() <= INSTRUCTIONS_LIMIT, "the instructions have {} characters", ins.chars().count());
        let named = crate::mcp::inventory::topics_named(ins);
        for name in &named {
            assert!(TOPICS.iter().any(|(n, _)| n == name), "the instructions name the topic '{name}', which the guide lacks");
        }
        assert!(named.len() >= 6, "{named:?}");
        assert!(!ins.contains("daw.py"));
        // one text for every model: nothing in it is worded for one of them
        for word in ["Claude", "Codex", "GPT", "Anthropic", "OpenAI", "Gemini", "Ollama"] {
            assert!(!ins.contains(word), "the instructions name {word}");
        }
        // the music knowledge and the working rules are both there
        for part in ["## Tools", "## How to work", "## How music works", "Parts:", "Register:", "Harmony:", "Melody:", "Playing:", "Rhythm:", "Balance:", "Form:", "one section at a time"] {
            assert!(ins.contains(part), "the instructions lack {part}");
        }
    }

    /// The whole text: the instructions, what the computer has, then the index. Every topic is
    /// named in it, so no tool is one an agent has to stumble on.
    #[test]
    fn the_whole_text_names_every_topic_and_is_what_the_topic_instructions_gives() {
        for on in [false, true] {
            let (s, d) = settings(if on { "whole_on" } else { "whole_off" }, on);
            let whole = crate::mcp::tools::instructions(&s);
            assert!(whole.chars().count() <= WHOLE_LIMIT, "the whole text has {} characters", whole.chars().count());
            assert!(whole.starts_with(crate::mcp::tools::INSTRUCTIONS));
            let (have, index_at) = (whole.find("## What you have").unwrap(), whole.find("# Song agent guide").unwrap());
            assert!(have < index_at);
            assert!(whole.ends_with(index(&s).trim_end()));
            assert_eq!(topic(&s, "instructions").unwrap(), whole);
            // before the index, the text says what each topic is for
            let named = crate::mcp::inventory::topics_named(&whole[..index_at]);
            for name in topics(&s) {
                assert!(named.contains(&name), "the topic '{name}' is named nowhere in the instructions before the index: give it a line in mcp/inventory.rs");
            }
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn the_marks_of_the_examples_test_are_not_shown() {
        let (s, d) = settings("marks", false);
        let mut marked = 0;
        for (name, text) in TOPICS {
            marked += usize::from(text.contains("<!-- test-"));
            if let Ok(t) = topic(&s, name) {
                assert!(!t.contains("<!-- test-"), "{name} shows a test mark");
                assert!(!t.contains("\n\n\n"), "{name} has two empty lines in a row");
            }
        }
        assert!(marked > 5, "only {marked} topics have marks: the examples test reads them");
        assert_eq!(without_test_marks("# T\n\n<!-- test-setup: track add a -->\n<!-- test-skip: x :: y -->\n\ntext\n"), "# T\n\ntext\n");
        assert_eq!(without_test_marks("a\n<!-- test-setup: b -->\n```\nc\n```\n"), "a\n```\nc\n```\n");
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn an_unknown_topic_lists_the_topics() {
        let (s, d) = settings("unknown", false);
        let e = topic(&s, "drums").unwrap_err();
        assert!(e.starts_with("No guide topic 'drums'. The topics are: running, song, "), "{e}");
        assert!(e.contains("named_patterns") && e.ends_with("user, projects."), "{e}");
        // a name can't reach a file outside the folder
        std::fs::write(d.join("secret.md"), "secret").unwrap();
        for bad in ["../secret", "..\\secret", "", "a/b"] {
            assert!(topic(&s, bad).is_err(), "{bad}");
        }
        // the name's case, a file ending and a space or - for _ are all read
        for same in ["Named Patterns", "named-patterns", "named_patterns.md", " named_patterns "] {
            assert_eq!(topic(&s, same), topic(&s, "named_patterns"), "{same}");
        }
        assert_eq!(topic(&s, "index").unwrap(), index(&s));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_word_bank_is_hidden_where_it_is_off() {
        let (off, d) = settings("wb_off", false);
        let i = index(&off);
        assert!(!i.contains("word_bank") && !i.contains("word-bank") && !i.contains("`words`"), "{i}");
        assert!(!topics(&off).contains(&"word_bank".to_string()));
        let e = topic(&off, "word_bank").unwrap_err();
        assert!(e.starts_with("No guide topic 'word_bank'.") && !e.contains("word_bank,") && !e.contains("words place"), "{e}");
        for name in topics(&off) {
            let t = topic(&off, &name).unwrap();
            assert!(!t.contains("words place") && !t.contains("word-bank"), "{name} shows the word bank");
        }
        let _ = std::fs::remove_dir_all(d);

        let (on, d) = settings("wb_on", true);
        assert!(index(&on).contains("- `word_bank`:"));
        assert!(topics(&on).contains(&"word_bank".to_string()));
        assert!(topic(&on, "word_bank").unwrap().contains("words place"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn the_code_folders_files_come_first() {
        let (mut s, d) = settings("disk", false);
        s.code = d.join("code");
        let g = s.code.join("docs").join("guide");
        std::fs::create_dir_all(&g).unwrap();
        std::fs::write(g.join("index.md"), "# Index on disk\n\n- `tracks`: a\n<!-- word-bank -->\n- `word_bank`: b\n<!-- /word-bank -->\n- `extra`: c\n").unwrap();
        std::fs::write(g.join("tracks.md"), "# Tracks on disk\n<!-- word-bank -->\nsecret\n<!-- /word-bank -->\n").unwrap();
        std::fs::write(g.join("extra.md"), "# A topic only on disk\n").unwrap();
        assert_eq!(index(&s), "# Index on disk\n\n- `tracks`: a\n- `extra`: c\n");
        assert_eq!(topic(&s, "tracks").unwrap(), "# Tracks on disk\n");
        assert_eq!(topic(&s, "extra").unwrap(), "# A topic only on disk\n");
        // a topic with no file there is the built one
        assert!(topic(&s, "clips").unwrap().starts_with("# Clips"));
        assert_eq!(topics(&s).last().map(String::as_str), Some("extra"));
        let _ = std::fs::remove_dir_all(d);
    }
}
