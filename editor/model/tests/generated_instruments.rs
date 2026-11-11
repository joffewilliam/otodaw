//! The generated instruments that load by name (docs/instruments.md, "Generated instruments";
//! `music_model::builtin::GENERATED`): the name and a start of it, an instrument file with the
//! plain name beside one, the rows of `instruments`, the controls set by name and automated, the
//! song file, the octave new notes get, and the two that are not registered.
//!
//! The measured sounds here are invented (the `Plugins` seam); `music-songrender`'s
//! `generated_instruments` test measures the real ones.
//!
//! Run: cargo test -p music-model --test generated_instruments

use music_model::builtin;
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

/// What a test note of each generated instrument shows here.
fn facts_of(id: &str) -> Option<SoundFacts> {
    let f = |tone: &str, attack_ms: i64, sustains: bool, decay_ms: i64, low: i64, high: i64| SoundFacts { sounds: true, low, high, attack_ms, sustains, decay_ms, tone: tone.into(), mean_hz: 900.0, pitch: "follows".into(), fingerprint: id.into(), ..Default::default() };
    Some(match id {
        "builtin:gen:marimba" => f("warm", 2, false, 900, 36, 96),
        "builtin:gen:xylophone" => f("bright", 1, false, 300, 65, 108),
        "builtin:gen:vibraphone" => f("warm", 3, false, 4000, 53, 89),
        "builtin:gen:cowbell" => SoundFacts { pitch: "none".into(), ..f("bright", 1, false, 250, 48, 72) },
        "builtin:gen:drawbar_organ" => f("warm", 4, true, 0, 36, 96),
        _ => return None,
    })
}

struct Measured;

impl Plugins for Measured {
    fn list(&mut self) -> SR<Vec<PluginDesc>> {
        Ok(vec![])
    }
    fn params(&mut self, id: &str) -> SR<Vec<PluginParamDesc>> {
        Err(SeamError::User(format!("no plugin {id}")))
    }
    fn presets(&mut self, _: &str) -> SR<Vec<String>> {
        Ok(vec![])
    }
    fn preset_state(&mut self, _: &str, _: &str) -> SR<Vec<u8>> {
        Ok(vec![])
    }
    fn check_sound(&mut self, id: &str, _: Option<&str>) -> SR<Option<SoundFacts>> {
        Ok(facts_of(id))
    }
}

/// A recorded marimba and a recorded drawbar organ (definitions only: nothing here reads audio),
/// so both kinds of each are installed.
fn instruments() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        set_plugins(|| Box::new(Measured));
        let dir = std::env::temp_dir().join(format!("daw_rs_generated_{}_instruments", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let put = |id: &str, name: &str, family: &str, lo: u8, hi: u8| {
            let text = format!("name = \"{name}\"\nfamily = \"{family}\"\nkind = \"pitched\"\nrange = [{lo}, {hi}]\nlicence = \"CC0-1.0\"\n\n[sound]\ntone = \"warm\"\nattack_ms = 5\nsustains = false\ndecay_ms = 1200\nlow = {lo}\nhigh = {hi}\n\n[[zones]]\nfile = \"a.wav\"\nroot = 60\nkeys = [{lo}, {hi}]\n");
            std::fs::create_dir_all(dir.join(id)).unwrap();
            std::fs::write(dir.join(id).join("instrument.toml"), text).unwrap();
        };
        put("marimba", "Marimba", "mallets", 41, 96);
        put("drawbar_organ", "Drawbar organ", "organ", 36, 96);
        music_model::instfile::set_folders(Some(vec![dir.clone()]));
        dir
    })
}

const BASE: &str = r#"[song]
name = "t"
bpm = 120
key = "C major"
bars = 8

[samples.kick]
from = "kick.wav"

[[tracks]]
name = "keys"

[[tracks]]
name = "m"
"#;

struct T {
    dir: PathBuf,
    path: PathBuf,
    s: Session,
}

impl T {
    fn new(name: &str) -> T {
        instruments();
        let dir = std::env::temp_dir().join(format!("daw_rs_generated_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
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
        let path = dir.join("t.song.toml");
        std::fs::write(&path, BASE).unwrap();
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
    /// The rows of the Instruments section of `instruments <words>`.
    fn rows(&mut self, words: &str) -> Vec<String> {
        let out = self.run(&format!("instruments {words}"));
        let a = out.iter().position(|l| l.starts_with("Instruments")).unwrap_or_else(|| panic!("no Instruments in {out:?}"));
        let b = out.iter().position(|l| l.starts_with("Plugins")).unwrap();
        out[a + 1..b].iter().map(|l| l.trim().to_string()).collect()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn the_five_are_built_in_devices_with_their_own_parameters() {
    let names: Vec<&str> = builtin::GENERATED.iter().map(|g| g.name).collect();
    assert_eq!(names, ["Marimba (generated)", "Xylophone (generated)", "Vibraphone (generated)", "Cowbell (generated)", "Drawbar organ (generated)"]);
    for g in &builtin::GENERATED {
        assert_eq!(builtin::kind_of(g.id), Some(g.word));
        assert!(builtin::by_word(g.word).is_none(), "{} is loaded by its name, not as a kind", g.word);
        let ps = builtin::params(g.word);
        let has = |n: &str| ps.iter().any(|q| q.name == n);
        assert!(has("Level") && has("Tune") && has("Bend range"), "{}: {:?}", g.word, ps.iter().map(|q| &q.name).collect::<Vec<_>>());
        assert!(builtin::presets(g.word).is_empty());
        // the defaults are the values before any is set
        let base = builtin::base_values_of(g.id, "");
        for q in &ps {
            assert_eq!(base[q.id as usize], q.default, "{} {}", g.word, q.name);
        }
        // every control its search row names is one of its parameters
        for part in g.set.split(", ") {
            let part = part.trim_end_matches('s');
            assert!(ps.iter().any(|q| q.name.to_lowercase().starts_with(part)), "{}: no parameter for '{part}'", g.word);
        }
        assert!(g.range.0 < g.range.1);
    }
    let names = |kind: &str| builtin::params(kind).into_iter().map(|q| q.name).collect::<Vec<_>>();
    assert_eq!(names("marimba"), ["Level", "Mallet hardness", "Strike position", "Bar damping", "Resonators", "Tune", "Stereo width", "Bend range"]);
    assert_eq!(names("xylophone"), names("marimba"));
    assert_eq!(names("vibraphone"), ["Level", "Mallet hardness", "Strike position", "Bar damping", "Resonators", "Tune", "Stereo width", "Motor speed", "Motor depth", "Bend range"]);
    assert_eq!(names("cowbell"), ["Level", "Tune", "Decay", "Stick hardness", "Mute on release", "Bend range"]);
    assert_eq!(
        names("drawbar organ"),
        ["Level", "Drawbar 16", "Drawbar 5 1/3", "Drawbar 8", "Drawbar 4", "Drawbar 2 2/3", "Drawbar 2", "Drawbar 1 3/5", "Drawbar 1 1/3", "Drawbar 1", "Percussion", "Percussion slow", "Key click", "Rotary speaker", "Drive", "Tune", "Bend range"]
    );
    // the panel shows the drawbars as a group of their own
    let groups: Vec<String> = builtin::params("drawbar organ").into_iter().map(|q| q.group).collect();
    assert_eq!(groups.iter().filter(|g| *g == "Drawbars").count(), 9);
    assert!(groups.iter().all(|g| g == "Drawbars" || g == "Main"));
}

#[test]
fn the_drum_kit_and_the_tine_electric_piano_are_not_registered() {
    let mut e = T::new("unregistered");
    let list = music_model::named::list();
    // the synth's presets are not generated instruments: its electric piano sound is one of them
    assert!(!list.items.iter().filter(|n| n.preset.is_empty()).any(|n| n.name.to_lowercase().contains("kit") || n.name.to_lowercase().contains("tine") || n.name.to_lowercase().contains("electric piano")), "{:?}", list.items.iter().map(|n| &n.name).collect::<Vec<_>>());
    assert_eq!(builtin::kind_of("builtin:gen:drum_kit"), None);
    assert_eq!(builtin::kind_of("builtin:gen:tine_electric_piano"), None);
    e.fails("track set keys instrument=\"Drum kit (generated)\"", "no instrument 'Drum kit (generated)'");
    e.fails("track set keys instrument=\"Tine electric piano (generated)\"", "no instrument");
}

#[test]
fn each_loads_by_its_name_and_by_a_start_of_it() {
    let mut e = T::new("load");
    let out = e.run("track set keys instrument=\"Marimba (generated)\"");
    assert_eq!(out[1], "keys instrument: Marimba (generated) (built-in)", "{out:?}");
    assert!(out.iter().any(|l| l.contains("Marimba (generated) (built-in), plays C2-C7")), "{out:?}");
    let p = e.inst("keys");
    assert_eq!((p.id.as_str(), p.format.as_str(), p.name.as_str()), ("builtin:gen:marimba", "builtin", "Marimba (generated)"));
    assert!(p.params.is_empty() && p.samples.is_empty());
    for (typed, id, plays) in [
        ("\"xylophone (GENERATED)\"", "builtin:gen:xylophone", "plays F4-C8"),
        ("xylo", "builtin:gen:xylophone", "plays F4-C8"),
        ("vibra", "builtin:gen:vibraphone", "plays F3-F6"),
        ("cowbell", "builtin:gen:cowbell", "plays C3-C5"),
        ("\"Drawbar organ (g\"", "builtin:gen:drawbar_organ", "plays C2-C7"),
        ("\"marimba (\"", "builtin:gen:marimba", "plays C2-C7"),
    ] {
        let out = e.run(&format!("track set keys instrument={typed}"));
        assert_eq!(e.inst("keys").id, id, "{typed}");
        assert!(out.iter().any(|l| l.contains(plays)), "{typed}: {out:?}");
    }
    // the plain name is the recorded instrument's: an instrument file wins the name
    e.run("track set keys instrument=marimba");
    assert_eq!(e.inst("keys").id, "builtin:inst:marimba");
    e.run("track set keys instrument=\"drawbar organ\"");
    assert_eq!(e.inst("keys").id, "builtin:inst:drawbar_organ");
    // a start that both have names both
    e.fails("track set keys instrument=marim", "'marim' is the start of 2 instruments: \"Marimba\", \"Marimba (generated)\"; give more of the name");
    let out = e.run("tracks");
    assert!(out.iter().any(|l| l.contains("Drawbar organ (built-in)")), "{out:?}");
}

#[test]
fn the_search_lists_both_kinds_and_says_what_can_be_set_on_a_generated_one() {
    let mut e = T::new("search");
    // the recorded marimba, then the generated one, then the related instruments
    let marimba = e.rows("marimba");
    assert_eq!(
        marimba[..2],
        [
            "track set <track> instrument=\"Marimba\" (warm, fades out in 1200 ms, attack 5 ms, plays F2-C7)".to_string(),
            "track set <track> instrument=\"Marimba (generated)\" (warm, fades out in 900 ms, attack 2 ms, plays C2-C7; set mallet hardness, strike position, resonators, bar damping)".to_string(),
        ],
        "{marimba:?}"
    );
    assert!(marimba[2..].contains(&"track set <track> instrument=\"Vibraphone (generated)\" (warm, fades out in 4000 ms, attack 3 ms, plays F3-F6; set mallet hardness, strike position, resonators, motor speed, motor depth)".to_string()), "{marimba:?}");
    assert!(marimba[2..].iter().any(|r| r.contains("Xylophone (generated)")), "{marimba:?}");
    let organ = e.rows("organ");
    assert_eq!(
        organ[..2],
        [
            "track set <track> instrument=\"Drawbar organ\" (warm, fades out in 1200 ms, attack 5 ms, plays C2-C7)".to_string(),
            "track set <track> instrument=\"Drawbar organ (generated)\" (warm, sustains, attack 4 ms, plays C2-C7; set drawbars, percussion, key click, rotary speaker, drive)".to_string(),
        ],
        "{organ:?}"
    );
    assert_eq!(e.rows("cowbell"), ["track set <track> instrument=\"Cowbell (generated)\" (bright, fades out in 250 ms, attack 1 ms, plays C3-C5, no clear pitch; set tune, decay, stick hardness, mute on release)"]);
    assert_eq!(e.rows("xylophone")[0], "track set <track> instrument=\"Xylophone (generated)\" (bright, fades out in 300 ms, attack 1 ms, plays F4-C8; set mallet hardness, strike position, resonators, bar damping)");
    // by a search word, and by the family
    assert!(e.rows("vibes")[0].starts_with("track set <track> instrument=\"Vibraphone (generated)\""));
    assert!(["Marimba\"", "Marimba (generated)", "Xylophone (generated)", "Vibraphone (generated)"].iter().all(|n| e.rows("mallets")[..4].iter().any(|r| r.contains(n))));
    assert!(e.rows("tonewheel")[0].starts_with("track set <track> instrument=\"Drawbar organ (generated)\""));
    // the row's command loads it
    let row = e.rows("xylophone")[0].clone();
    e.run(&row.split(" (bright").next().unwrap().replace("<track>", "keys"));
    assert_eq!(e.inst("keys").id, "builtin:gen:xylophone");
}

#[test]
fn its_controls_are_set_by_name_kept_in_the_file_and_automated() {
    let mut e = T::new("values");
    e.run("track set keys instrument=\"Marimba (generated)\"");
    let out = e.run("fx keys set instrument mallet_hardness=0.8 \"Strike position\"=0.3 resonators=0.2 damping=1.5 tune=-12");
    assert!(out.last().unwrap().contains("set: 1 Mallet hardness=0.8, 2 Strike position=0.3, 3 Bar damping=1.5, 4 Resonators=0.2, 5 Tune=-12"), "{out:?}");
    let text = e.text();
    assert!(text.contains("name = \"Marimba (generated)\"\nid = \"builtin:gen:marimba\"\nformat = \"builtin\"\n"), "{text}");
    // the file writes back the same, and a reload keeps the instrument and its values
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    assert_eq!(e.inst("keys").params.iter().map(|q| (q.id, q.name.as_str(), q.value.v)).collect::<Vec<_>>(), [(1, "Mallet hardness", 0.8), (2, "Strike position", 0.3), (3, "Bar damping", 1.5), (4, "Resonators", 0.2), (5, "Tune", -12.0)]);
    // a value equal to the default is not written; `default` takes one off; an id works
    e.run("fx keys set instrument hardness=0.5 tune=default 4=0.9");
    assert_eq!(e.inst("keys").params.iter().map(|q| (q.id, q.value.v)).collect::<Vec<_>>(), [(2, 0.3), (3, 1.5), (4, 0.9)]);
    // the same instrument again keeps its values
    e.run("track set keys instrument=\"marimba (generated)\"");
    assert_eq!(e.inst("keys").params.len(), 3);
    // automation of a control, and of the level
    let out = e.run("automate keys \"Mallet hardness\" 1:0.2 5:0.9 fx=instrument");
    assert!(out[0].contains("(instrument: Marimba (generated))"), "{out:?}");
    e.run("automate keys Resonators 1:0 8:1 fx=instrument");
    let sg = Song::load(&e.path).unwrap();
    assert_eq!(Song::loads(&sg.dumps(), None).unwrap().dumps(), sg.dumps());
    assert!(e.text().contains("param = \"1\"
fx = \"instrument\"
points = [[1.0, 0.2], [5.0, 0.9]]"), "{}", e.text());
    // what it can't take
    e.fails("fx keys set instrument wobble=1", "Marimba (generated) has no parameter 'wobble'; it has level, mallet hardness, strike position, bar damping, resonators, tune, stereo width, bend range");
    e.fails("fx keys set instrument hardness=3", "outside");
    e.fails("fx keys set instrument preset=Pad", "has no presets");
    e.fails("fx keys set instrument sample=kick", "has no single sample");
    e.fails("fx keys set instrument pad1=kick", "only the drum sampler has pads");
    // the organ: drawbars by their footage, switches and steps
    e.run("track set m instrument=\"Drawbar organ (generated)\"");
    let out = e.run("fx m set instrument \"drawbar 8\"=6 drawbar_4=5 \"Drawbar 2 2/3\"=3 rotary=2 percussion=1 \"percussion slow\"=1 click=0.9");
    assert!(out.last().unwrap().contains("set: 3 Drawbar 8=6, 4 Drawbar 4=5, 5 Drawbar 2 2/3=3, 10 Percussion=second, 11 Percussion slow=on, 12 Key click=0.9, 13 Rotary speaker=fast"), "{out:?}");
    // a part of a name that several controls have names none of them
    e.fails("fx m set instrument drawbar=4", "Drawbar organ (generated) has no parameter 'drawbar'; near: 1 \"Drawbar 16\", 2 \"Drawbar 5 1/3\"");
    e.run("track set keys instrument=\"Vibraphone (generated)\"");
    e.run("fx keys set instrument \"motor speed\"=0 motor_depth=0.8");
    assert_eq!(e.inst("keys").params.iter().map(|q| q.name.as_str()).collect::<Vec<_>>(), ["Motor speed", "Motor depth"]);
    // a song file that gives one samples or a preset doesn't load
    let bad = e.text().replace("id = \"builtin:gen:vibraphone\"\n", "id = \"builtin:gen:vibraphone\"\nsamples = [\"kick\"]\n");
    let err = Song::loads(&bad, None).unwrap_err().to_string();
    assert!(err.contains("the vibraphone plays no samples"), "{err}");
    // undo takes the last change off
    e.run("undo");
    assert_eq!(e.inst("keys").params.len(), 0);
}

#[test]
fn notes_without_an_octave_land_inside_its_range() {
    let mut e = T::new("octave");
    let octave = |e: &mut T, name: &str| -> i64 {
        e.run(&format!("track set keys instrument=\"{name}\""));
        e.run("clip keys 1-2 notes \"1 5\"");
        let o = Song::load(&e.path).unwrap().clips.iter().find(|c| c.track == "keys").unwrap().octave;
        e.run("clip remove keys 1-2");
        o
    };
    // the xylophone plays F4-C8: C6 to B6 is its middle octave in C
    assert_eq!(octave(&mut e, "Xylophone (generated)"), 6);
    assert_eq!(octave(&mut e, "Marimba (generated)"), 4);
    assert_eq!(octave(&mut e, "Vibraphone (generated)"), 4);
    // the cowbell's standard bell is C4
    assert_eq!(octave(&mut e, "Cowbell (generated)"), 4);
    assert_eq!(octave(&mut e, "Drawbar organ (generated)"), 4);
}
