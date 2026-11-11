//! `fx <track> show <n|effect|instrument> [<words>]` (docs/guide/synth.md,
//! docs/guide/effects.md): the controls of each kind of instrument and effect, the word filter,
//! what a wrong control name says, and choice controls set by name.
//!
//! The instrument folder holds one definition and no audio. The installed plugins are
//! `FakePlugins`.
//!
//! Run: cargo test -p music-model --test controls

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

struct FakePlugins;

fn p(id: u32, name: &str, min: f64, max: f64, default: f64, steps: u32, read_only: bool) -> PluginParamDesc {
    PluginParamDesc { id, name: name.into(), unit: String::new(), min, max, default, steps, read_only, group: String::new() }
}

impl Plugins for FakePlugins {
    fn list(&mut self) -> SR<Vec<PluginDesc>> {
        let d = |id: &str, name: &str, kind: &str| PluginDesc { id: id.into(), name: name.into(), vendor: "Fake Audio".into(), version: "1.2.0".into(), format: "vst3".into(), kind: kind.into(), category: String::new() };
        Ok(vec![d("vst3:AAAA0000", "Fake Delay", "effect"), d("vst3:BBBB0000", "Fake Synth", "instrument"), d("vst3:DEAD0000", "Broken Verb", "effect")])
    }
    fn params(&mut self, id: &str) -> SR<Vec<PluginParamDesc>> {
        match id {
            "vst3:BBBB0000" => Ok(vec![p(10, "Filter 1 Cutoff", 0.0, 1.0, 0.7, 0, false), p(11, "Volume", 0.0, 1.0, 0.8, 0, false)]),
            "vst3:DEAD0000" => Err(SeamError::User("it did not load".into())),
            _ => Ok(vec![p(1, "Mix", 0.0, 1.0, 0.5, 0, false), p(2, "Time", 1.0, 2000.0, 250.0, 0, false), p(3, "Mode", 0.0, 3.0, 0.0, 3, false), p(4, "Meter", 0.0, 1.0, 0.0, 0, true)]),
        }
    }
    fn presets(&mut self, _: &str) -> SR<Vec<String>> {
        Ok(vec!["Init".into()])
    }
    fn preset_state(&mut self, _: &str, _: &str) -> SR<Vec<u8>> {
        Ok(vec![1, 2, 3, 4])
    }
}

fn fake() -> Box<dyn Plugins> {
    Box::new(FakePlugins)
}

/// One folder of instruments for every test of this file, written once: a recorded guitar with
/// its own volume, attack and release.
fn instruments() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("daw_rs_controls_{}_instruments", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("nylon_guitar")).unwrap();
        std::fs::write(
            dir.join("nylon_guitar").join("instrument.toml"),
            "name = \"Nylon guitar\"\nfamily = \"guitar\"\nkind = \"pitched\"\nwords = [\"classical\"]\nrange = [40, 84]\nlicence = \"CC0-1.0\"\ngain_db = -6\n\n[envelope]\nattack_ms = 3\nrelease_ms = 300\n\n[[zones]]\nfile = \"a.wav\"\nroot = 60\nkeys = [40, 84]\n",
        )
        .unwrap();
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

[samples.snare]
from = "snare.wav"

[[tracks]]
name = "lead"

[[tracks]]
name = "keys"
"#;

struct T {
    dir: PathBuf,
    path: PathBuf,
    s: Session,
}

impl T {
    fn new(name: &str) -> T {
        set_plugins(fake);
        instruments();
        let dir = std::env::temp_dir().join(format!("daw_rs_controls_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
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
    fn inst(&self, track: &str) -> music_model::song::PluginInst {
        Song::load(&self.path).unwrap().instrument(track).unwrap().clone()
    }
    /// The value set on the track's instrument for the parameter with this name.
    fn set_value(&self, track: &str, name: &str) -> Option<f64> {
        self.inst(track).params.iter().find(|q| q.name == name).map(|q| q.value.v)
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn text(out: &[String]) -> String {
    out.join("\n")
}

/// Whether a folded line (`Mod 2 to Mod 8: the same ...`, `Osc C: the same ...`) stands for this section.
fn fold_covers(line: &str, section: &str) -> bool {
    let Some((range, _)) = line.split_once(": the same controls and values as") else { return false };
    if range == section {
        return true;
    }
    let Some((from, to)) = range.split_once(" to ") else { return false };
    let num = |x: &str| x.rsplit(' ').next().and_then(|n| n.parse::<u32>().ok());
    let word = |x: &str| x.rsplit_once(' ').map(|w| w.0.to_string());
    match (num(from), num(to), num(section)) {
        (Some(a), Some(b), Some(n)) => word(from) == word(section) && a <= n && n <= b,
        _ => false,
    }
}

#[test]
fn the_synth_lists_every_control_under_its_sections() {
    let mut e = T::new("synth");
    e.run("track set lead instrument=synth");
    let out = e.run("fx lead show instrument");
    let all = text(&out);
    assert_eq!(out[0], "lead instrument: Synth (built-in): 132 controls");
    assert_eq!(out[1], "  preset: none (preset=<name> loads one and takes back the values set)");
    // every parameter of the synth is named: in its own row, or by the section a folded one is the same as
    let params = music_model::builtin::params("synth");
    assert_eq!(params.len(), 132);
    for q in &params {
        let row = all.contains(&format!("  \"{}\" = ", q.name));
        let folded = out.iter().any(|l| fold_covers(l, &q.group));
        assert!(row || folded, "{} ({}) is not in the list:\n{all}", q.name, q.group);
    }
    // a choice has its names, a switch on and off, a number its unit and range
    assert!(out.contains(&"  \"A shape\" = saw [sine|triangle|saw|square]".to_string()), "{all}");
    assert!(out.contains(&"  \"A on\" = on [off|on]".to_string()), "{all}");
    assert!(out.contains(&"  \"Filter 1 cutoff\" = 20000 Hz [20..20000]".to_string()), "{all}");
    assert!(out.contains(&"  \"A octave\" = 0 [-4..4 whole]".to_string()), "{all}");
    assert!(all.contains("\"Mod 1 source\" = none [none|envelope 2|envelope 3|LFO 1|LFO 2|velocity|key|mod wheel|random|amp envelope|pitch bend|aftertouch|brightness|LFO 1 x mod wheel|LFO 2 x mod wheel]"), "{all}");
    assert!(all.contains("unison detune|LFO 1 rate|LFO 2 rate]"), "{all}");
    // a long choice list is written once
    assert!(out.contains(&"  \"Filter 2 type\" = off [choices as \"Filter 1 type\"]".to_string()), "{all}");
    // sections with the same controls and values are one line
    assert!(out.contains(&"Osc C: the same controls and values as Osc B, named like \"C on\", \"C mode\"".to_string()), "{all}");
    assert!(out.contains(&"Mod 2 to Mod 8: the same controls and values as Mod 1, named like \"Mod 2 source\", \"Mod 2 target\"".to_string()), "{all}");
    for h in ["Osc A:", "Sub:", "Noise:", "Filter 1:", "Filter 2:", "Filters:", "Shaper:", "Amp:", "Amp envelope:", "Envelope 2:", "LFO 1:", "Mod 1:", "Voice:"] {
        assert!(out.iter().any(|l| l == h), "no section {h}\n{all}");
    }
    assert_eq!(out.last().unwrap(), "set one with: fx lead set instrument \"<name>\"=<value>; one section or word: fx lead show instrument <words>");
    assert!(all.len() < 4500, "the whole list is {} characters", all.len());
}

#[test]
fn a_preset_and_set_values_show_with_what_they_started_from() {
    let mut e = T::new("preset");
    e.run("track set lead instrument=\"Warm pad\"");
    e.run("fx lead set instrument \"Filter 1 cutoff\"=800 \"B shape\"=square");
    let out = e.run("fx lead show instrument");
    let all = text(&out);
    assert_eq!(out[0], "lead instrument: Synth (built-in, preset Warm pad): 132 controls");
    assert!(out[1].starts_with("  preset: Warm pad "), "{all}");
    let base = music_model::builtin::preset_values("synth", "Warm pad");
    let ps = music_model::builtin::params("synth");
    let cut = ps.iter().find(|q| q.name == "Filter 1 cutoff").unwrap();
    assert!(out.contains(&format!("  \"Filter 1 cutoff\" = 800 Hz [20..20000], preset {} Hz", base[cut.id as usize])), "{all}");
    assert!(out.contains(&"  \"B shape\" = square [sine|triangle|saw|square], preset saw".to_string()), "{all}");
    // a value the preset gives is shown as the value, with nothing after it
    let level = ps.iter().find(|q| q.name == "A level").unwrap();
    assert!(out.contains(&format!("  \"A level\" = {} [0..1]", base[level.id as usize])), "{all}");
    assert!(all.len() < 6000, "the whole list is {} characters", all.len());
    // back to the preset's value: nothing after the range
    e.run("fx lead set instrument \"Filter 1 cutoff\"=default");
    let out = e.run("fx lead show instrument \"filter 1 cutoff\"");
    assert_eq!(out[1], format!("  \"Filter 1 cutoff\" = {} Hz [20..20000]", base[cut.id as usize]));
}

#[test]
fn words_keep_the_controls_with_them_in_the_name_or_section() {
    let mut e = T::new("words");
    e.run("track set lead instrument=synth");
    let rows = |out: &[String]| out.iter().filter(|l| l.starts_with("  \"")).cloned().collect::<Vec<_>>();
    let out = e.run("fx lead show instrument filter");
    assert_eq!(out[0], "lead instrument: Synth (built-in): 11 of 132 controls have filter");
    assert_eq!(rows(&out).len(), 11, "{out:?}");
    assert!(rows(&out).iter().all(|l| l.contains("Filter")), "{out:?}");
    assert_eq!(out.last().unwrap(), "set one with: fx lead set instrument \"<name>\"=<value>");
    // a section's name finds its controls, and nothing is folded
    let out = e.run("fx lead show instrument lfo");
    assert_eq!(out[0], "lead instrument: Synth (built-in): 10 of 132 controls have lfo");
    assert!(out.iter().any(|l| l.starts_with("  \"LFO 2 rate\" = 2 Hz")), "{out:?}");
    // a whole word first: mod is the mod slots, not "A mode"
    let out = e.run("fx lead show instrument mod");
    assert_eq!(out[0], "lead instrument: Synth (built-in): 24 of 132 controls have mod");
    let out = e.run("fx lead show instrument mod 2");
    assert_eq!(out.len(), 5, "{out:?}");
    assert!(out[1].starts_with("  \"Mod 2 source\" = none [none|envelope 2|"), "{out:?}");
    // a part of a word when no control has the whole word
    let out = e.run("fx lead show instrument env");
    assert!(out.iter().any(|l| l.starts_with("  \"Envelope 3 attack\"")) && out.iter().any(|l| l.starts_with("  \"Amp release\"")), "{out:?}");
    let out = e.run("fx lead show instrument \"osc b\"");
    assert_eq!(out[0], "lead instrument: Synth (built-in): 18 of 132 controls have osc b");
    e.fails("fx lead show instrument zzz", "no control has zzz; its sections: Osc A, Osc B, Osc C, Sub, Noise, Filter 1, Filter 2, Filters, Shaper, Amp, Amp envelope, Envelope 2, Envelope 3, LFO 1, LFO 2, Mod 1,");
}

#[test]
fn a_generated_instrument_lists_its_own_controls() {
    let mut e = T::new("generated");
    e.run("track set keys instrument=\"Marimba (generated)\"");
    e.run("fx keys set instrument mallet_hardness=0.9");
    let out = e.run("fx keys show instrument");
    assert_eq!(
        out,
        [
            "keys instrument: Marimba (generated) (built-in): 8 controls",
            "  \"Level\" = 0 dB [-24..12]",
            "  \"Mallet hardness\" = 0.9 [0..1], default 0.5",
            "  \"Strike position\" = 0.15 [0..1]",
            "  \"Bar damping\" = 1 x [0.5..3]",
            "  \"Resonators\" = 0.7 [0..1]",
            "  \"Tune\" = 0 cents [-100..100]",
            "  \"Stereo width\" = 0.5 [0..1]",
            "  \"Bend range\" = 2 st [0..24]",
            "set one with: fx keys set instrument \"<name>\"=<value>",
        ]
    );
    // every generated instrument lists every control it has
    for g in music_model::builtin::GENERATED.iter() {
        e.run(&format!("track set keys instrument=\"{}\"", g.name));
        let out = e.run("fx keys show instrument");
        let ps = music_model::builtin::params(g.word);
        assert!(out[0].ends_with(&format!(": {} controls", ps.len())), "{out:?}");
        for q in &ps {
            assert!(out.iter().any(|l| l.starts_with(&format!("  \"{}\" = ", q.name))), "{}: no {} in {out:?}", g.name, q.name);
        }
    }
}

#[test]
fn the_organs_choices_have_names() {
    let mut e = T::new("organ");
    e.run("track set keys instrument=\"Drawbar organ (generated)\"");
    let out = e.run("fx keys set instrument rotary=fast percussion=third \"percussion slow\"=on");
    assert!(out.last().unwrap().ends_with("set: 10 Percussion=third, 11 Percussion slow=on, 13 Rotary speaker=fast"), "{out:?}");
    assert_eq!((e.set_value("keys", "Percussion"), e.set_value("keys", "Percussion slow"), e.set_value("keys", "Rotary speaker")), (Some(2.0), Some(1.0), Some(2.0)));
    let out = e.run("fx keys show instrument");
    assert!(out.contains(&"  \"Percussion\" = third [off|second|third], default off".to_string()), "{out:?}");
    assert!(out.contains(&"  \"Rotary speaker\" = fast [off|slow|fast], default slow".to_string()), "{out:?}");
    assert!(out.contains(&"  \"Percussion slow\" = on [off|on], default off".to_string()), "{out:?}");
    assert!(out.contains(&"Drawbars:".to_string()) && out.contains(&"  \"Drawbar 5 1/3\" = 8 [0..8]".to_string()), "{out:?}");
    // the number still works
    e.run("fx keys set instrument \"Rotary speaker\"=0");
    assert_eq!(e.set_value("keys", "Rotary speaker"), Some(0.0));
    e.fails("fx keys set instrument rotary=quick", "Drawbar organ (generated) Rotary speaker 'quick': use one of off, slow, fast");
}

#[test]
fn a_recorded_instrument_lists_its_six_values() {
    let mut e = T::new("recorded");
    e.run("track set keys instrument=\"Nylon guitar\"");
    e.run("fx keys set instrument cutoff=3000");
    let out = e.run("fx keys show instrument");
    assert_eq!(
        out,
        [
            "keys instrument: Nylon guitar (built-in): 6 controls",
            // the file's own volume, attack and release are where it starts
            "  \"Volume\" = -6 dB [-60..12]",
            "  \"Attack\" = 3 ms [0..10000]",
            "  \"Release\" = 300 ms [0..20000]",
            "  \"Cutoff\" = 3000 Hz [20..20000], default 20000 Hz",
            "  \"Tune\" = 0 st [-48..48]",
            "  \"Velocity sensitivity\" = 1 [0..1]",
            "set one with: fx keys set instrument \"<name>\"=<value>",
        ]
    );
    let out = e.run("fx keys show instrument tune");
    assert_eq!(out[0], "keys instrument: Nylon guitar (built-in): 1 of 6 controls have tune");
    assert_eq!(out.len(), 3);
}

#[test]
fn the_drum_sampler_and_the_sampler_list_their_samples_and_controls() {
    let mut e = T::new("drums");
    e.run("track set keys instrument=drums pad1=kick pad2=snare");
    let out = e.run("fx keys show instrument");
    assert_eq!(out[0], "keys instrument: Drum sampler (built-in): 99 controls");
    assert_eq!(out[1], "  pads: pad1=kick pad2=snare (pad<n>=<sample name>, pad1 to pad16; pad 1 plays the base key)");
    assert!(out.contains(&"  \"Pad 1 choke group\" = none [none|1|2|3|4|5|6|7|8]".to_string()), "{out:?}");
    assert!(out.contains(&"Pad 2 to Pad 16: the same controls and values as Pad 1, named like \"Pad 2 tune\", \"Pad 2 decay\"".to_string()), "{out:?}");
    assert!(out.contains(&"  \"Base key\" = 36 [0..112 whole]".to_string()), "{out:?}");
    // a pad with its own value is listed in full; the pads after it that are alike are one line
    e.run("fx keys set instrument \"Pad 2 tune\"=-3 \"Pad 2 choke group\"=1");
    let out = e.run("fx keys show instrument");
    assert!(out.contains(&"  \"Pad 2 tune\" = -3 st [-24..24], default 0 st".to_string()), "{out:?}");
    assert!(out.contains(&"  \"Pad 2 choke group\" = 1 [none|1|2|3|4|5|6|7|8], default none".to_string()), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("Pad 4 to Pad 16: the same controls and values as Pad 3")), "{out:?}");
    let out = e.run("fx keys show instrument pad 16");
    assert_eq!(out[0], "keys instrument: Drum sampler (built-in): 6 of 99 controls have pad 16");

    e.run("track set keys instrument=sampler sample=kick");
    let out = e.run("fx keys show instrument");
    assert_eq!(out[0], "keys instrument: Sampler (built-in): 43 controls");
    assert_eq!(out[1], "  sample: kick (sample=<sample name>)");
    for q in music_model::builtin::params("sampler") {
        assert!(out.iter().any(|l| l.starts_with(&format!("  \"{}\" = ", q.name))), "no {} in {out:?}", q.name);
    }
    assert!(out.contains(&"  \"Loop\" = off [off|forward|ping-pong]".to_string()), "{out:?}");
    let out = e.run("fx keys show instrument loop");
    assert_eq!(out[0], "keys instrument: Sampler (built-in): 4 of 43 controls have loop");
    e.run("fx keys set instrument loop=ping-pong filter=\"band 12\" mono=on");
    assert_eq!((e.set_value("keys", "Loop"), e.set_value("keys", "Filter"), e.set_value("keys", "Mono")), (Some(2.0), Some(2.0), Some(1.0)));
}

#[test]
fn a_built_in_effect_lists_its_values_ranges_and_choices() {
    let mut e = T::new("effect");
    e.run("fx keys add eq lowcut 120Hz");
    e.run("fx keys add delay 1/8 wet=20%");
    e.run("fx keys add comp");
    let out = e.run("fx keys show delay");
    assert_eq!(
        out,
        [
            "keys effect 2: delay 1/8 wet=20%: 5 controls",
            "  \"time\" = 0.5 [0.0625..8]",
            "  \"feedback\" = 30% [0%..60%]",
            "  \"wet\" = 20% [0%..100%], default 25%",
            "  \"lowcut\" = 200Hz [20Hz..2kHz]",
            "  \"highcut\" = 8kHz [1kHz..20kHz]",
            "set one with: fx keys set 2 <name>=<value>",
        ]
    );
    // by its place too; a name from the song says so
    let out = e.run("fx keys show 3");
    assert_eq!(out[0], "keys effect 3: comp: 9 controls");
    assert!(out.contains(&"  \"threshold\" = -18dB [-60dB..0dB]".to_string()) && out.contains(&"  \"key\" = none [a name]".to_string()), "{out:?}");
    // the eq: its bands are the sections, and a choice has its names
    let out = e.run("fx keys show eq");
    assert_eq!(out[0], "keys effect 1: eq lowcut 120Hz: 48 controls");
    assert!(out.contains(&"  \"mode\" = lowcut [lowcut|highcut|bell|lowshelf|highshelf|notch], default bell".to_string()), "{out:?}");
    assert!(out.contains(&"  \"freq\" = 120Hz [20Hz..20kHz], default 1kHz".to_string()), "{out:?}");
    assert!(out.contains(&"Band 8:".to_string()), "{out:?}");
    let out = e.run("fx keys show eq band 2");
    assert_eq!(out[0], "keys effect 1: eq lowcut 120Hz: 6 of 48 controls have band 2");
    assert!(out[1].starts_with("  \"b2_mode\" = "), "{out:?}");
    e.fails("fx keys show", "fx <track> show <n|effect|instrument> [changed] [<words>]");
    e.fails("fx keys show 9", "effect 9: the chain has 3");
    e.fails("fx keys show reverb", "effect 'reverb' is not in the chain");
    e.fails("fx lead show instrument", "lead has no instrument; put one on it with: track set lead instrument=\"<name>\"");
}

#[test]
fn every_built_in_effect_lists_every_parameter_it_has() {
    let mut listed = 0;
    for k in music_model::fx::EFFECTS.iter() {
        let mut e = T::new("each");
        if e.s.run(&tokenize(&format!("fx keys add {}", k.name)).unwrap()).is_err() {
            // an effect that can't be added bare
            continue;
        }
        listed += 1;
        let out = e.run("fx keys show 1");
        assert!(out[0].ends_with(&format!(": {} control{}", k.params.len(), if k.params.len() == 1 { "" } else { "s" })), "{out:?}");
        for q in k.params {
            assert!(out.iter().any(|l| l.starts_with(&format!("  \"{}\" = ", q.name))), "{}: no {} in {out:?}", k.name, q.name);
        }
    }
    assert!(listed >= 25, "only {listed} effects could be added bare");
}

#[test]
fn a_plugin_lists_the_parameters_the_plugin_host_gives() {
    let mut e = T::new("plugin");
    e.run("fx keys add plugin \"Fake Delay\"");
    e.run("fx keys set 1 Mix=0.25");
    let out = e.run("fx keys show 1");
    assert_eq!(
        out,
        [
            "keys effect 1: Fake Delay 1.2.0 (vst3): 4 controls",
            "  1 \"Mix\" = 0.25 [0..1], default 0.5",
            "  2 \"Time\" = 250 [1..2000]",
            "  3 \"Mode\" = 0 [0..3 whole]",
            "  4 \"Meter\" = 0 [0..1], read-only",
            "set one with: fx keys set 1 \"<name>\"=<value>",
        ]
    );
    e.run("track set lead instrument=plugin:\"Fake Synth\"");
    let out = e.run("fx lead show instrument cutoff");
    assert_eq!(out, ["lead instrument: Fake Synth 1.2.0 (vst3): 1 of 2 controls have cutoff", "  10 \"Filter 1 Cutoff\" = 0.7 [0..1]", "set one with: fx lead set instrument \"<name>\"=<value>"]);
    // with a preset loaded the values are in the plugin's state: the list says so and gives the defaults
    e.run("fx lead set instrument preset=Init");
    e.run("fx lead set instrument Volume=0.5");
    let out = e.run("fx lead show instrument");
    assert_eq!(out[1], "  a control with no value has the one in the plugin's state");
    assert_eq!(out[2], "  10 \"Filter 1 Cutoff\" [0..1], default 0.7");
    assert_eq!(out[3], "  11 \"Volume\" = 0.5 [0..1], default 0.8");
    // a plugin whose parameters can't be read says so
    e.run("fx keys add plugin \"Broken Verb\"");
    e.fails("fx keys show 2", "Broken Verb: its controls can't be read here: it did not load");
}

#[test]
fn a_wrong_control_name_lists_the_closest_and_the_command_that_lists_all() {
    let mut e = T::new("wrong");
    e.run("track set lead instrument=synth");
    let m = e.fails("fx lead set instrument cutof=1", "Synth has no parameter 'cutof'; near: 60 \"Filter 1 cutoff\", 66 \"Filter 2 cutoff\", 130 \"Velocity to cutoff\"; fx lead show instrument lists them all");
    assert!(!m.contains("panel"), "{m}");
    // a word of the name spelled wrong, and words in another order
    e.fails("fx lead set instrument \"Filter 1 resonanse\"=1", "near: 61 \"Filter 1 resonance\"");
    e.fails("fx lead set instrument \"cutoff filter 2\"=1", "near: 66 \"Filter 2 cutoff\"");
    // nothing like it: the command that lists them
    e.fails("fx lead set instrument nope=1", "Synth has no parameter 'nope'; fx lead show instrument lists them all");
    // the same from automate
    e.fails("automate lead \"LFO 3 rate\" 1:1 fx=instrument", "Synth has no parameter 'LFO 3 rate'; near: 89 \"LFO 1 rate\", 94 \"LFO 2 rate\"");
    // a small instrument names everything it has, and the command that shows the ranges
    e.run("track set keys instrument=\"Nylon guitar\"");
    e.fails("fx keys set instrument wobble=1", "Nylon guitar has no parameter 'wobble'; it has volume, attack, release, cutoff, tune, velocity sensitivity (fx keys show instrument shows their values and ranges)");
    // a plugin in the chain: the command names its place
    e.run("fx keys add plugin \"Fake Delay\"");
    e.fails("fx keys set 1 Tyme=3", "Fake Delay has no parameter 'Tyme'; near: 2 \"Time\"; fx keys show 1 lists them all");
    // a wrong value of a choice or a switch lists what it takes
    e.fails("fx lead set instrument \"A shape\"=sqare", "Synth A shape 'sqare': use one of sine, triangle, saw, square");
    e.fails("fx lead set instrument \"A on\"=maybe", "Synth A on 'maybe': use on or off");
    e.fails("fx lead set instrument \"Mod 1 target\"=lfo", "Synth Mod 1 target 'lfo': use one of none, pitch, A pitch");
}

#[test]
fn changed_lists_only_the_controls_that_differ_from_the_start() {
    let mut e = T::new("changed");
    e.run("track set lead instrument=synth");
    assert_eq!(e.run("fx lead show instrument changed"), ["lead instrument: Synth (built-in): no control differs from the defaults"]);
    e.run("fx lead set instrument \"Filter 1 cutoff\"=800Hz \"A shape\"=square");
    let out = e.run("fx lead show instrument changed");
    let n = music_model::builtin::params("synth").len();
    assert_eq!(out[0], format!("lead instrument: Synth (built-in): 2 of {n} controls differ from the defaults"));
    assert_eq!(out[1], "  preset: none (preset=<name> loads one and takes back the values set)");
    let rows: Vec<&String> = out.iter().filter(|l| l.starts_with("  \"")).collect();
    assert_eq!(rows.len(), 2, "{out:?}");
    assert!(rows.iter().any(|r| r.starts_with("  \"Filter 1 cutoff\" = 800 Hz [") && r.ends_with(", default 20000 Hz")), "{out:?}");
    assert!(rows.iter().any(|r| r.starts_with("  \"A shape\" = square [")), "{out:?}");
    assert_eq!(out.last().unwrap(), "set one with: fx lead set instrument \"<name>\"=<value>");
    // with words: only the changed controls that have them
    let out = e.run("fx lead show instrument changed filter");
    assert_eq!(out[0], format!("lead instrument: Synth (built-in): 1 of {n} controls with filter differ from the defaults"));
    assert_eq!(out.len(), 3, "{out:?}");
    // a value set back to where it started is not changed
    e.run("fx lead set instrument \"A shape\"=default");
    assert!(e.run("fx lead show instrument changed")[0].contains(": 1 of "));
    // a built-in effect against its defaults
    e.run("fx lead add filter lp 2kHz");
    let out = e.run("fx lead show 1 changed");
    assert!(out[0].starts_with("lead effect 1: filter lp 2kHz: ") && out[0].ends_with("differ from the defaults"), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("  \"cutoff\" = 2kHz")), "{out:?}");
}

#[test]
fn an_instrument_control_takes_its_own_unit() {
    let mut e = T::new("units");
    e.run("track set lead instrument=synth");
    let out = e.run("automate lead \"Filter 1 cutoff\" 1:400Hz 3:1.2kHz 5:2000 fx=instrument");
    assert!(out[0].ends_with("1:400, 3:1200, 5:2000"), "{out:?}");
    let out = e.run("automate lead \"Amp attack\" 1:250ms 3:0.5s fx=instrument");
    assert!(out[0].ends_with("1:250, 3:500"), "{out:?}");
    let out = e.run("automate lead Gain 1:-6dB 3:-12db fx=instrument");
    assert!(out[0].ends_with("1:-6, 3:-12"), "{out:?}");
    e.run("fx lead set instrument \"Filter 2 cutoff\"=800Hz");
    assert_eq!(e.set_value("lead", "Filter 2 cutoff"), Some(800.0));
    // a unit the control doesn't have is refused and the line names the control's unit
    e.fails("automate lead \"Filter 1 cutoff\" 1:400ms fx=instrument", "Synth Filter 1 cutoff '400ms': the control's unit is Hz");
    e.fails("automate lead \"Filter 1 resonance\" 1:3dB fx=instrument", "Synth Filter 1 resonance '3dB': the control has no unit; give a plain number");
}

#[test]
fn every_choice_of_the_synth_is_set_by_its_name() {
    let mut e = T::new("choices");
    e.run("track set lead instrument=synth");
    let ps = music_model::builtin::params("synth");
    let base = music_model::builtin::preset_values("synth", "");
    let mut choice_controls = 0;
    for q in &ps {
        let names: Vec<&str> = q.unit.split(", ").collect();
        if q.steps == 0 || names.len() != q.steps as usize + 1 {
            continue;
        }
        choice_controls += 1;
        for (i, n) in names.iter().enumerate() {
            e.run(&format!("fx lead set instrument \"{}\"=\"{n}\"", q.name));
            let want = q.min + i as f64;
            // a value equal to the default is left out of the file
            assert_eq!(e.set_value("lead", &q.name), (want != base[q.id as usize]).then_some(want), "{} = {n}", q.name);
        }
        e.run(&format!("fx lead set instrument \"{}\"=default", q.name));
    }
    // 3 oscillators x (mode, shape, table, FM from), sub shape, 2 filter types, routing, shaper,
    // 2 LFOs x (shape, sync), 8 mod slots x (source, target)
    assert_eq!(choice_controls, 12 + 1 + 2 + 1 + 1 + 4 + 16);
    // every other stepped control of the synth is a switch or a whole number in its range
    for q in ps.iter().filter(|q| q.steps > 0 && !q.unit.contains(", ")) {
        let switch = q.steps == 1 && q.min == 0.0 && q.max == 1.0 && q.unit.is_empty();
        let whole = (q.max - q.min) == q.steps as f64;
        assert!(switch || whole, "{} takes only numbers that stand for something else", q.name);
    }
}

#[test]
fn a_mod_slot_is_made_by_names_and_kept_in_the_song() {
    let mut e = T::new("mod");
    e.run("track set lead instrument=synth");
    // any case, `_` for a space, a start only one choice has
    let out = e.run("fx lead set instrument \"Mod 1 source\"=\"lfo 1 x mod wheel\" mod_1_target=PITCH \"Mod 1 amount\"=0.05 \"A unison\"=5 \"Filter 1 type\"=band \"B on\"=on \"LFO 1 sync\"=1/8T \"LFO 1 shape\"=sample_and_hold");
    assert!(
        out.last().unwrap().ends_with("set: 11 A unison=5, 18 B on=on, 59 Filter 1 type=band 12, 88 LFO 1 shape=sample and hold, 90 LFO 1 sync=1/8T, 98 Mod 1 source=LFO 1 x mod wheel, 99 Mod 1 target=pitch, 100 Mod 1 amount=0.05"),
        "{out:?}"
    );
    let v = |n: &str| e.set_value("lead", n);
    assert_eq!((v("Mod 1 source"), v("Mod 1 target"), v("Mod 1 amount")), (Some(13.0), Some(1.0), Some(0.05)));
    assert_eq!((v("A unison"), v("Filter 1 type"), v("B on"), v("LFO 1 sync"), v("LFO 1 shape")), (Some(5.0), Some(2.0), Some(1.0), Some(12.0), Some(5.0)));
    let out = e.run("fx lead show instrument mod 1");
    assert!(out[1].starts_with("  \"Mod 1 source\" = LFO 1 x mod wheel [") && out[1].ends_with("], default none"), "{out:?}");
    assert!(out[2].starts_with("  \"Mod 1 target\" = pitch ["), "{out:?}");
    assert_eq!(out[3], "  \"Mod 1 amount\" = 0.05 [-1..1], default 0");
    // a whole name wins over the names that start with it; a start several have is refused
    e.run("fx lead set instrument \"Mod 2 source\"=\"LFO 1\"");
    assert_eq!(e.set_value("lead", "Mod 2 source"), Some(3.0));
    e.fails("fx lead set instrument \"Mod 2 source\"=LFO", "Synth Mod 2 source 'LFO': use one of none, envelope 2");
    // the number still works, and a choice by name in a lane
    e.run("fx lead set instrument \"Mod 2 source\"=4");
    assert_eq!(e.set_value("lead", "Mod 2 source"), Some(4.0));
    let out = e.run("automate lead \"A shape\" 1:sine 5:square fx=instrument");
    assert!(out[0].ends_with("1:0, 5:3"), "{out:?}");
}
