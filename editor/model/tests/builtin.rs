//! Built-in instruments on tracks (docs/guide/sounds.md and docs/guide/synth.md,
//! docs/model.md "Built-in instruments"): `track set <t> instrument=synth|drums|sampler`, their
//! presets, samples and values, undo, automation and the song file.


use music_model::commands::{tokenize, Env, Session};
use music_model::seams::*;
use music_model::settings::{self, Settings};
use music_model::song::Song;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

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

const BASE: &str = r#"[song]
name = "t"
bpm = 120
key = "C minor"
bars = 8

[samples.kick]
from = "kick.wav"

[samples.snare]
from = "snare.wav"

[samples.loop]
from = "loop.wav"
edits = [
  "chop beats 1",
]

[[tracks]]
name = "lead"

[[tracks]]
name = "beat"

[[tracks]]
name = "chops"

[[tracks]]
name = "bus"
kind = "group"

[[clips]]
track = "lead"
bars = [1, 2]
sample = "kick"
notes = "1 3 5 -"
"#;

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("daw_rs_builtin_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // no instrument files: the names here don't depend on the recordings this computer has
        music_model::instfile::set_folders(Some(vec![]));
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
        Song::loads(BASE, None).unwrap().save(&path).unwrap();
        let env = Rc::new(env);
        let s = Session::new(&path, Some("claude"), env.clone(), Rc::new(RefCell::new(Backends::none()))).unwrap();
        T { dir, path, env, s }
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
    fn inst(&self, track: &str) -> music_model::song::PluginInst {
        self.song().instrument(track).unwrap().clone()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = &self.env;
    }
}

fn round_trips(text: &str) {
    let sg = Song::loads(text, None).unwrap();
    assert_eq!(sg.dumps(), text, "the song file does not write back the same");
}

#[test]
fn synth_with_a_preset() {
    let mut e = T::new("synth");
    let out = e.run("track set lead instrument=synth preset=pad");
    assert_eq!(out[1], "lead instrument: Synth (built-in, preset Pad)", "{out:?}");
    assert!(out.iter().any(|l| l.contains("1 note clip now plays it") || l.contains("1 note clip now play it")), "{out:?}");
    let p = e.inst("lead");
    assert_eq!((p.id.as_str(), p.format.as_str(), p.preset.as_str(), p.name.as_str()), ("builtin:synth", "builtin", "Pad", "Synth"));
    let sg = e.song();
    assert!(sg.clips[0].sample.is_empty(), "the note clip plays the synth");
    let text = e.text();
    assert!(text.contains(&format!("[plugins.{}]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\npreset = \"Pad\"\n", p.key)), "{text}");
    round_trips(&text);

    // a value by name, then by id; a value equal to the preset's is left out
    let cut = music_model::builtin::params("synth").into_iter().find(|q| q.name == "Filter 1 cutoff").unwrap();
    let out = e.run("fx lead set instrument \"Filter 1 cutoff\"=800");
    assert!(out.last().unwrap().contains(&format!("set: {} Filter 1 cutoff=800", cut.id)), "{out:?}");
    let base = music_model::builtin::preset_values("synth", "Pad")[cut.id as usize];
    e.run(&format!("fx lead set instrument {}={}", cut.id, base));
    assert!(e.inst("lead").params.is_empty(), "back at the preset's value: nothing to keep");
    e.run("fx lead set instrument \"Filter 1 cutoff\"=1200");
    assert_eq!(e.inst("lead").params.len(), 1);
    round_trips(&e.text());

    // undo goes back one step, redo forward
    e.run("undo");
    assert!(e.inst("lead").params.is_empty());
    e.run("redo");
    assert_eq!(e.inst("lead").params[0].value.v, 1200.0);

    // a new preset clears the values; the same kind again keeps the sound
    e.run("fx lead set instrument preset=Reese");
    let p = e.inst("lead");
    assert_eq!((p.preset.as_str(), p.params.len()), ("Reese", 0));
    e.run("fx lead set instrument \"Filter 1 cutoff\"=1234");
    let key = e.inst("lead").key;
    e.run("track set lead instrument=synth vol=-3");
    let p = e.inst("lead");
    assert_eq!((p.key.as_str(), p.preset.as_str(), p.params.len()), (key.as_str(), "Reese", 1));
    assert_eq!(e.song().track("lead").unwrap().volume_db.v, -3.0);

    // automation on a synth parameter
    let out = e.run("automate lead \"Filter 1 cutoff\" 1:20% 5:2000 fx=instrument");
    assert!(out[0].contains("(instrument: Synth)"), "{out:?}");
    assert_eq!(e.song().automation[0].param, cut.id.to_string());
    round_trips(&e.text());

    // errors
    e.fails("fx lead set instrument preset=Nope", "use one of Sub, Reese");
    e.fails("fx lead set instrument \"Filter 1 cutoff\"=99999", "outside");
    // a share written as 0.5 is under the range in Hz: the error names the unit and the % form
    let err = e.fails("fx lead set instrument \"Filter 1 cutoff\"=0.5", "Filter 1 cutoff 0.5: outside 20 .. 20000 Hz.");
    assert!(err.contains("or a share of the range with % (\"Filter 1 cutoff\"=50% is halfway)"), "{err}");
    e.fails("fx lead set instrument Wobble=1", "Synth has no parameter 'Wobble'");
    e.fails("fx lead set instrument sample=kick", "the synth has no single sample");
    e.fails("track set bus instrument=synth", "'bus' is a group track");
    e.fails("track set beat preset=Pad", "goes with instrument=synth");
    e.fails("track set lead instrument=synth format=vst3", "format= goes with instrument=plugin");
    e.fails("track set lead instrument=zither", "no instrument 'zither'; instruments <words> lists the ones that fit (other kinds: instrument=synth, drums, sampler, plugin:");
    e.fails("track set lead instrument=organ", "no instrument 'organ'; close: \"Drawbar organ (generated)\", \"Synth organ\" (other kinds:");

    // a preset by its name alone: the synth with that preset, and what the command sets after it
    let mut n = T::new("synth_by_name");
    let out = n.run("track set lead instrument=\"Warm pad\"");
    assert_eq!(out[1], "lead instrument: Synth (built-in, preset Warm pad)", "{out:?}");
    let p = n.inst("lead");
    assert_eq!((p.id.as_str(), p.format.as_str(), p.preset.as_str(), p.name.as_str(), p.params.len()), ("builtin:synth", "builtin", "Warm pad", "Synth", 0));
    round_trips(&n.text());
    // any case, a start only one name has; the same plugin table stays and its set values go
    let key = p.key;
    n.run("fx lead set instrument \"Filter 1 cutoff\"=900");
    n.run("track set lead instrument=\"acid b\"");
    let p = n.inst("lead");
    assert_eq!((p.key.as_str(), p.preset.as_str(), p.params.len()), (key.as_str(), "Acid bass", 0));
    n.run("track set lead instrument=\"SYNTH KICK\"");
    assert_eq!((n.inst("lead").preset.as_str(), n.inst("lead").params.len()), ("Synth kick", 0));
    // every preset loads by its name, and the long form still does
    for name in music_model::builtin::presets("synth") {
        n.run(&format!("track set lead instrument=\"{name}\""));
        assert_eq!(n.inst("lead").preset, name);
        n.run(&format!("track set lead instrument=synth preset=\"{name}\""));
        assert_eq!(n.inst("lead").preset, name);
    }
    n.fails("track set lead instrument=\"synth ba\"", "is the start of 2 instruments: \"Synth bass 1\", \"Synth bass 2\"");

    // instrument=none: the note clips need their samples back first; the lanes go with it
    e.fails("track set lead instrument=none", "have no sample");
    e.run("clip remove lead");
    e.run("track set lead instrument=none");
    let sg = e.song();
    assert!(sg.plugins.is_empty() && sg.automation.is_empty() && sg.track("lead").unwrap().instrument.is_empty());
}

#[test]
fn drum_sampler_pads() {
    let mut e = T::new("drums");
    let out = e.run("track set beat instrument=drums pads=kick,snare");
    assert_eq!(out[1], "beat instrument: Drum sampler (built-in)", "{out:?}");
    assert!(out.last().unwrap().contains("pad1=kick pad2=snare"), "{out:?}");
    e.run("fx beat set instrument pad4=snare \"Pad 1 tune\"=-2");
    let p = e.inst("beat");
    assert_eq!(p.samples, ["kick", "snare", "", "snare"]);
    assert_eq!(p.params[0].name, "Pad 1 tune");
    let text = e.text();
    assert!(text.contains("samples = [\"kick\", \"snare\", \"\", \"snare\"]"), "{text}");
    round_trips(&text);
    e.run("fx beat set instrument pad4=none");
    assert_eq!(e.inst("beat").samples, ["kick", "snare"]);

    // a pad's sample stays while the drum sampler uses it
    e.fails("sample remove snare", "still used by the instrument on beat");
    e.fails("fx beat set instrument pad17=kick", "pad1 to pad16");
    e.fails("fx beat set instrument pad2=nothing", "no sample 'nothing'");
    e.fails("fx beat set instrument preset=Pad", "the drum sampler has no presets");
    e.fails("fx beat set instrument sample=kick", "set its pads with pad1=");
    e.run("undo");
    assert_eq!(e.inst("beat").samples, ["kick", "snare", "", "snare"]);
}

#[test]
fn sampler_with_slices() {
    let mut e = T::new("sampler");
    let out = e.run("track set chops instrument=sampler sample=loop");
    let _ = out;
    // a value other than preset/sample/pads on track set is a track option, so it fails there
    let e2 = e.inst("chops");
    assert_eq!(e2.samples, ["loop"]);
    e.run("fx chops set instrument \"Slice mode\"=1 \"First slice key\"=48");
    let p = e.inst("chops");
    assert_eq!(p.params.iter().map(|q| q.name.as_str()).collect::<Vec<_>>(), ["Slice mode", "First slice key"]);
    round_trips(&e.text());
    e.run("fx chops set instrument sample=loop.3");
    assert_eq!(e.inst("chops").samples, ["loop.3"]);
    e.run("fx chops set instrument sample=none");
    assert!(e.inst("chops").samples.is_empty());
    e.fails("fx chops set instrument pads=kick", "only the drum sampler has pads");
}

#[test]
fn song_file_checks() {
    let with = |extra: &str, track: &str| format!("{BASE}\n{extra}").replace("[[tracks]]\nname = \"beat\"\n", &format!("[[tracks]]\nname = \"beat\"\n{track}"));
    let ok = with("[plugins.p1]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\npreset = \"Pluck\"\n", "instrument = \"p1\"\n");
    Song::loads(&ok, None).unwrap().validate().unwrap();
    let bad = |extra: &str, track: &str, m: &str| {
        let t = with(extra, track);
        let r = Song::loads(&t, None).and_then(|s| s.validate());
        let e = r.expect_err(m);
        assert!(e.contains(m), "'{e}' lacks '{m}'");
    };
    bad("[plugins.p1]\nname = \"X\"\nid = \"builtin:organ\"\nformat = \"builtin\"\n", "instrument = \"p1\"\n", "a built-in instrument is builtin:synth");
    bad("[plugins.p1]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\npreset = \"Nope\"\n", "instrument = \"p1\"\n", "preset 'Nope'");
    bad("[plugins.p1]\nname = \"S\"\nid = \"builtin:sampler\"\nformat = \"builtin\"\nsamples = [\"gone\"]\n", "instrument = \"p1\"\n", "no sample 'gone'");
    bad("[plugins.p1]\nname = \"S\"\nid = \"builtin:sampler\"\nformat = \"builtin\"\nsamples = [\"kick\", \"snare\"]\n", "instrument = \"p1\"\n", "the sampler plays one sample");
    bad("[plugins.p1]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\n", "fx = [\n  \"plugin p1\",\n]\n", "it goes on a track's instrument");
    bad("[plugins.p1]\nname = \"D\"\nid = \"vst3:AAAA\"\nformat = \"vst3\"\npreset = \"x\"\n", "fx = [\n  \"plugin p1\",\n]\n", "names the factory preset its state came from; it has no state");
    bad("[plugins.p1]\nname = \"D\"\nid = \"vst3:AAAA\"\nformat = \"vst3\"\nsamples = [\"kick\"]\n", "fx = [\n  \"plugin p1\",\n]\n", "samples are for built-in instruments");
    bad("[plugins.p1]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\nparams = [\n  { id = 99999, name = \"x\", value = 1.0 },\n]\n", "instrument = \"p1\"\n", "has no parameter 99999");
}
