//! Plugin commands and the plugin parts of the song file (Rust only; docs/model.md "Plugins",
//! docs/guide/sounds.md). The installed plugins come from `FakePlugins`, set as the
//! process's plugin list: two effects (one in both formats) and an instrument.

use music_model::changes::ChangesLog;
use music_model::commands::{tokenize, Env, Session};
use music_model::seams::*;
use music_model::settings::{self, Settings};
use music_model::song::{self, Song};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

struct FakePlugins;

fn d(id: &str, name: &str, format: &str, kind: &str) -> PluginDesc {
    let category = if name.contains("Delay") { "Fx|Delay" } else if kind == "instrument" { "Instrument|Synth" } else { "Fx|Reverb" };
    PluginDesc { id: id.into(), name: name.into(), vendor: "Fake Audio".into(), version: "1.2.0".into(), format: format.into(), kind: kind.into(), category: category.into() }
}

fn p(id: u32, name: &str, min: f64, max: f64, default: f64, steps: u32, read_only: bool) -> PluginParamDesc {
    PluginParamDesc { id, name: name.into(), unit: String::new(), min, max, default, steps, read_only, group: "Main".into() }
}

impl Plugins for FakePlugins {
    fn list(&mut self) -> SR<Vec<PluginDesc>> {
        Ok(vec![
            d("vst3:AAAA0000", "Fake Delay", "vst3", "effect"),
            d("clap:com.fake.delay", "Fake Delay", "clap", "effect"),
            d("vst3:CCCC0000", "Fake Verb", "vst3", "effect"),
            d("vst3:BBBB0000", "Fake Synth", "vst3", "instrument"),
        ])
    }
    fn params(&mut self, id: &str) -> SR<Vec<PluginParamDesc>> {
        Ok(match id {
            "vst3:BBBB0000" => vec![p(10, "Filter 1 Cutoff", 0.0, 1.0, 0.7, 0, false), p(11, "Volume", 0.0, 1.0, 0.8, 0, false), p(12, "Mix", 0.0, 1.0, 1.0, 0, false)],
            _ => vec![
                p(1, "Mix", 0.0, 1.0, 0.5, 0, false),
                p(2, "Time", 1.0, 2000.0, 250.0, 0, false),
                p(3, "Mode", 0.0, 3.0, 0.0, 3, false),
                p(4, "Meter", 0.0, 1.0, 0.0, 0, true),
            ],
        })
    }
    fn output_buses(&mut self, id: &str) -> SR<Vec<String>> {
        Ok(if id == "vst3:BBBB0000" {
            // names as real plugins have them: spaces, symbols, repeats, nothing usable
            ["St-2", "St 3", "St  3", "Bass/Low (A)", "!!", ""].iter().map(|x| x.to_string()).collect()
        } else {
            vec![]
        })
    }
    fn presets(&mut self, id: &str) -> SR<Vec<String>> {
        Ok(if id == "vst3:BBBB0000" { vec!["Init".into(), "Bass".into(), "Silent Bass".into(), "Bass Copy".into()] } else { vec![] })
    }
    fn check_sound(&mut self, _: &str, preset: Option<&str>) -> SR<Option<music_model::seams::SoundFacts>> {
        Ok(Some(music_model::seams::SoundFacts {
            sounds: preset != Some("Silent Bass"),
            low: 36,
            high: 84,
            attack_ms: 5,
            sustains: true,
            tone: "dark".into(),
            load_ms: 0,
            fingerprint: preset.unwrap_or("").replace(" Copy", ""),
            ..Default::default()
        }))
    }
    fn preset_state(&mut self, _: &str, preset: &str) -> SR<Vec<u8>> {
        match preset {
            "Init" => Ok(vec![1, 2, 3, 4]),
            "Bass" => Ok(vec![9, 8, 7, 6, 5]),
            "Silent Bass" => Ok(vec![0, 0, 1]),
            o => Err(SeamError::User(format!("no preset '{o}'"))),
        }
    }
    // the kept results: "Bass" and "Silent Bass" were tested, "Bass Copy" was not
    fn kept_sound(&mut self, id: &str, preset: Option<&str>) -> Option<music_model::seams::SoundFacts> {
        match preset {
            Some("Bass") | Some("Silent Bass") => self.check_sound(id, preset).ok().flatten(),
            _ => None,
        }
    }
    fn test_sound(&mut self, id: &str, preset: Option<&str>) -> SR<Option<music_model::seams::SoundFacts>> {
        let name = preset.unwrap_or("");
        if !self.presets(id)?.iter().any(|p| p == name) {
            return Err(SeamError::User(format!("no preset '{name}'")));
        }
        let mut f = self.check_sound(id, preset)?.unwrap();
        match name {
            "Bass" => (f.pitch, f.off_semis) = ("follows".into(), -12),
            "Bass Copy" => (f.pitch, f.off_cents) = ("follows".into(), 30.2),
            _ => {}
        }
        TESTED.lock().unwrap().push(name.to_string());
        Ok(Some(f))
    }
    fn forget_sounds(&mut self, id: &str) -> SR<usize> {
        Ok(if id == "vst3:BBBB0000" { 3 } else { 0 })
    }
}

/// The presets `test_sound` was asked for.
static TESTED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(vec![]);

fn fake() -> Box<dyn Plugins> {
    Box::new(FakePlugins)
}

static N: AtomicUsize = AtomicUsize::new(0);

struct T {
    dir: PathBuf,
    path: PathBuf,
    env: Rc<Env>,
    s: Session,
}

fn code() -> PathBuf {
    std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

impl T {
    fn new(name: &str) -> T {
        set_plugins(fake);
        // no instrument files: the rows here don't depend on the recordings this computer has
        music_model::instfile::set_folders(Some(vec![]));
        let dir = std::env::temp_dir().join(format!("daw_rs_plug_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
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
        let env = Rc::new(env);
        let s = Session::new(&path, Some("claude"), env.clone(), Rc::new(RefCell::new(Backends::none()))).unwrap();
        let mut t = T { dir, path, env, s };
        t.run("new key=\"C minor\" bpm=120 bars=8");
        t.run("track add lead");
        t.run("track add pad");
        t
    }
    fn run(&mut self, line: &str) -> Vec<String> {
        let toks = tokenize(line).unwrap();
        self.s.run(&toks).unwrap_or_else(|e| panic!("'{line}' failed: {e}"))
    }
    fn text(&self) -> String {
        std::fs::read_to_string(&self.path).unwrap()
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
    fn song(&self) -> Song {
        Song::load(&self.path).unwrap()
    }
    /// Write the song file as 	ext (normalized by the writer) and start a new session on it.
    fn write(&mut self, text: &str) {
        let mut sg = Song::loads(text, None).unwrap();
        sg.save(&self.path).unwrap();
        self.s = Session::new(&self.path, Some("claude"), self.env.clone(), Rc::new(RefCell::new(Backends::none()))).unwrap();
    }
    fn key(&self, track: &str, i: usize) -> String {
        song::plugin_key_of(&self.song().track(track).unwrap().fx[i]).unwrap().to_string()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn round_trips(text: &str) {
    let sg = Song::loads(text, None).unwrap();
    assert_eq!(sg.dumps(), text, "the song file does not write back the same");
}

#[test]
fn plugin_effect_in_a_chain() {
    let mut e = T::new("fx");
    e.run("fx lead add eq lowcut 120Hz");
    let out = e.run("fx lead add plugin \"Fake Delay\"");
    assert!(out.iter().any(|l| l.contains("(Fake Delay)")), "{out:?}");
    assert!(out.last().unwrap().contains("Fake Delay 1.2.0 (vst3), default state"), "{out:?}");
    let k = e.key("lead", 1);
    assert!(music_model::fx::plugin_key_ok(&k) && k.len() == 8, "{k}");
    let sg = e.song();
    let pi = &sg.plugins[&k];
    assert_eq!((pi.id.as_str(), pi.format.as_str(), pi.version.as_str(), pi.vendor.as_str()), ("vst3:AAAA0000", "vst3", "1.2.0", "Fake Audio"));
    let text = e.text();
    assert!(text.contains(&format!("fx = [\n  \"eq lowcut 120Hz\",\n  \"plugin {k}\",\n]")), "{text}");
    assert!(text.contains(&format!("[plugins.{k}]\nname = \"Fake Delay\"\nid = \"vst3:AAAA0000\"\nformat = \"vst3\"\n")), "{text}");
    round_trips(&text);

    // format= picks the CLAP one; at= places it
    e.run("fx lead add plugin \"fake delay\" format=clap at=1");
    let k2 = e.key("lead", 0);
    assert_eq!(e.song().plugins[&k2].id, "clap:com.fake.delay");
    // by id
    e.run("fx pad add plugin vst3:CCCC0000");
    assert_eq!(e.song().plugins[&e.key("pad", 0)].name, "Fake Verb");

    e.fails("fx lead add plugin \"Fake Synth\"", "is an instrument");
    let err = e.fails("fx lead add plugin \"Fake Dly\"", "no plugin 'Fake Dly'");
    assert!(err.contains("near: \"Fake Delay\""), "{err}");
    e.fails("fx lead add plugin", "name the plugin");
    e.fails("fx lead add plugin \"Fake Delay\" format=au", "use vst3 or clap");

    // removing the effect drops its table; undo brings both back
    e.run("fx lead remove 1");
    assert!(!e.song().plugins.contains_key(&k2));
    assert!(!e.text().contains(&format!("[plugins.{k2}]")));
    e.run("undo");
    assert!(e.song().plugins.contains_key(&k2));
    round_trips(&e.text());
}

#[test]
fn plugin_values_by_name_or_id() {
    let mut e = T::new("set");
    e.run("fx lead add plugin \"Fake Delay\"");
    let k = e.key("lead", 0);
    let out = e.run("fx lead set 1 Mix=0.25 2=500");
    assert!(out.last().unwrap().contains("set: 1 Mix=0.25, 2 Time=500"), "{out:?}");
    e.run("fx lead set 1 time=50%");
    e.run("fx lead set 1 Mode=1.4");
    let pi = e.song().plugins[&k].clone();
    let vals: Vec<(u32, &str, f64)> = pi.params.iter().map(|q| (q.id, q.name.as_str(), q.value.v)).collect();
    assert_eq!(vals, [(1, "Mix", 0.25), (2, "Time", 1000.5), (3, "Mode", 1.0)]);
    let text = e.text();
    assert!(text.contains("params = [\n  { id = 1, name = \"Mix\", value = 0.25 },\n"), "{text}");
    round_trips(&text);

    e.run("fx lead set 1 Mix=default");
    assert!(e.song().plugins[&k].param(1).is_none());
    // the range, then the two ways to write a value
    e.fails("fx lead set 1 Mix=2", "Mix 2: outside 0 .. 1. Give the value itself (Mix=0.5), or a share of the range with % (Mix=50% is halfway)");
    e.fails("fx lead set 1 Meter=0.5", "read-only");
    let err = e.fails("fx lead set 1 Mi=0.5", "no parameter 'Mi'");
    assert!(err.contains("near: 1 \"Mix\""), "{err}");
    e.fails("fx lead set 1 Mix", "<parameter>=<value>");
    e.fails("fx lead set 1 state=nothing.state", "no file");

    let log = ChangesLog::new(&e.dir.join("reports").join("t")).entries();
    let text: Vec<String> = log.iter().flat_map(|r| r.changed.iter().map(|c| c.text.clone())).collect();
    assert!(text.iter().any(|t| t.starts_with("lead Fake Delay:") && t.contains("Mix")), "{text:?}");
}

#[test]
fn plugin_instrument_on_a_track() {
    let mut e = T::new("inst");
    // a note clip with a sample, written into the song file
    let text = format!(
        "{}\n[samples.s]\nfrom = \"x.wav\"\nedits = []\n\n[[clips]]\ntrack = \"lead\"\nbars = [1, 4]\nsample = \"s\"\nnotes = \"1 . . . | 5 . . .\"\n",
        e.text()
    );
    e.write(&text);
    let out = e.run("track set lead instrument=plugin:\"Fake Synth\" vol=-6");
    assert!(out.iter().any(|l| l == "lead instrument: Fake Synth 1.2.0 (vst3)"), "{out:?}");
    assert!(out.iter().any(|l| l.contains("1 note clip now play it")), "{out:?}");
    let sg = e.song();
    let t = sg.track("lead").unwrap();
    assert_eq!(t.volume_db.v, -6.0);
    let k = t.instrument.clone();
    assert_eq!(sg.plugins[&k].id, "vst3:BBBB0000");
    assert_eq!(sg.clips_on("lead")[0].1.sample, "");
    let text = e.text();
    assert!(text.contains(&format!("instrument = \"{k}\"")), "{text}");
    round_trips(&text);

    // note clips on it take no sample
    let out = e.run("clip lead 5-8 notes \"1 . 3 . | 5 . . .\"");
    assert!(out.iter().any(|l| l.contains("plays Fake Synth")), "{out:?}");
    assert_eq!(e.song().clips_on("lead").len(), 2);

    // values, presets and automation on the instrument
    e.run("fx lead set instrument \"Filter 1 Cutoff\"=0.4 Volume=50%");
    let out = e.run("fx lead set instrument preset=Bass");
    assert!(out.iter().any(|l| l.contains("preset \"Bass\" loaded (5 bytes")), "{out:?}");
    let pi = e.song().plugins[&k].clone();
    assert!(pi.params.is_empty(), "a preset replaces the values: {:?}", pi.params);
    assert_eq!(pi.state, song::state_file_name(&k, &[9, 8, 7, 6, 5]));
    let state = song::plugins_dir(&e.path).join(&pi.state);
    assert_eq!(std::fs::read(&state).unwrap(), [9, 8, 7, 6, 5]);
    assert!(e.path.with_file_name("t.plugins").is_dir());
    e.fails("fx lead set instrument preset=Nope", "no preset 'Nope'");

    let out = e.run("automate lead \"Filter 1 Cutoff\" 1:20% 5:0.8 fx=instrument");
    assert_eq!(out[0], "automated lead 10 \"Filter 1 Cutoff\" (instrument: Fake Synth): 1:0.2, 5:0.8");
    let sg = e.song();
    let lane = sg.automation.iter().find(|a| a.track == "lead").unwrap();
    assert_eq!(lane.param, "10");
    round_trips(&e.text());

    // the instrument can't leave while clips play it; the lanes go with it
    e.fails("track set lead instrument=none", "play the plugin and have no sample");
    e.run("clip remove lead");
    e.run("track set lead instrument=none");
    let sg = e.song();
    assert!(sg.track("lead").unwrap().instrument.is_empty() && sg.plugins.is_empty() && sg.automation.is_empty());

    e.fails("track set lead instrument=plugin:\"Fake Delay\"", "is an effect");
    e.fails("track set lead instrument=Fake", "instrument=plugin:");
    e.run("group bus lead");
    e.fails("track set bus instrument=plugin:\"Fake Synth\"", "instruments go on plain tracks");
}

#[test]
fn plugin_automation_in_a_chain() {
    let mut e = T::new("auto");
    e.run("fx lead add filter lp 3kHz");
    e.run("fx lead add plugin \"Fake Delay\"");
    e.run("fx lead add plugin \"Fake Verb\"");
    // two plugins have Mix
    e.fails("automate lead Mix 1:0 5:1", "2 plugins on lead have 'Mix'");
    let out = e.run("automate lead Mix 1:0 5:1 fx=2");
    assert_eq!(out[0], "automated lead 1 \"Mix\" (effect 2: Fake Delay): 1:0, 5:1");
    // a built-in parameter still goes to the built-in effect
    e.run("automate lead cutoff 1:250Hz 5:2kHz");
    let sg = e.song();
    let lanes: Vec<(&str, String)> = sg.automation.iter().map(|a| (a.param.as_str(), format!("{:?}", a.fx))).collect();
    assert_eq!(lanes.len(), 2, "{lanes:?}");
    assert!(lanes[0].0 == "1" && lanes[1].0 == "cutoff", "{lanes:?}");
    e.fails("automate lead Mix 1:3 fx=2", "outside 0 .. 1");
    round_trips(&e.text());
    // the lane follows its plugin when the chain moves
    e.run("fx lead move 2 to 1");
    let sg = e.song();
    assert_eq!(song::plugin_key_of(&sg.track("lead").unwrap().fx[0]).map(|k| sg.plugins[k].name.as_str()), Some("Fake Delay"));
    e.run("automate lead Mix off fx=1");
    assert_eq!(e.song().automation.len(), 1);
    // a curved plugin lane
    let out = e.run("automate lead Time 1:10~0.5 3:1000~hold 5:20 fx=1");
    assert_eq!(out[0], "automated lead 2 \"Time\" (effect 1: Fake Delay): 1:10~0.5, 3:1000~hold, 5:20");
    assert!(e.text().contains("points = [[1.0, 10.0, 0.5], [3.0, 1000.0, \"hold\"], [5.0, 20.0]]"), "{}", e.text());
    round_trips(&e.text());
}

#[test]
fn lane_params_lists_the_tracks_plugins() {
    let mut e = T::new("lane_params");
    e.run("fx lead add filter lp 3kHz");
    e.run("fx lead add plugin \"Fake Delay\"");
    e.run("track set lead instrument=plugin:\"Fake Synth\"");
    let (ps, errs) = music_model::commands::lane_params(&e.song(), &mut FakePlugins, "lead").unwrap();
    assert!(errs.is_empty(), "{errs:?}");
    let got: Vec<(String, String, u32)> = ps.iter().map(|q| (format!("{:?}", q.fx), q.plugin.clone(), q.param.id)).collect();
    let want: Vec<(String, String, u32)> = [("N(2)", "Fake Delay", 1), ("N(2)", "Fake Delay", 2), ("N(2)", "Fake Delay", 3), ("Name(\"instrument\")", "Fake Synth", 10), ("Name(\"instrument\")", "Fake Synth", 11), ("Name(\"instrument\")", "Fake Synth", 12)]
        .iter()
        .map(|(a, b, c)| (a.to_string(), b.to_string(), *c))
        .collect();
    assert_eq!(got, want, "read-only Meter (4) is left out");
    // a plugin the host can't read is left out with its error; a built-in instrument lists its own
    e.run("track add keys");
    e.run("track set keys instrument=synth");
    let (ps, errs) = music_model::commands::lane_params(&e.song(), &mut music_model::seams::NoPlugins, "keys").unwrap();
    assert!(errs.is_empty() && !ps.is_empty() && ps.iter().all(|q| q.fx == song::FxRef::Name("instrument".into())), "{errs:?}");
    let (ps, errs) = music_model::commands::lane_params(&e.song(), &mut music_model::seams::NoPlugins, "lead").unwrap();
    assert!(ps.is_empty() && errs.len() == 2, "{errs:?}");
    assert!(music_model::commands::lane_params(&e.song(), &mut FakePlugins, "nope").is_err());
}

#[test]
fn plugin_list_and_find() {
    let mut e = T::new("list");
    let out = e.run("plugins");
    assert_eq!(out[0], "4 plugins: name version | vendor | format kind | id");
    assert!(out.contains(&"Fake Synth 1.2.0 | Fake Audio | vst3 instrument | vst3:BBBB0000".to_string()), "{out:?}");
    let out = e.run("plugins delay");
    assert_eq!(out[0], "2 plugins: name version | vendor | format kind | id");
    assert_eq!(e.run("find plugin delay clap").len(), 2);
    let out = e.run("plugins \"Fake Delay\"");
    assert_eq!(out[1], "4 parameters: id \"name\" min..max (default)");
    assert_eq!(out[4], "  3 \"Mode\" 0..3 (default 0) 4 steps [Main]");
    assert_eq!(out[5], "  4 \"Meter\" 0..1 (default 0) [Main] read-only");
    let out = e.run("plugins \"Fake Delay\" format=clap ti");
    assert!(out[0].ends_with("clap:com.fake.delay") && out[1].starts_with("1 of 4 parameters have ti"), "{out:?}");
    let out = e.run("plugins \"Fake Synth\" presets");
    assert_eq!(out[1..], ["  Init".to_string(), "  Bass".to_string(), "  Silent Bass".to_string(), "  Bass Copy".to_string()]);
    assert_eq!(e.run("plugins nothing_like_it"), ["no plugin has nothing_like_it"]);
    let help = e.run("help fx").join("\n");
    assert!(help.contains("add plugin") && help.contains("preset="), "{help}");
}

#[test]
fn song_file_rules() {
    let mut e = T::new("rules");
    e.run("fx lead add plugin \"Fake Delay\"");
    e.run("fx lead set 1 Mix=0.3");
    let good = e.text();
    let k = e.key("lead", 0);
    let bad = |text: String, m: &str| {
        let err = Song::loads(&text, None).err().unwrap_or_else(|| panic!("must fail ({m}):\n{text}"));
        assert!(err.contains(m), "error '{err}' lacks '{m}'");
    };
    bad(good.replace(&format!("\"plugin {k}\""), "\"plugin 0000beef\""), "0000beef");
    bad(good.replace("format = \"vst3\"", "format = \"au\""), "format");
    bad(good.replace("name = \"Fake Delay\"", "name = \"Fake Delay\"\ncolour = 1"), "colour");
    bad(good.replace("{ id = 1,", "{ id = -1,"), "id");
    // a table no chain uses is an error in a file (commands drop them)
    bad(good.replace(&format!("\"plugin {k}\""), "\"gain 0dB\""), "no track uses it");
    // the same table in two places
    bad(good.replace(&format!("  \"plugin {k}\",\n"), &format!("  \"plugin {k}\",\n  \"plugin {k}\",\n")), "");
    // a note clip without a sample on a track without an instrument
    bad(format!("{good}\n[[clips]]\ntrack = \"pad\"\nbars = [1, 4]\nsample = \"\"\nnotes = \"1 . . .\"\n"), "sample");
    // state names stay in the .plugins folder
    assert!(!song::state_name_ok("../x.state") && !song::state_name_ok("a/b.state") && song::state_name_ok(&song::state_file_name(&k, b"x")));
    assert_eq!(song::plugins_dir(Path::new("d:/a/b.song.toml")), Path::new("d:/a/b.plugins"));
}

#[test]
fn state_files_are_kept_by_content() {
    let mut e = T::new("state");
    e.run("track set lead instrument=plugin:\"Fake Synth\"");
    let k = e.song().track("lead").unwrap().instrument.clone();
    e.run("fx lead set instrument preset=Init");
    let a = e.song().plugins[&k].state.clone();
    e.run("fx lead set instrument preset=Bass");
    let b = e.song().plugins[&k].state.clone();
    assert_ne!(a, b);
    // undo goes back to the first file, which is still there
    e.run("undo");
    assert_eq!(e.song().plugins[&k].state, a);
    assert!(song::plugins_dir(&e.path).join(&a).is_file() && song::plugins_dir(&e.path).join(&b).is_file());
    // state= takes a file in the folder; empty clears it
    e.run(&format!("fx lead set instrument state={b}"));
    assert_eq!(e.song().plugins[&k].state, b);
    let out = e.run("fx lead set instrument state=");
    assert!(out.iter().any(|l| l.contains("state cleared")), "{out:?}");
    assert!(e.text().contains(&format!("[plugins.{k}]\nname = \"Fake Synth\"\nid = \"vst3:BBBB0000\"\nformat = \"vst3\"\nvendor = \"Fake Audio\"\nversion = \"1.2.0\"\n")));
}
/// A song with a plugin effect, an instrument, values, a state file name, a sample-less note clip
/// and a lane on a plugin parameter. tools/music/daw/song.py reads and writes this same text
/// (checked by hand and in test_daw.py); the Rust writer must too.
const BOTH_WRITE: &str = "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 8\n\n[plugins.a5591d4a]\nname = \"Fake Delay\"\nid = \"vst3:AAAA0000\"\nformat = \"vst3\"\nvendor = \"Fake Audio\"\nversion = \"1.2.0\"\nstate = \"a5591d4a.0123456789abcdef.state\"\nparams = [\n  { id = 1, name = \"Mix\", value = 0.3 },\n  { id = 2, name = \"Time\", value = 1000.5 },\n]\n\n[plugins.0b0b0b0b]\nname = \"Fake Synth\"\nid = \"vst3:BBBB0000\"\nformat = \"vst3\"\n\n[[tracks]]\nname = \"lead\"\ninstrument = \"0b0b0b0b\"\nfx = [\n  \"plugin a5591d4a\",\n]\n\n[[tracks]]\nname = \"pad\"\n\n[[clips]]\ntrack = \"lead\"\nbars = [1, 4]\nsample = \"\"\nnotes = \"1 . . . | 5 . . .\"\n\n[[automation]]\ntrack = \"lead\"\nparam = \"1\"\nfx = 1\npoints = [[1.0, 0.0], [5.0, 1.0]]\n";

#[test]
fn rust_writes_what_python_writes() {
    round_trips(BOTH_WRITE);
    let sg = Song::loads(BOTH_WRITE, None).unwrap();
    assert_eq!(sg.plugins["a5591d4a"].param(2).map(|q| q.value.v), Some(1000.5));
    assert_eq!(sg.track("lead").unwrap().instrument, "0b0b0b0b");
}

/// The plugin song of tools/music/daw/test_daw.py (PLUGIN_SONG), which Python writes back byte for byte.
const PYTHON_PLUGIN_SONG: &str = r##"[song]
name = "t"
bpm = 120.0
key = "C minor"
bars = 8

[samples.hit]
from = "hit.wav"
edits = []

[plugins.a1b2c3d4]
name = "Surge XT Effects"
id = "vst3:ABCDEF0123456789"
format = "vst3"
vendor = "Surge Synth Team"
version = "1.3.1"
state = "a1b2c3d4.0123abcd.state"
params = [
  { id = 12, name = "Mix", value = 0.5 },
  { id = 7, name = "Drive", value = 1.0 },
  { id = 4294967295, name = "", value = -0.25 },
]

[plugins.lead-1]
name = "Vital"
id = "clap:audio.vital.synth"
format = "clap"

[[tracks]]
name = "drums"
fx = [
  "eq lowcut 30Hz",
  "plugin a1b2c3d4",
]

[[tracks]]
name = "lead"
volume_db = -3.0
color = "#aabbcc"
instrument = "lead-1"
sends = { verb = -6.0 }

[[tracks]]
name = "verb"
kind = "return"
fx = [
  "reverb wet=100%",
]

[[clips]]
track = "drums"
bars = [1, 4]
sample = "hit"
loop = true

[[clips]]
track = "lead"
bars = [1, 4]
sample = ""
notes = "1 . 5 ."

[[automation]]
track = "lead"
param = "12"
fx = "instrument"
points = [[1.0, 0.0], [5.0, 1.0]]

[[automation]]
track = "drums"
param = "7"
fx = 2
points = [[1.0, 0.25], [5.0, 0.75]]

[[automation]]
track = "drums"
param = "12"
fx = "plugin"
points = [[2.0, 0.0], [3.0, 1.0]]
"##;

#[test]
fn python_plugin_song_round_trips() {
    round_trips(PYTHON_PLUGIN_SONG);
}

#[test]
fn outputs_make_valid_unique_track_names_and_off_removes_exactly_those() {
    let mut e = T::new("outs");
    e.run("track set lead instrument=plugin:\"Fake Synth\"");
    // a track already has the name one bus would get
    e.run("track add lead_St_3");
    let out = e.run("outputs lead on");
    assert_eq!(out, vec!["lead Fake Synth: outputs on: lead_St-2, lead_St_3_2, lead_St_3_3, lead_Bass_Low_A, lead_out5, lead_out6".to_string()], "{out:?}");
    let sg = e.song();
    let key = sg.track("lead").unwrap().instrument.clone();
    // the bus number links each strip to the plugin, whatever the name
    for (i, n) in ["lead_St-2", "lead_St_3_2", "lead_St_3_3", "lead_Bass_Low_A", "lead_out5", "lead_out6"].iter().enumerate() {
        assert!(song::name_ok(n), "{n}");
        assert_eq!(sg.track(n).unwrap().output_source(), Some((key.clone(), i as i64 + 1)), "{n}");
    }
    assert_eq!(sg.track("lead_St_3").unwrap().output_source(), None, "the track that was there is not a strip");
    round_trips(&e.text());
    assert_eq!(e.run("outputs lead").len(), 1);
    // the strips are keys for effects
    e.run("fx pad add comp threshold=-20dB key=lead_St-2");
    assert!(e.song().track("pad").unwrap().fx[0].contains("key=lead_St-2"));
    // a strip a comp keys on can't be removed: off is refused and changes nothing
    e.fails("outputs lead off", "used by pad");
    e.run("fx pad remove comp");
    let st = e.song();
    // off removes the strips it made and nothing else
    let before: Vec<String> = st.tracks.iter().map(|t| t.name.clone()).collect();
    let out = e.run("outputs lead off");
    assert_eq!(out, vec!["lead Fake Synth: outputs off".to_string()]);
    let after: Vec<String> = e.song().tracks.iter().map(|t| t.name.clone()).collect();
    let gone: Vec<&String> = before.iter().filter(|n| !after.contains(n)).collect();
    assert_eq!(gone.len(), 6, "{gone:?}");
    assert!(after.contains(&"lead_St_3".to_string()) && after.contains(&"lead".to_string()) && after.contains(&"pad".to_string()), "{after:?}");
    assert!(!e.song().plugins[&key].multi_out);
    // on again after off gives the same names
    let again = e.run("outputs lead on");
    assert!(again[0].starts_with("lead Fake Synth: outputs on: lead_St-2, lead_St_3_2"), "{again:?}");
}

#[test]
fn instruments_lists_plugins_before_the_built_in_ones() {
    let mut e = T::new("instruments");
    let out = e.run("instruments bass");
    let at = |text: &str| out.iter().position(|l| l.contains(text)).unwrap_or_else(|| panic!("{text}: {out:?}"));
    assert!(at("instrument=plugin:\"Fake Synth\" preset=\"Bass\"") < at("Built-in"), "{out:?}");
    // the synth's bass presets load by name: they are in the Instruments section, before the plugins
    assert!(at("Instruments") < at("instrument=\"Sub\"") && at("instrument=\"Reese\"") < at("Plugins"), "{out:?}");
    assert!(!out.iter().any(|l| l.contains("instrument=synth preset=")), "{out:?}");
    assert!(!out.iter().any(|l| l.contains("preset=\"Init\"")), "a blank preset isn't a sound: {out:?}");
    assert!(!out.iter().any(|l| l.contains("Silent Bass")), "a silent sound isn't offered: {out:?}");
    assert!(!out.iter().any(|l| l.contains("Bass Copy")), "the same audio isn't offered twice: {out:?}");
    assert!(out.iter().any(|l| l.contains("preset=\"Bass\" (dark, sustains, attack 5 ms, plays notes 36-84)")), "{out:?}");
    e.fails("instruments the", "describe the sound the part needs");
}

#[test]
fn a_preset_loads_with_the_plugin_instrument() {
    let mut e = T::new("instrument_preset");
    let out = e.run("track set lead instrument=plugin:\"Fake Synth\" preset=\"Bass\"");
    assert!(out.iter().any(|l| l.contains("preset \"Bass\" loaded")), "{out:?}");
    let song = e.s.need().unwrap();
    let key = song.track("lead").unwrap().instrument.clone();
    assert!(!song.plugins[&key].state.is_empty());
    e.fails("track set pad instrument=plugin:\"Fake Synth\" preset=\"Nope\"", "no preset 'Nope'");
    assert!(e.s.need().unwrap().track("pad").unwrap().instrument.is_empty(), "a failed preset leaves the track alone");
}

#[test]
fn notes_a_plugin_preset_does_not_play_are_named() {
    let mut e = T::new("preset_range");
    e.run("track set lead instrument=plugin:\"Fake Synth\"");
    // no preset named: nothing to compare the notes with
    let out = e.run("clip lead 1-2 notes \"1 . 3 . | 5 . . .\" octave=1");
    assert!(!out.iter().any(|l| l.contains("are below")), "{out:?}");
    // track set preset= loads the plugin's preset and names the clips it doesn't play
    let out = e.run("track set lead preset=bass");
    assert!(out.iter().any(|l| l.contains("preset \"bass\" loaded")), "{out:?}");
    assert!(
        out.contains(&"  clip [0] of bars 1-2: 3 of 3 notes are below the notes its preset plays (C2-C6), lowest C1: octave=2 reads the clip an octave higher".to_string()),
        "{out:?}"
    );
    let key = e.song().track("lead").unwrap().instrument.clone();
    assert_eq!(e.song().plugins[&key].preset, "Bass", "the name as the plugin lists it");
    round_trips(&e.text());
    // a clip written after it, and one moved into its range
    let out = e.run("clip lead 3-4 notes \"1 . . .\" octave=1");
    assert!(out.iter().any(|l| l.contains("1 of 1 note is below the notes its preset plays (C2-C6)")), "{out:?}");
    let out = e.run("clip set lead 3 octave=3");
    assert!(!out.iter().any(|l| l.contains("are below")), "{out:?}");
    // other options with it, and a track with no plugin
    let out = e.run("track set lead vol=-3 preset=Bass");
    assert!(out[0].starts_with("lead: vol -3 dB"), "{out:?}");
    assert!(out.iter().any(|l| l.contains("preset \"Bass\" loaded")), "{out:?}");
    e.fails("track set pad preset=Bass", "goes with instrument=synth, drums or sampler, or with a track's plugin instrument");
    // a state of its own is not the preset any more
    let state = e.song().plugins[&key].state.clone();
    e.run(&format!("fx lead set instrument state={state}"));
    assert_eq!(e.song().plugins[&key].preset, "");
    let out = e.run("clip set lead 1 octave=1");
    assert!(!out.iter().any(|l| l.contains("are below")), "{out:?}");
}

const SILENT: &str ="  this preset made no sound in the sound test (plugins \"Fake Synth\" test \"Silent Bass\" tests it again)";

#[test]
fn a_preset_kept_as_silent_says_so_when_it_loads() {
    let mut e = T::new("silent_preset");
    // a preset that sounds, and one that was never tested, say nothing
    let out = e.run("track set lead instrument=plugin:\"Fake Synth\" preset=\"Bass\"");
    assert!(!out.iter().any(|l| l.contains("sound test")), "{out:?}");
    let out = e.run("track set lead instrument=plugin:\"Fake Synth\"");
    assert!(!out.iter().any(|l| l.contains("sound test")), "{out:?}");
    let out = e.run("track set pad instrument=plugin:\"Fake Synth\" preset=\"Silent Bass\"");
    let at = out.iter().position(|l| l.contains("preset \"Silent Bass\" loaded")).unwrap_or_else(|| panic!("{out:?}"));
    assert_eq!(out[at + 1], SILENT, "{out:?}");
    // the same when the preset is set on the instrument already there
    let out = e.run("fx lead set instrument preset=\"Silent Bass\"");
    let at = out.iter().position(|l| l.contains("preset \"Silent Bass\" loaded")).unwrap_or_else(|| panic!("{out:?}"));
    assert_eq!(out[at + 1], SILENT, "{out:?}");
    let out = e.run("fx lead set instrument preset=\"Bass\"");
    assert!(!out.iter().any(|l| l.contains("sound test")), "{out:?}");
}

#[test]
fn plugins_test_tests_a_preset_now_or_drops_the_kept_results() {
    let mut e = T::new("sound_test");
    assert_eq!(e.run("plugins \"Fake Synth\" test \"Bass\""), ["Fake Synth preset \"Bass\": dark, sustains, attack 5 ms, plays notes 36-84, sounds an octave lower than written"]);
    // the name as preset= takes it, and several at once
    let out = e.run("plugins \"Fake Synth\" test \"silent bass\" \"Bass Copy\"");
    assert_eq!(out, ["Fake Synth preset \"Silent Bass\": no sound", "Fake Synth preset \"Bass Copy\": dark, sustains, attack 5 ms, plays notes 36-84, sounds the note written, 30 cents sharp"]);
    assert!(TESTED.lock().unwrap().contains(&"Silent Bass".to_string()));
    e.fails("plugins \"Fake Synth\" test \"Nope\"", "no preset 'Nope'");
    assert_eq!(e.run("plugins \"Fake Synth\" test"), ["Fake Synth: 3 kept test results dropped; its sounds are tested again in the background while the editor is open"]);
    e.fails("plugins \"Fake Verb\" test", "is an effect");
    let help = e.run("help plugins").join("\n");
    assert!(help.contains("plugins <name or id> test [\"<preset>\" ...]"), "{help}");
}
