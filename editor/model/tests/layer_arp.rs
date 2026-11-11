//! Layer tracks and the channel arpeggiator (Rust only; docs/guide/layers.md, docs/model.md):
//! `track layer` and `track arp`, their errors, undo, renames and the song file.
//!
//! Run: cargo test --release -p music-model --test layer_arp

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
        let dir = std::env::temp_dir().join(format!("daw_rs_layer_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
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

fn ready(e: &mut T) {
    e.run("track set beat instrument=synth");
    e.run("track set chops instrument=synth");
}

#[test]
fn layer_commands_write_the_tables_and_undo() {
    let mut e = T::new("layer");
    ready(&mut e);
    let out = e.run("track layer lead add beat db=-3 keys=0-59");
    assert_eq!(out[0], "lead layer: beat (-3 dB, keys 0-59)", "{out:?}");
    assert_eq!(out[1], "1 note clip now plays through the layer");
    assert!(e.song().clips[0].sample.is_empty());
    assert!(e.text().contains("layer = [{ track = \"beat\", db = -3.0, high = 59 }]"), "{}", e.text());
    let out = e.run("track layer lead add chops keys=C4-127 vel=20-100");
    assert_eq!(out[0], "lead layer: beat (-3 dB, keys 0-59), chops (keys 60-127, vel 20-100)");
    assert!(e.text().contains("{ track = \"chops\", low = 60, vel_low = 20, vel_high = 100 }"));
    let out = e.run("track layer lead set beat db=0 keys=all");
    assert_eq!(out[0], "lead layer: beat, chops (keys 60-127, vel 20-100)");
    assert_eq!(e.run("track layer lead"), ["lead layer: beat, chops (keys 60-127, vel 20-100)"]);
    assert!(e.run("track lead")[0].contains("layer beat, chops"), "{:?}", e.run("track lead"));
    round_trips(&e.text());
    // each command is one undo step
    e.run("undo");
    assert_eq!(e.run("track layer lead"), ["lead layer: beat (-3 dB, keys 0-59), chops (keys 60-127, vel 20-100)"], "set was one step");
    e.run("undo");
    assert_eq!(e.run("track layer lead"), ["lead layer: beat (-3 dB, keys 0-59)"], "add was one step");
    e.run("redo");
    e.run("redo");
    e.run("track layer lead remove chops");
    assert_eq!(e.run("track layer lead"), ["lead layer: beat"]);
    // the last child cannot go while note clips play only through the layer
    e.fails("track layer lead remove beat", "note clips that play only through the layer");
    e.fails("track layer lead off", "note clips that play only through the layer");
    e.run("clip remove lead 1-2");
    e.run("track layer lead off");
    assert!(!e.text().contains("layer"), "{}", e.text());
}

#[test]
fn layer_errors_leave_the_song_alone() {
    let mut e = T::new("layer_err");
    ready(&mut e);
    e.fails("track layer lead add nosuch", "no track");
    e.fails("track layer lead add lead", "itself");
    e.fails("track layer lead add bus", "has no instrument");
    e.run("track add plain");
    e.fails("track layer lead add plain", "has no instrument");
    e.fails("track layer lead set beat db=-3", "is not in the layer");
    e.fails("track layer lead remove beat", "is not in the layer");
    e.run("track layer lead add beat");
    e.fails("track layer lead add beat", "already in the layer");
    e.fails("track layer lead add chops keys=70-60", "low is above high");
    e.fails("track layer lead add chops keys=0-200", "outside 0..127");
    e.fails("track layer lead add chops vel=0-300", "0 to 127");
    e.fails("track layer lead add chops db=loud", "number of dB");
    e.fails("track layer lead add chops db=40", "-60 to 12");
    e.fails("track layer lead nope beat", "use add, set, remove or off");
    // layers don't nest, a layer has no sound or arpeggiator of its own, a child can't go
    e.fails("track layer beat add chops", "layer itself");
    e.fails("track set lead instrument=synth", "no instrument of its own");
    e.fails("track arp lead up", "a layer track has no arpeggiator");
    e.fails("track remove beat", "is in the layer of lead");
}

#[test]
fn a_renamed_child_keeps_its_place() {
    let mut e = T::new("layer_rename");
    ready(&mut e);
    e.run("track layer lead add beat keys=0-59");
    e.run("track rename beat drums");
    assert_eq!(e.run("track layer lead"), ["lead layer: drums (keys 0-59)"]);
    e.run("undo");
    assert_eq!(e.run("track layer lead"), ["lead layer: beat (keys 0-59)"]);
}

#[test]
fn arp_commands_write_the_table_and_undo() {
    let mut e = T::new("arp");
    ready(&mut e);
    let plain = e.text();
    assert_eq!(e.run("track arp beat"), ["beat: arpeggiator off"]);
    let out = e.run("track arp beat updown rate=1/8 octaves=2");
    assert_eq!(out, ["beat: arpeggiator updown, 1/8, gate 0.8, 2 octaves"]);
    assert!(e.text().contains("arp = { mode = \"updown\", rate = \"1/8\", gate = 0.8, octaves = 2 }"), "{}", e.text());
    // options change only what they name
    assert_eq!(e.run("track arp beat gate=50%"), ["beat: arpeggiator updown, 1/8, gate 0.5, 2 octaves"]);
    assert_eq!(e.run("track arp beat random seed=3 rate=1/8t"), ["beat: arpeggiator random, 1/8t, gate 0.5, 2 octaves, seed 3"]);
    assert!(e.text().contains("seed = 3"));
    assert!(e.run("track beat")[0].contains("arpeggiator random"), "{:?}", e.run("track beat"));
    round_trips(&e.text());
    e.run("undo");
    assert!(e.text().contains("mode = \"updown\", rate = \"1/8\", gate = 0.5"));
    e.run("undo");
    e.run("undo");
    e.run("track arp beat off");
    assert_eq!(e.text(), plain, "off leaves no key");
}

#[test]
fn arp_errors_leave_the_song_alone() {
    let mut e = T::new("arp_err");
    ready(&mut e);
    e.fails("track arp beat sideways", "use up, down, updown, random, played");
    e.fails("track arp beat rate=1/5", "rate '1/5'");
    e.fails("track arp beat rate=quick", "rate 'quick'");
    e.fails("track arp beat octaves=5", "octaves");
    e.fails("track arp beat octaves=1.5", "whole numbers");
    e.fails("track arp beat gate=0", "gate");
    e.fails("track arp beat gate=2", "gate");
    e.fails("track arp beat seed=-1", "seed");
    e.fails("track arp beat tempo=3", "unknown option");
    e.fails("track arp bus up", "instrument tracks");
    e.fails("track arp lead up", "instrument tracks");
    e.fails("track arp nosuch up", "no track");
}

#[test]
fn a_song_without_them_reads_and_writes_as_before() {
    let sg = Song::loads(BASE, None).unwrap();
    assert!(!sg.dumps().contains("layer") && !sg.dumps().contains("arp"));
    let mut e = T::new("plain");
    let before = e.text();
    e.run("track set beat vol=-3");
    e.run("track set beat vol=0");
    assert_eq!(e.text(), before);
    // unknown keys on the arpeggiator are refused with the allowed list
    let sy = BASE.replace("name = \"beat\"\n", "name = \"beat\"\ninstrument = \"s\"\narp = { mode = \"up\", speed = 3 }\n") + "\n[plugins.s]\nname = \"Synth\"\nid = \"builtin:synth\"\nformat = \"builtin\"\n";
    let err = Song::loads(&sy, None).and_then(|s| s.validate()).unwrap_err();
    assert!(err.contains("unknown key speed"), "{err}");
}

#[test]
fn a_layer_track_takes_note_clips_like_an_instrument_track() {
    let mut e = T::new("layer_clip");
    ready(&mut e);
    e.run("track add lay");
    e.run("track layer lay add beat");
    // the same line as on an instrument track: no sample, the note text in quotes
    let out = e.run("clip lay 3-4 notes \"1 3 5 -\"");
    assert_eq!(out[0], "clip [1] on lay: bar 3, to the end of bar 4, 3 notes over 1 bar, C1 to G1, octave 1");
    assert_eq!(e.run("clip lay 3")[1], "  [1] bar 3, to the end of bar 4, notes \"1 3 5 -\"");
    e.run("clip beat 3-4 notes \"1 3 5 -\"");
    let song = e.song();
    let on = |t: &str| song.clips.iter().filter(|c| c.track == t && c.notes.as_deref() == Some("1 3 5 -")).count();
    assert_eq!((on("lay"), on("beat")), (1, 1));
    assert!(song.clips.iter().find(|c| c.track == "lay").unwrap().sample.is_empty());
    round_trips(&e.text());
    // a sample named on a layer track is left out, and the reply says what the track plays
    let out = e.run("clip lay 5-6 kick notes \"1\"");
    assert_eq!(out[1], "  left out 'kick': lay plays its layer, so its note clips take no sample (clip lay 5-6 notes \"...\")");
    assert_eq!(e.song().clips.last().unwrap().sample, "");
}
