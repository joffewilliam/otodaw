//! Instruments that load by name (docs/instrument_files.md, docs/model.md "Instruments by name"):
//! `track set <t> instrument="Grand piano"`, a start of the name, what an unknown or unclear name
//! says, the values, automation, the song file, a song whose instrument isn't installed, the rows
//! of `instruments`, and what `sample` and `plugin:` say about an instrument.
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

const KIT: &str = "name = \"Rock kit\"\nfamily = \"drums\"\nkind = \"kit\"\nlicence = \"CC0-1.0\"\n\n[key_names]\n36 = \"Kick\"\n42 = \"Closed hi-hat\"\n46 = \"Open hi-hat\"\n\n[[zones]]\nfile = \"kick.wav\"\nroot = 36\n\n[[zones]]\nfile = \"hat_closed.wav\"\nroot = 42\nchoke = 1\n\n[[zones]]\nfile = \"hat_open.wav\"\nroot = 46\nchoke = 1\n";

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
        put("grand_organ", &pitched("Grand organ", "organ", "\"church\"", 36, 96));
        put("electric_piano", &pitched("Electric piano", "piano", "\"rhodes\"", 28, 103));
        put("trombone", &pitched("Trombone", "brass", "", 40, 72));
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
    e.fails("track set keys instrument=piano", "no instrument 'piano'; close: \"Electric piano\", \"Grand piano\"");
    e.fails("track set keys instrument=\"grand pino\"", "close: \"Electric piano\", \"Grand organ\", \"Grand piano\"");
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
    assert!(out.iter().any(|l| l.contains("plugin rock_kit_beat: Rock kit (built-in), keys C2 Kick, F#2 Closed hi-hat, A#2 Open hi-hat")), "{out:?}");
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
    // the pianos, then the organ: `instruments` lists a related kind after the kind asked for
    assert_eq!(out[at("Instruments")], "Instruments, 3 that fit:", "{out:?}");
    assert!(at("Instruments") < at("Plugins") && at("Plugins") < at("Built-in"));
    let rows: Vec<&String> = out[at("Instruments") + 1..at("Plugins")].iter().collect();
    assert_eq!(rows, ["  track set <track> instrument=\"Grand piano\"", "  track set <track> instrument=\"Electric piano\"", "  track set <track> instrument=\"Grand organ\""], "{out:?}");
    // the row's command loads it
    e.run(&rows[0].trim().replace("<track>", "keys"));
    assert_eq!(e.inst("keys").id, "builtin:inst:grand_piano");
    // by family, by a search word, by a related word
    let named = |e: &mut T, words: &str| -> Vec<String> {
        let out = e.run(&format!("instruments {words}"));
        let a = out.iter().position(|l| l.starts_with("Instruments")).unwrap();
        let b = out.iter().position(|l| l.starts_with("Plugins")).unwrap();
        out[a + 1..b].to_vec()
    };
    assert_eq!(named(&mut e, "brass"), ["  track set <track> instrument=\"Trombone\""]);
    assert_eq!(named(&mut e, "concert"), ["  track set <track> instrument=\"Grand piano\""]);
    assert_eq!(named(&mut e, "church organ"), ["  track set <track> instrument=\"Grand organ\""]);
    assert_eq!(named(&mut e, "keys")[0], "  track set <track> instrument=\"Electric piano\"", "a related word finds the pianos");
    // a kit says its keys
    assert_eq!(named(&mut e, "drum kit"), ["  Rock kit, keys C2 Kick, F#2 Closed hi-hat, A#2 Open hi-hat: track set <track> instrument=\"Rock kit\""]);
    assert_eq!(named(&mut e, "zither"), ["  none"]);
    // the folder whose definition is wrong is in no list, and the search says what is wrong with it
    let last = out.last().unwrap();
    assert!(last.starts_with("Instrument not loaded: ") && last.contains("no_zones") && last.ends_with("zones: at least one [[zones]] table is needed"), "{out:?}");
    assert!(!out.iter().any(|l| l.contains("No zones")), "{out:?}");
}

#[test]
fn sample_says_an_instrument_is_not_a_sample_and_what_loads_one() {
    let mut e = T::new("sample");
    e.fails("sample organ instrument/drawbar_organ", "'instrument/drawbar_organ' is an instrument, not a sample: sample can't load it. Put an instrument on a track with: track set <track> instrument=\"<name>\" (instruments drawbar organ lists the names)");
}
