//! Instruments that load by name (docs/instrument_files.md, docs/model.md "Instruments by name"):
//! `track set <t> instrument="Grand piano"`, a start of the name, what an unknown or unclear name
//! says, the values, automation, the song file, a song whose instrument isn't installed, the rows
//! of `instruments` (the order, a kit's keys, the measured sound), the octave new notes get, and
//! what `sample` and `plugin:` say about an instrument.
//!
//! The instrument folders hold definitions only: nothing here reads audio.
//!
//! Run: cargo test -p music-model --test named_instruments

use music_model::commands::{tokenize, Env, Session};
use music_model::seams::*;
use music_model::settings::{self, Settings};
use music_model::song::Song;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

static N: AtomicUsize = AtomicUsize::new(0);

fn code() -> PathBuf {
    std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn pitched(name: &str, family: &str, words: &str, lo: u8, hi: u8) -> String {
    format!(
        "name = \"{name}\"\nfamily = \"{family}\"\nkind = \"pitched\"\nwords = [{words}]\nrange = [{lo}, {hi}]\nlicence = \"CC0-1.0\"\ngain_db = -6\n\n[envelope]\nattack_ms = 3\nrelease_ms = 300\n\n[[zones]]\nfile = \"a.wav\"\nroot = 60\nkeys = [{lo}, {hi}]\n"
    )
}

const KIT: &str = "name = \"Rock kit\"\nfamily = \"drums\"\nkind = \"kit\"\nlicence = \"CC0-1.0\"\n\n[sound]\ntone = \"dark\"\nattack_ms = 2\nsustains = false\ndecay_ms = 300\nlow = 36\nhigh = 63\n\n[key_names]\n36 = \"Kick\"\n42 = \"Closed hi-hat\"\n46 = \"Open hi-hat\"\n56 = \"Cowbell\"\n62 = \"Mute high conga\"\n63 = \"Open high conga\"\n\n[[zones]]\nfile = \"kick.wav\"\nroot = 36\n\n[[zones]]\nfile = \"hat_closed.wav\"\nroot = 42\nchoke = 1\n\n[[zones]]\nfile = \"hat_open.wav\"\nroot = 46\nchoke = 1\n\n[[zones]]\nfile = \"cowbell.wav\"\nroot = 56\n\n[[zones]]\nfile = \"conga_mute.wav\"\nroot = 62\n\n[[zones]]\nfile = \"conga_open.wav\"\nroot = 63\n";

/// The keys of `KIT` as lists show them.
const KIT_KEYS: &str = "keys C2 Kick, F#2 Closed hi-hat, A#2 Open hi-hat, G#3 Cowbell, D4 Mute high conga, D#4 Open high conga";

/// `text` with a `[sound]` table: what a build measured.
fn with_sound(text: &str, sound: &str) -> String {
    text.replace("\n[envelope]", &format!("\n[sound]\n{sound}\n\n[envelope]"))
}

/// One folder of instruments for every test of this file, written once.
fn instruments() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("daw_rs_named_{}_instruments", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |id: &str, text: &str| {
            std::fs::create_dir_all(dir.join(id)).unwrap();
            std::fs::write(dir.join(id).join("instrument.toml"), text).unwrap();
        };
        put("grand_piano", &pitched("Grand piano", "piano", "\"acoustic\", \"concert\"", 21, 108));
        put("grand_organ", &pitched("Grand organ", "organ", "\"church\", \"keys\"", 36, 96));
        put("electric_piano", &pitched("Electric piano", "piano", "\"rhodes\"", 28, 103));
        // the real trombone's range, with the sound a build measured
        put("trombone", &with_sound(&pitched("Trombone", "brass", "", 34, 65), "tone = \"warm\"\nattack_ms = 40\nsustains = true\nmean_hz = 900.0\nlow = 34\nhigh = 65\npitch = \"follows\""));
        put("brass_section", &pitched("Brass section", "brass", "\"ensemble\", \"trombone\", \"trumpet\"", 34, 84));
        // an upright bass: `upright` goes with a piano too, and it is no piano
        put("double_bass_plucked", &with_sound(&pitched("Double bass plucked", "strings", "\"contrabass\", \"upright\", \"pizzicato\"", 28, 60), "tone = \"dark\"\nattack_ms = 6\nsustains = false\ndecay_ms = 600\nlow = 28\nhigh = 60"));
        put("rock_kit", KIT);
        // a definition that doesn't pass its checks: left out, and the search says why
        put("no_zones", "name = \"No zones\"\nfamily = \"piano\"\nkind = \"pitched\"\nlicence = \"CC0-1.0\"\n");
        music_model::instfile::set_folders(Some(vec![dir.clone()]));
        dir
    })
}

const BASE: &str = r#"[song]
name = "t"
bpm = 120
key = "C minor"
bars = 8

[samples.kick]
from = "kick.wav"

[[tracks]]
name = "keys"

[[tracks]]
name = "beat"

[[tracks]]
name = "bus"
kind = "group"

[[clips]]
track = "keys"
bars = [1, 2]
sample = "kick"
notes = "1 3 5 -"
"#;

struct T {
    dir: PathBuf,
    path: PathBuf,
    s: Session,
}

impl T {
    fn new(name: &str) -> T {
        T::with(name, BASE)
    }
    fn with(name: &str, text: &str) -> T {
        instruments();
        let dir = std::env::temp_dir().join(format!("daw_rs_named_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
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
            file: None,
            code: code(),
        };
        let mut env = Env::new(st);
        env.cache = dir.join("cache");
        let path = dir.join("t.song.toml");
        std::fs::write(&path, text).unwrap();
        let s = Session::new(&path, Some("claude"), Rc::new(env), Rc::new(RefCell::new(Backends::none()))).unwrap();
        T { dir, path, s }
    }
    fn run(&mut self, line: &str) -> Vec<String> {
        let toks = tokenize(line).unwrap();
        self.s.run(&toks).unwrap_or_else(|e| panic!("'{line}' failed: {e}"))
    }
    fn fails(&mut self, line: &str, m: &str) -> String {
        let before = std::fs::read_to_string(&self.path).ok();
        match self.s.run(&tokenize(line).unwrap()) {
            Ok(out) => panic!("'{line}' did not fail (expected '{m}'): {out:?}"),
            Err(e) => {
                assert!(e.contains(m), "'{line}': error '{e}' lacks '{m}'");
                assert_eq!(std::fs::read_to_string(&self.path).ok(), before, "'{line}' failed but changed the song file");
                e
            }
        }
    }
    fn text(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap()
    }
    fn inst(&self, track: &str) -> music_model::song::PluginInst {
        Song::load(&self.path).unwrap().instrument(track).unwrap().clone()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn an_instrument_loads_by_its_name_in_any_case_and_by_a_start_of_it() {
    let mut e = T::new("load");
    let out = e.run("track set keys instrument=\"Grand piano\"");
    assert_eq!(out[1], "keys instrument: Grand piano (built-in)", "{out:?}");
    assert!(out.iter().any(|l| l.contains("plugin grand_piano_keys: Grand piano (built-in), plays A0-C8")), "{out:?}");
    assert!(out.iter().any(|l| l.contains("1 note clip now play it")), "{out:?}");
    let p = e.inst("keys");
    assert_eq!((p.key.as_str(), p.id.as_str(), p.format.as_str(), p.name.as_str()), ("grand_piano_keys", "builtin:inst:grand_piano", "builtin", "Grand piano"));
    assert!(p.params.is_empty() && p.samples.is_empty());
    // any case, and a start that only one name has
    e.run("track set keys instrument=\"ELECTRIC piano\"");
    assert_eq!(e.inst("keys").id, "builtin:inst:electric_piano");
    e.run("track set keys instrument=tromb");
    assert_eq!(e.inst("keys").name, "Trombone");
    e.run("track set keys instrument=\"grand p\"");
    assert_eq!(e.inst("keys").id, "builtin:inst:grand_piano");
    // the other kinds are as they were
    e.run("track set keys instrument=synth preset=Pad");
    assert_eq!(e.inst("keys").id, "builtin:synth");
    e.run("track set beat instrument=drums");
    assert_eq!(e.inst("beat").id, "builtin:drums");
    e.run("track set beat instrument=sampler sample=kick");
    assert_eq!(e.inst("beat").id, "builtin:sampler");
}

#[test]
fn an_unclear_or_unknown_name_says_what_is_close() {
    let mut e = T::new("unknown");
    e.fails("track set keys instrument=grand", "'grand' is the start of 2 instruments: \"Grand organ\", \"Grand piano\"; give more of the name");
    e.fails("track set keys instrument=piano", "no instrument 'piano'; close: \"Electric piano\", \"Grand piano\", \"Synth electric piano\"");
    e.fails("track set keys instrument=\"grand pino\"", "close: \"Electric piano\", \"Grand organ\", \"Grand piano\", \"Synth electric piano\"");
    let err = e.fails("track set keys instrument=zither", "no instrument 'zither'; instruments <words> lists the ones that fit");
    assert!(err.contains("instrument=synth, drums, sampler, plugin:"), "{err}");
    e.fails("track set bus instrument=\"Grand piano\"", "'bus' is a group track");
    e.fails("track set keys instrument=\"Grand piano\" format=vst3", "format= goes with instrument=plugin:");
    // a plugin that isn't installed but is an instrument's name: the command that loads it
    e.fails("track set keys instrument=plugin:\"Grand piano\"", "'Grand piano' is a built-in instrument, not a plugin; load it with: track set keys instrument=\"Grand piano\"");
    e.fails("track set keys instrument=plugin:\"instrument/trombone\"", "load it with: track set keys instrument=\"Trombone\"");
}

#[test]
fn its_values_are_set_by_name_kept_in_the_file_and_automated() {
    let mut e = T::new("values");
    e.run("track set keys instrument=\"Grand piano\"");
    let out = e.run("fx keys set instrument volume=-12 attack=20 release=900 \"filter cutoff\"=2500 tune=-0.25 \"velocity sensitivity\"=0.4");
    assert!(out.last().unwrap().contains("set: 0 Volume=-12, 1 Attack=20, 2 Release=900, 3 Cutoff=2500, 4 Tune=-0.25, 5 Velocity sensitivity=0.4"), "{out:?}");
    let text = e.text();
    assert!(text.contains("[plugins.grand_piano_keys]\nname = \"Grand piano\"\nid = \"builtin:inst:grand_piano\"\nformat = \"builtin\"\n"), "{text}");
    // the file writes back the same, and a reload keeps the instrument and its values
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    let p = e.inst("keys");
    assert_eq!(p.params.iter().map(|q| (q.id, q.value.v)).collect::<Vec<_>>(), [(0, -12.0), (1, 20.0), (2, 900.0), (3, 2500.0), (4, -0.25), (5, 0.4)]);
    // a value equal to the file's own is not written: the file's volume is -6, its attack 3
    e.run("fx keys set instrument volume=-6 attack=3 cutoff=default");
    assert_eq!(e.inst("keys").params.iter().map(|q| q.id).collect::<Vec<_>>(), [2, 4, 5]);
    // the same instrument again keeps its values
    e.run("track set keys instrument=\"grand piano\"");
    e.run("fx keys set instrument velocity=0.5");
    assert_eq!(e.inst("keys").params.iter().map(|q| (q.id, q.value.v)).collect::<Vec<_>>(), [(2, 900.0), (4, -0.25), (5, 0.5)]);
    let out = e.run("automate keys Cutoff 1:800 5:6000 fx=instrument");
    assert!(out[0].contains("(instrument: Grand piano)"), "{out:?}");
    e.fails("fx keys set instrument wobble=1", "Grand piano has no parameter 'wobble'; it has volume, attack, release, cutoff, tune, velocity sensitivity");
    e.fails("fx keys set instrument volume=99", "outside");
    e.fails("fx keys set instrument preset=Pad", "has no presets");
    e.fails("fx keys set instrument sample=kick", "has no single sample");
    // undo takes the instrument off again
    e.run("track set beat instrument=trombone");
    e.run("undo");
    assert!(Song::load(&e.path).unwrap().instrument("beat").is_none());
}

#[test]
fn a_kit_lists_its_keys_by_name() {
    let mut e = T::new("kit");
    let out = e.run("track set beat instrument=\"rock kit\"");
    assert!(out.iter().any(|l| l.contains(&format!("plugin rock_kit_beat: Rock kit (built-in), {KIT_KEYS}"))), "{out:?}");
    // a kit's hits follow velocity a little less than a held note: 0.8 is its own value
    e.run("fx beat set instrument velocity=0.8");
    assert!(e.inst("beat").params.is_empty());
}

#[test]
fn a_song_with_an_instrument_that_is_not_installed_opens_and_says_which() {
    let text = format!(
        "{}\n[plugins.harp_keys]\nname = \"Concert harp\"\nid = \"builtin:inst:concert_harp\"\nformat = \"builtin\"\nparams = [\n  {{ id = 0, name = \"Volume\", value = -3.0 }},\n]\n",
        BASE.replace("name = \"keys\"\n", "name = \"keys\"\ninstrument = \"harp_keys\"\n").replace("sample = \"kick\"\nnotes", "sample = \"\"\nnotes")
    );
    // the plugin table goes before the tracks in a song file
    let sg = Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}\n{text}"));
    let mut e = T::with("missing", &sg.dumps());
    let out = e.run("tracks");
    assert!(out.iter().any(|l| l.contains("instrument Concert harp (built-in, not installed: it plays silence)")), "{out:?}");
    // its values can still be set, and the other tracks take instruments
    e.run("fx keys set instrument volume=-9");
    assert_eq!(e.inst("keys").params[0].value.v, -9.0);
    e.run("track set beat instrument=\"Rock kit\"");
    // loading one that is installed replaces it
    e.run("track set keys instrument=\"Grand piano\"");
    assert_eq!(e.inst("keys").id, "builtin:inst:grand_piano");
}

#[test]
fn the_search_lists_them_under_their_own_heading_with_the_command_that_loads_each() {
    let mut e = T::new("search");
    let out = e.run("instruments piano");
    let at = |head: &str| out.iter().position(|l| l.starts_with(head)).unwrap_or_else(|| panic!("no '{head}' in {out:?}"));
    // the pianos, then the organs: `instruments` lists a related kind after the kind asked for.
    // Of the rows, one is the generated drawbar organ (generated_instruments.rs checks its row)
    // and one is a synth preset; the rows here are the instrument files.
    assert_eq!(out[at("Instruments")], "Instruments, 5 that fit:", "{out:?}");
    assert!(at("Instruments") < at("Plugins") && at("Plugins") < at("Built-in"));
    let rows: Vec<&String> = out[at("Instruments") + 1..at("Plugins")].iter().filter(|r| is_file(r)).collect();
    assert_eq!(rows, ["  track set <track> instrument=\"Grand piano\"", "  track set <track> instrument=\"Electric piano\"", "  track set <track> instrument=\"Grand organ\""], "{out:?}");
    // the row's command loads it
    e.run(&rows[0].trim().replace("<track>", "keys"));
    assert_eq!(e.inst("keys").id, "builtin:inst:grand_piano");
    // by family, by a search word, by a related word
    let named = |e: &mut T, words: &str| -> Vec<String> {
        let out = e.run(&format!("instruments {words}"));
        let a = out.iter().position(|l| l.starts_with("Instruments")).unwrap();
        let b = out.iter().position(|l| l.starts_with("Plugins")).unwrap();
        let rows: Vec<String> = out[a + 1..b].iter().filter(|r| is_file(r)).cloned().collect();
        if rows.is_empty() {
            vec!["  none".to_string()]
        } else {
            rows
        }
    };
    assert_eq!(named(&mut e, "brass"), ["  track set <track> instrument=\"Brass section\"", "  track set <track> instrument=\"Trombone\" (warm, sustains, attack 40 ms, plays A#1-F4)"]);
    assert_eq!(named(&mut e, "concert"), ["  track set <track> instrument=\"Grand piano\""]);
    assert_eq!(named(&mut e, "church organ"), ["  track set <track> instrument=\"Grand organ\""]);
    // the organ's search words say keys; a related word finds the pianos after it
    assert_eq!(named(&mut e, "keys"), ["  track set <track> instrument=\"Grand organ\"", "  track set <track> instrument=\"Grand piano\"", "  track set <track> instrument=\"Electric piano\""]);
    // a kit says its keys
    assert_eq!(named(&mut e, "drum kit"), [format!("  Rock kit, {KIT_KEYS}: track set <track> instrument=\"Rock kit\" (dark, fades out in 300 ms, attack 2 ms, plays C2-D#4)")]);
    assert_eq!(named(&mut e, "zither"), ["  none"]);
    // the folder whose definition is wrong is in no list, and the search says what is wrong with it
    let last = out.last().unwrap();
    assert!(last.starts_with("Instrument not loaded: ") && last.contains("no_zones") && last.ends_with("zones: at least one [[zones]] table is needed"), "{out:?}");
    assert!(!out.iter().any(|l| l.contains("No zones")), "{out:?}");
}

/// The names of the recorded instruments that come with the app: the `name` of every recipe in
/// `instruments_src`. The built folders have the same names, and their audio is not in the
/// repository, so the recipes are what is read here.
fn recipe_names() -> Vec<String> {
    let dir = code().join("instruments_src");
    let mut names = vec![];
    for e in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())).flatten() {
        let path = e.path();
        if path.extension().and_then(|x| x.to_str()) != Some("toml") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        let t: toml::Table = toml::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        names.push(t.get("name").and_then(|v| v.as_str()).unwrap_or_else(|| panic!("{}: no name", path.display())).to_string());
    }
    names
}

#[test]
fn no_two_instruments_that_come_with_the_app_have_the_same_name() {
    let recipes = recipe_names();
    assert!(recipes.len() >= 90, "{} recipes in instruments_src", recipes.len());
    let mut all: Vec<(String, &str)> = recipes.into_iter().map(|n| (n, "recorded")).collect();
    all.extend(music_model::named::generated().into_iter().map(|n| (n.name, if n.preset.is_empty() { "generated" } else { "synth preset" })));
    let plain = |n: &str| n.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    let mut twice = vec![];
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            if plain(&a.0) == plain(&b.0) {
                twice.push(format!("\"{}\" ({}) and \"{}\" ({})", a.0, a.1, b.0, b.1));
            }
        }
    }
    assert!(twice.is_empty(), "the same name twice: {}", twice.join("; "));
}

/// A row of the Instruments section that loads a synth preset.
fn is_preset(row: &str) -> bool {
    instruments::synth::presets::NAMES.iter().any(|n| row.contains(&format!("instrument=\"{n}\"")))
}

/// A row of the Instruments section that loads an instrument file: not a generated instrument
/// (their rows are checked in generated_instruments.rs) and not a synth preset.
fn is_file(row: &str) -> bool {
    !row.contains("(generated)") && !is_preset(row)
}

/// Every row of the Instruments section of `instruments <words>`: instrument files, generated
/// instruments and synth presets.
fn all_rows(e: &mut T, words: &str) -> Vec<String> {
    let out = e.run(&format!("instruments {words}"));
    let a = out.iter().position(|l| l.starts_with("Instruments")).unwrap_or_else(|| panic!("no Instruments in {out:?}"));
    let b = out.iter().position(|l| l.starts_with("Plugins")).unwrap();
    out[a + 1..b].iter().map(|l| l.trim().to_string()).collect()
}

/// The rows of the Instruments section of `instruments <words>` that are instrument files. The
/// synth presets of the same section have their own test.
fn named_rows(e: &mut T, words: &str) -> Vec<String> {
    let rows: Vec<String> = all_rows(e, words).into_iter().filter(|r| is_file(r)).collect();
    if rows.is_empty() {
        vec!["none".into()]
    } else {
        rows
    }
}

#[test]
fn the_synth_presets_are_listed_with_the_instrument_files_and_load_by_the_rows_command() {
    let mut e = T::new("presets");
    // by name: the preset first with what it measured as, then the other pads
    let rows = all_rows(&mut e, "warm pad");
    assert_eq!(rows[0], "track set <track> instrument=\"Warm pad\" (dark, sustains, attack 451 ms, sounds an octave lower than written)", "{rows:?}");
    assert!(rows.len() > 1 && rows.iter().all(|r| is_preset(r)), "{rows:?}");
    // the row's command loads the synth with that preset
    e.run(&rows[0].split(" (").next().unwrap().replace("<track>", "keys"));
    let p = e.inst("keys");
    assert_eq!((p.id.as_str(), p.name.as_str(), p.preset.as_str()), ("builtin:synth", "Synth", "Warm pad"));
    assert_eq!(all_rows(&mut e, "acid bass")[0], "track set <track> instrument=\"Acid bass\" (dark, sustains, attack 2 ms)");
    // a drum sound of the synth is listed after the kit that has the key, the hats before the other drums
    let rows = all_rows(&mut e, "hat");
    assert!(rows[0].contains("\"Rock kit\""), "{rows:?}");
    assert_eq!(rows[1..3], ["track set <track> instrument=\"Synth open hat\" (bright, fades out in 180 ms, attack 2 ms, noisy, no clear pitch)", "track set <track> instrument=\"Synth closed hat\" (bright, fades out in 60 ms, attack 2 ms, noisy, no clear pitch)"], "{rows:?}");
    // a describing word orders the presets by what they measured as
    let rows = all_rows(&mut e, "bright bell");
    assert!(rows[0].starts_with("track set <track> instrument=\"Bell\" (bright, fades out in"), "{rows:?}");
    // the Built-in section has the synth itself, and no row for a preset
    let out = e.run("instruments pad");
    let built = out.iter().position(|l| l.starts_with("Built-in")).unwrap();
    assert!(!out[built..].iter().any(|l| l.contains("preset=")), "{out:?}");
    let out = e.run("instruments synth");
    assert!(out.iter().any(|l| l.trim() == "track set <track> instrument=synth"), "{out:?}");
}

#[test]
fn a_kit_is_found_by_the_name_of_a_key_and_the_row_says_which_key() {
    let mut e = T::new("kit_keys");
    assert_eq!(named_rows(&mut e, "cowbell"), ["track set <track> instrument=\"Rock kit\"   (Cowbell is key G#3)"]);
    // a plural, a word of a longer name, a word that names a kind of instrument, two words
    let congas = "track set <track> instrument=\"Rock kit\"   (Mute high conga is key D4, Open high conga is key D#4)";
    assert_eq!(named_rows(&mut e, "congas"), [congas]);
    assert_eq!(named_rows(&mut e, "conga"), [congas]);
    assert_eq!(named_rows(&mut e, "hat"), ["track set <track> instrument=\"Rock kit\"   (Closed hi-hat is key F#2, Open hi-hat is key A#2)"]);
    assert_eq!(named_rows(&mut e, "kick"), ["track set <track> instrument=\"Rock kit\"   (Kick is key C2)"]);
    assert_eq!(named_rows(&mut e, "cowbell kick"), ["track set <track> instrument=\"Rock kit\"   (Kick is key C2, Cowbell is key G#3)"]);
    // the row's command loads the kit
    e.run("track set beat instrument=\"Rock kit\"");
    assert_eq!(e.inst("beat").id, "builtin:inst:rock_kit");
    // a word no key has, and a pitched instrument's row, say nothing about keys
    assert_eq!(named_rows(&mut e, "tambourine"), ["none"]);
    assert!(!named_rows(&mut e, "trombone")[0].contains("is key"));
    let out = e.run("instruments cowbell");
    assert!(!out.iter().any(|l| l.starts_with("No name and no measurement matched")), "{out:?}");
}

#[test]
fn the_instrument_asked_for_comes_first_then_related_ones_and_no_other() {
    let mut e = T::new("order");
    // the pianos, then the organ (its search words say keys); the upright bass is no piano
    assert_eq!(named_rows(&mut e, "piano"), ["track set <track> instrument=\"Grand piano\"", "track set <track> instrument=\"Electric piano\"", "track set <track> instrument=\"Grand organ\""]);
    // the name before a search word, and the rest of the family after both
    let rows = named_rows(&mut e, "trombone");
    assert_eq!(rows, ["track set <track> instrument=\"Trombone\" (warm, sustains, attack 40 ms, plays A#1-F4)", "track set <track> instrument=\"Brass section\""]);
    // the upright bass is still found by its own words
    let bass = "track set <track> instrument=\"Double bass plucked\" (dark, fades out in 600 ms, attack 6 ms, plays E1-C4)";
    assert_eq!(named_rows(&mut e, "upright bass"), [bass]);
    assert_eq!(named_rows(&mut e, "contrabass"), [bass]);
    // `upright` alone asks for the bass first, then for what goes with the word: the pianos
    assert_eq!(named_rows(&mut e, "upright")[0], bass);
    // a describing word orders by the measured sound in the file
    assert_eq!(named_rows(&mut e, "dark strings"), [bass]);
}

#[test]
fn a_row_shows_the_sound_its_file_says_with_the_notes_as_names() {
    let mut e = T::new("sound");
    // nothing here can test a sound (`Backends::none`, no plugin host): the description is the file's
    assert_eq!(named_rows(&mut e, "brass")[1], "track set <track> instrument=\"Trombone\" (warm, sustains, attack 40 ms, plays A#1-F4)");
    // an instrument whose file has no [sound] is listed without one
    assert_eq!(named_rows(&mut e, "concert"), ["track set <track> instrument=\"Grand piano\""]);
    // a file whose [sound] is wrong is not loaded, and the search says what is wrong
    let dir = instruments().parent().unwrap().join(format!("daw_rs_named_{}_bad_sound", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("tin_whistle")).unwrap();
    std::fs::write(dir.join("tin_whistle").join("instrument.toml"), with_sound(&pitched("Tin whistle", "woodwind", "", 60, 84), "tone = \"shrill\"\nattack_ms = 5\nsustains = true\nlow = 60\nhigh = 84")).unwrap();
    let e = music_model::instfile::Library::scan(&[dir.clone()]);
    assert!(e.defs.is_empty() && e.errors.len() == 1 && e.errors[0].ends_with("sound tone: one of dark, warm, bright"), "{:?}", e.errors);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn notes_written_without_an_octave_land_inside_the_instruments_range() {
    let mut e = T::new("octave");
    e.run("song key=\"C major\"");
    e.run("track add bone");
    e.run("track set bone instrument=Trombone");
    // the trombone plays A#1-F4: C1 and G1 (octave 1) are outside it, C3 and G3 in the middle
    let out = e.run("clip bone 3-4 notes \"1 5\"");
    assert_eq!(out[0], "clip [1] on bone: bar 3, to the end of bar 4, 2 notes over 1 bar, C3 to G3, octave 3");
    assert_eq!(out.len(), 2, "{out:?}");
    let octaves = |e: &T, track: &str| -> Vec<i64> { Song::load(&e.path).unwrap().clips.iter().filter(|c| c.track == track).map(|c| c.octave).collect() };
    assert_eq!(octaves(&e, "bone"), [3]);
    // every clip of the track gets the same octave, so the marks in the text move from one place
    e.run("clip bone 5-6 notes \"1, 5, | 1 .\"");
    e.run("clip bone 7-8 notes \"5' 1'' | 3''\"");
    assert_eq!(octaves(&e, "bone"), [3, 3, 3]);
    // an octave that is given is kept, inside the range or not
    // the reply says which notes the instrument has no key for
    let out = e.run("clip bone 1 notes \"1 5\" octave=1");
    assert_eq!(out[2], "  2 of 2 notes are below the instrument's keys (A#1-F4), lowest C1: octave=2 reads the clip an octave higher");
    let out = e.run("clip bone 2 notes \"1 5\" octave=4");
    assert_eq!(out[2], "  1 of 2 notes are above the instrument's keys (A#1-F4), highest G4: octave=3 reads the clip an octave lower");
    let out = e.run("clip set bone 2 octave=3");
    assert_eq!(out.len(), 1, "{out:?}");
    e.run("clip set bone 2 octave=4");
    // a sample named on an instrument's track is left out, and the reply says so
    let out = e.run("clip bone 7-8 kick_main notes \"1 5\"");
    assert_eq!(out.last().unwrap(), "  left out 'kick_main': bone plays its instrument, so its note clips take no sample (clip bone 7-8 notes \"...\")");
    assert_eq!(Song::load(&e.path).unwrap().clips.last().unwrap().sample, "");
    e.run("undo");
    assert_eq!(octaves(&e, "bone"), [3, 3, 3, 1, 4]);
    // a clip in another key: the octave for that key (G2 to F#3 is the middle of A#1-F4)
    e.run("clip remove bone 7-8");
    e.run("clip bone 7-8 notes \"1 5\" key=\"G major\"");
    assert_eq!(octaves(&e, "bone"), [3, 3, 1, 4, 2]);
    // the grand piano (A0-C8): the octave around middle C
    e.run("track add grand");
    e.run("track set grand instrument=\"Grand piano\"");
    e.run("clip grand 3-4 notes \"1 3 5 -\"");
    assert_eq!(octaves(&e, "grand"), [4]);
    // a pattern's new notes get it too; notes that are there keep theirs
    e.run("pattern new riff bars=1");
    e.run("pattern notes riff bone \"1 . 5 .\"");
    e.run("pattern notes riff grand \"1 . 5 .\" octave=2");
    let song = Song::load(&e.path).unwrap();
    assert_eq!(song.patterns[0].notes.iter().map(|n| (n.track.as_str(), n.octave)).collect::<Vec<_>>(), [("bone", 3), ("grand", 2)]);
    e.run("pattern notes riff bone \"1 . 3 .\"");
    e.run("pattern notes riff grand \"1 . 3 .\"");
    let song = Song::load(&e.path).unwrap();
    assert_eq!(song.patterns[0].notes.iter().map(|n| n.octave).collect::<Vec<_>>(), [3, 2]);
}

#[test]
fn the_synth_the_drums_the_sampler_and_a_kit_keep_octave_1() {
    let mut e = T::new("octave_others");
    e.run("song key=\"C major\"");
    for (track, instrument) in [("a", "synth"), ("b", "drums"), ("c", "sampler sample=kick"), ("d", "\"Rock kit\"")] {
        e.run(&format!("track add {track}"));
        e.run(&format!("track set {track} instrument={instrument}"));
        let out = e.run(&format!("clip {track} 3-4 notes \"1 5\""));
        assert!(out[0].ends_with("octave 1"), "{track}: {out:?}");
    }
    let song = Song::load(&e.path).unwrap();
    assert_eq!(song.clips.len(), 5);
    assert!(song.clips.iter().all(|c| c.octave == 1));
}

#[test]
fn an_unknown_instrument_shows_the_usage_of_track_set() {
    let mut e = T::new("usage");
    let err = e.fails("track set keys instrument=zither", "no instrument 'zither'");
    let usage = err.lines().find(|l| l.trim_start().starts_with("usage:")).unwrap_or_else(|| panic!("no usage in {err}"));
    assert!(usage.contains("usage: track set <name>") && usage.contains("instrument=\"<instrument name>\""), "{usage}");
    // the other forms show their own line, and a form that isn't one shows the first
    let err = e.fails("track rename keys", "");
    assert!(err.contains("usage: track rename <old> <new>"), "{err}");
    let err = e.fails("track add", "");
    assert!(err.contains("usage: track add <name>"), "{err}");
}

#[test]
fn sample_says_an_instrument_is_not_a_sample_and_what_loads_one() {
    let mut e = T::new("sample");
    e.fails("sample organ instrument/drawbar_organ", "'instrument/drawbar_organ' is an instrument, not a sample: sample can't load it. Put an instrument on a track with: track set <track> instrument=\"<name>\" (instruments drawbar organ lists the names)");
}
