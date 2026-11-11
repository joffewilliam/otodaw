//! The `instruments` search on an invented set of plugins (docs/guide/sounds.md, "Choosing an
//! instrument"). Each sound has invented test results, most of them kept, so the tests don't
//! depend on what is installed on this computer.
//!
//! The plugins:
//! - `Wave Synth`: 40 leads `Leads/L01` to `Leads/L40` with different measured sounds, some leads
//!   with special names, basses and pads.
//! - `Big Orchestra`: filed under `Instrument|Synth` like a real orchestra plugin is.
//! - `Lone Piano`: no preset list, only its default sound.

use music_model::commands::{tokenize, Env, Session};
use music_model::seams::*;
use music_model::settings::{self, Settings};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

const WAVE: &str = "vst3:WAVE0000";
const ORCH: &str = "vst3:ORCH0000";
const LONE: &str = "vst3:LONE0000";
const SFZ: &str = "vst3:SFZ00000";

thread_local! {
    /// Test notes played on this thread (each test runs on its own).
    static TESTED: Cell<usize> = const { Cell::new(0) };
}

fn wave_presets() -> Vec<String> {
    let mut out: Vec<String> = vec!["Init".into()];
    out.extend((1..=40).map(|i| format!("Leads/L{i:02}")));
    for p in ["Leads/Bright Star", "Leads/Zz Last", "Leads/Off Key", "Leads/Octave Down", "Leads/Silent", "Leads/Not Kept", "Bass/Sub Growl", "Bass/Reese", "Pads/Glass Air", "Keys/Dream EP"] {
        out.push(p.into());
    }
    out
}

fn orch_presets() -> Vec<String> {
    ["Bass Flute - Long", "Violins 1 - Long", "Violins 1 - Short", "Violins 1 - Tremolo", "Violins 1 - Pizzicato", "Violins 1 - Legato", "Celli - Long", "Celli - Short"].iter().map(|s| s.to_string()).collect()
}

fn facts(tone: &str, attack_ms: i64, sustains: bool, print: &str) -> SoundFacts {
    SoundFacts { sounds: true, low: 24, high: 96, attack_ms, sustains, tone: tone.into(), fingerprint: print.into(), ..Default::default() }
}

/// What a test note of each sound shows.
fn facts_of(id: &str, preset: Option<&str>) -> SoundFacts {
    let name = preset.unwrap_or("");
    let print = format!("{id}/{name}");
    if let Some(n) = name.strip_prefix("Leads/L").and_then(|n| n.parse::<usize>().ok()) {
        // L01 to L40: warm mostly, every fifth dark, every seventh bright
        let tone = if n % 7 == 0 { "bright" } else if n % 5 == 0 { "dark" } else { "warm" };
        return facts(tone, [2, 8, 60, 250][n % 4], n % 3 != 0, &print);
    }
    match name {
        // named bright, measures dark
        "Leads/Bright Star" => facts("dark", 2, true, &print),
        "Leads/Zz Last" => facts("bright", 2, false, &print),
        "Leads/Off Key" => SoundFacts { mean_hz: 900.0, pitch: "follows".into(), off_semis: 7, ..facts("warm", 2, true, &print) },
        "Leads/Octave Down" => SoundFacts { mean_hz: 900.0, pitch: "follows".into(), off_semis: -12, ..facts("warm", 2, true, &print) },
        "Leads/Silent" => SoundFacts { sounds: false, ..Default::default() },
        "Pads/Glass Air" => facts("bright", 300, true, &print),
        "Bass Flute - Long" => facts("warm", 80, true, &print),
        n if n.starts_with("Bass/") => facts("dark", 5, true, &print),
        n if n.ends_with("Short") || n.ends_with("Pizzicato") => facts("warm", 5, false, &print),
        _ => facts("warm", 40, true, &print),
    }
}

struct FakePlugins;

impl Plugins for FakePlugins {
    fn list(&mut self) -> SR<Vec<PluginDesc>> {
        let d = |id: &str, name: &str, category: &str| PluginDesc { id: id.into(), name: name.into(), vendor: "Fake Audio".into(), version: "1.0.0".into(), format: "vst3".into(), kind: "instrument".into(), category: category.into() };
        Ok(vec![d(WAVE, "Wave Synth", "Instrument|Synth"), d(ORCH, "Big Orchestra", "Instrument|Synth"), d(LONE, "Lone Piano", "Instrument|Piano"), d(SFZ, "sfizz", "Instrument|Sampler")])
    }
    fn params(&mut self, _: &str) -> SR<Vec<PluginParamDesc>> {
        Ok(vec![])
    }
    fn presets(&mut self, id: &str) -> SR<Vec<String>> {
        Ok(match id {
            WAVE => wave_presets(),
            ORCH => orch_presets(),
            _ => vec![],
        })
    }
    fn preset_state(&mut self, _: &str, _: &str) -> SR<Vec<u8>> {
        Ok(vec![1])
    }
    fn check_sound(&mut self, id: &str, preset: Option<&str>) -> SR<Option<SoundFacts>> {
        TESTED.with(|t| t.set(t.get() + 1));
        Ok(Some(facts_of(id, preset)))
    }
    /// Every sound has a kept result but `Leads/Not Kept` and the sampled instruments.
    fn kept_sounds(&mut self, sounds: &[(String, Option<String>)]) -> Vec<Option<SoundFacts>> {
        sounds.iter().map(|(id, preset)| (id != SFZ && preset.as_deref() != Some("Leads/Not Kept")).then(|| facts_of(id, preset.as_deref()))).collect()
    }
    fn sampled(&mut self) -> SR<Vec<SampledDesc>> {
        Ok(vec![SampledDesc { plugin: "sfizz".into(), plugin_id: SFZ.into(), name: "felt_piano".into(), about: "soft upright piano".into(), keys: "21-108".into() }])
    }
}

fn fake() -> Box<dyn Plugins> {
    Box::new(FakePlugins)
}

static N: AtomicUsize = AtomicUsize::new(0);

struct T {
    s: Session,
}

impl T {
    fn new(name: &str) -> T {
        set_plugins(fake);
        let dir = std::env::temp_dir().join(format!("daw_rs_instr_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let code: PathBuf = std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap();
        let st = Settings {
            tools: dir.join("tools"),
            projects: dir.join("projects"),
            sample_folders: vec![],
            instrument_folders: vec![],
            plugin_folders: vec![],
            song_folders: vec![dir.clone()],
            reports: dir.join("reports"),
            mcp_port: settings::MCP_PORT,
            file: None,
            code,
        };
        let mut env = Env::new(st);
        env.cache = dir.join("cache");
        let s = Session::new(&dir.join("t.song.toml"), Some("claude"), Rc::new(env), Rc::new(RefCell::new(Backends::none()))).unwrap();
        let mut t = T { s };
        t.run("new key=\"C minor\" bpm=120 bars=8");
        TESTED.with(|t| t.set(0));
        t
    }
    fn run(&mut self, line: &str) -> Vec<String> {
        self.s.run(&tokenize(line).unwrap()).unwrap_or_else(|e| panic!("'{line}' failed: {e}"))
    }
}

/// The rows under the heading that starts with `title`.
fn rows<'a>(out: &'a [String], title: &str) -> Vec<&'a str> {
    let at = out.iter().position(|l| l.starts_with(title)).unwrap_or_else(|| panic!("no '{title}' in {out:?}"));
    out[at + 1..].iter().take_while(|l| l.starts_with("  ")).map(|l| l.trim()).collect()
}

fn heading<'a>(out: &'a [String], title: &str) -> &'a str {
    out.iter().find(|l| l.starts_with(title)).unwrap_or_else(|| panic!("no '{title}' in {out:?}"))
}

/// `Leads/L07` from a row.
fn preset(row: &str) -> &str {
    row.split("preset=\"").nth(1).and_then(|r| r.split('"').next()).unwrap_or(row)
}

#[test]
fn the_count_says_how_many_fit_and_the_pages_list_them_all_once() {
    let mut e = T::new("pages");
    let p1 = e.run("instruments lead");
    // 40 numbered leads, Bright Star, Zz Last, Octave Down and Not Kept; not Silent, not Off Key
    assert_eq!(heading(&p1, "Plugins"), "Plugins, 1-10 of 44 that fit:");
    assert_eq!(p1.last().unwrap(), "Next rows: instruments lead page=2");
    let mut all: Vec<String> = vec![];
    for page in 1..=5 {
        let out = e.run(&format!("instruments lead page={page}"));
        let got = rows(&out, "Plugins");
        assert_eq!(got.len(), if page < 5 { 10 } else { 4 }, "page {page}: {out:?}");
        all.extend(got.iter().map(|r| preset(r).to_string()));
        assert_eq!(out.iter().any(|l| l.starts_with("Next rows:")), page < 5, "page {page}: {out:?}");
    }
    assert_eq!(heading(&e.run("instruments lead page=5"), "Plugins"), "Plugins, 41-44 of 44 that fit:");
    let mut unique = all.clone();
    unique.sort();
    unique.dedup();
    assert_eq!((all.len(), unique.len()), (44, 44), "{all:?}");
    assert!(!all.iter().any(|p| p == "Leads/Silent" || p == "Leads/Off Key" || p == "Init"), "{all:?}");
    // a page past the end says so
    let past = e.run("instruments lead page=9");
    assert_eq!(heading(&past, "Plugins"), "Plugins, no more than the 44 on the pages before:");
    assert_eq!(rows(&past, "Plugins"), ["none"]);
    assert!(e.s.run(&tokenize("instruments lead page=x").unwrap()).is_err());
}

#[test]
fn rows_that_fit_equally_are_different_sounds_not_the_first_names() {
    let mut e = T::new("spread");
    let out = e.run("instruments lead");
    let first = rows(&out, "Plugins");
    let names: Vec<&str> = first.iter().map(|r| preset(r)).collect();
    let by_name: Vec<String> = (1..=10).map(|i| format!("Leads/L{i:02}")).collect();
    assert_ne!(names, by_name.iter().map(String::as_str).collect::<Vec<_>>());
    for said in ["(dark,", "(warm,", "(bright,", "sustains", "fades", "attack 2 ms", "attack 250 ms"] {
        assert!(first.iter().any(|r| r.contains(said)), "no row with '{said}' in {first:?}");
    }
    // the same search gives the same rows
    assert_eq!(e.run("instruments lead"), out);
}

#[test]
fn a_described_sound_changes_the_rows_and_a_dark_sound_does_not_lead_for_bright() {
    let mut e = T::new("described");
    let plain = e.run("instruments lead");
    let bright = e.run("instruments bright lead");
    assert_ne!(rows(&plain, "Plugins"), rows(&bright, "Plugins"));
    // the same leads fit; the bright ones come first
    assert_eq!(heading(&bright, "Plugins"), "Plugins, 1-10 of 44 that fit:");
    let got = rows(&bright, "Plugins");
    // L07, L14, L21, L28, L35 and Zz Last measure bright
    assert!(got[..6].iter().all(|r| r.contains("(bright,")), "{got:?}");
    assert!(got[6..].iter().all(|r| !r.contains("(bright,")), "{got:?}");
    // Zz Last sorts after every other lead by name: its kept result was read all the same
    assert!(got[..6].iter().any(|r| preset(r) == "Leads/Zz Last"), "{got:?}");
    // Bright Star has the word in its name and measures dark
    let star = (1..=5).flat_map(|p| e.run(&format!("instruments bright lead page={p}"))).position(|l| l.contains("Leads/Bright Star")).unwrap();
    assert!(star > 6, "{star}");
    // a pad is not a lead, however bright
    assert!(!(1..=5).flat_map(|p| e.run(&format!("instruments bright lead page={p}"))).any(|l| l.contains("Pads/Glass Air")));

    let plucked = e.run("instruments glassy plucked lead with a slow tail");
    assert_ne!(rows(&plain, "Plugins"), rows(&plucked, "Plugins"));
    // plucked: a fast attack and a note that fades
    let top = rows(&plucked, "Plugins");
    assert!(top[..5].iter().all(|r| r.contains("fades") && (r.contains("attack 2 ms") || r.contains("attack 8 ms"))), "{top:?}");
    // nothing is named glassy and no measurement is called that; the kept results don't say how long a fading note lasts
    assert!(plucked.contains(&"No name and no measurement matched: glassy, slow tail. Say it another way.".to_string()), "{plucked:?}");
    assert!(!plain.iter().any(|l| l.starts_with("No name")), "{plain:?}");
}

#[test]
fn a_plugin_category_does_not_count_for_its_presets() {
    let mut e = T::new("category");
    // Big Orchestra is filed under Instrument|Synth
    let synth: Vec<String> = (1..=6).flat_map(|p| e.run(&format!("instruments synth page={p}"))).collect();
    assert!(synth.iter().any(|l| l.contains("plugin:\"Wave Synth\"")), "{synth:?}");
    assert!(!synth.iter().any(|l| l.contains("Big Orchestra")), "{synth:?}");
    let out = e.run("instruments synth bass");
    let got = rows(&out, "Plugins");
    assert_eq!(got.iter().map(|r| preset(r)).take(2).collect::<Vec<_>>(), ["Bass/Reese", "Bass/Sub Growl"], "{got:?}");
    let flute = got.iter().position(|r| r.contains("Bass Flute"));
    assert!(flute.is_none_or(|i| i >= 2), "{got:?}");
}

#[test]
fn kept_results_are_read_and_only_sounds_without_one_are_tested() {
    let mut e = T::new("kept");
    let out = e.run("instruments lead");
    // Leads/Not Kept is the one lead with no kept result; Lone Piano's default sound has one
    assert_eq!(TESTED.with(|t| t.get()), 1, "{out:?}");
    let all: Vec<String> = (1..=5).flat_map(|p| e.run(&format!("instruments lead page={p}"))).collect();
    assert!(all.iter().any(|l| l.contains("Leads/Not Kept\" (warm, sustains, attack 40 ms")), "{all:?}");
}

#[test]
fn rows_say_what_the_pitch_does_and_default_sounds_are_listed() {
    let mut e = T::new("pitch");
    let all: Vec<String> = (1..=5).flat_map(|p| e.run(&format!("instruments lead page={p}"))).collect();
    assert!(all.iter().any(|l| l.contains("Leads/Octave Down\" (warm, sustains, attack 2 ms, plays notes 24-96, sounds an octave lower than written)")), "{all:?}");
    assert!(!all.iter().any(|l| l.contains("Leads/Off Key")), "{all:?}");
    // a plugin with no preset list: named by the search, it is a row; otherwise it is listed apart
    let lead = e.run("instruments lead");
    assert_eq!(rows(&lead, "Other plugins"), ["track set <track> instrument=plugin:\"Lone Piano\" (warm, sustains, attack 40 ms, plays notes 24-96)"]);
    let piano = e.run("instruments piano");
    assert!(rows(&piano, "Plugins").iter().any(|r| r.starts_with("track set <track> instrument=plugin:\"Lone Piano\" (")), "{piano:?}");
    assert!(!piano.iter().any(|l| l.starts_with("Other plugins")), "{piano:?}");
    assert_eq!(heading(&piano, "Sampled instruments"), "Sampled instruments, 1 that fits:");
    // the built-ins are one more choice, not a last resort
    let synth = e.run("instruments synth");
    assert_eq!(heading(&synth, "Built-in"), "Built-in, 1 that fits, to build a sound yourself (guide topic synth) or play your own samples:");
    assert!(!synth.iter().any(|l| l.contains("only if") || l.contains("nothing above")), "{synth:?}");
    assert_eq!(rows(&piano, "Sampled instruments"), ["felt_piano, soft upright piano, MIDI notes 21-108: track set <track> instrument=plugin:\"sfizz\" preset=\"felt_piano\" (warm, sustains, attack 40 ms, plays notes 24-96)"]);
}

#[test]
fn one_instrument_played_many_ways_does_not_fill_the_first_rows() {
    let mut e = T::new("ways");
    let out = e.run("instruments strings");
    let got = rows(&out, "Plugins");
    // violin, viola and cello are strings: Violins 1 has five ways of playing, Celli two
    assert_eq!(heading(&out, "Plugins"), "Plugins, 7 that fit:");
    assert!(got[..2].iter().any(|r| preset(r).starts_with("Celli")) && got[..2].iter().any(|r| preset(r).starts_with("Violins 1")), "{got:?}");
}

#[test]
fn a_search_that_only_describes_reads_every_sound() {
    let mut e = T::new("describes");
    let out = e.run("instruments bright slow attack");
    let got = rows(&out, "Plugins");
    // the three sounds that are bright with a slow attack come first, whatever kind they are
    let mut first: Vec<&str> = got[..3].iter().map(|r| preset(r)).collect();
    first.sort();
    assert_eq!(first, ["Leads/L07", "Leads/L35", "Pads/Glass Air"], "{out:?}");
    assert!(got[3..].iter().all(|r| !(r.contains("(bright,") && (r.contains("attack 250 ms") || r.contains("attack 300 ms")))), "{out:?}");
    assert!(!out.iter().any(|l| l.starts_with("No name")), "{out:?}");
}
