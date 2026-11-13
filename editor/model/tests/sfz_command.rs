//! SFZ files by path (docs/sfz.md): `track set <t> instrument=sfz:"<full path>"`, what it says
//! about opcodes it leaves out and missing samples, what a path that isn't a full `.sfz` path or a
//! file that isn't there says, and the song file keeping the path through a reload.
//!
//! The SFZ files here name WAV files that hold a few bytes: nothing here plays audio.
//!
//! Run: cargo test -p music-model --test sfz_command

use music_model::commands::{tokenize, Env, Session};
use music_model::seams::*;
use music_model::settings::{self, Settings};
use music_model::song::Song;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

static N: AtomicUsize = AtomicUsize::new(0);

fn code() -> PathBuf {
    std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

const SONG: &str = "[song]\nname = \"t\"\nbpm = 120\nkey = \"C minor\"\nbars = 8\n\n[[tracks]]\nname = \"keys\"\n\n[[tracks]]\nname = \"bus\"\nkind = \"group\"\n";

struct T {
    dir: PathBuf,
    path: PathBuf,
    s: Session,
}

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("daw_rs_sfzcmd_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lib/samples")).unwrap();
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
        std::fs::write(&path, SONG).unwrap();
        let s = Session::new(&path, Some("claude"), Rc::new(env), Rc::new(RefCell::new(Backends::none()))).unwrap();
        T { dir, path, s }
    }
    /// An SFZ file in the library folder, with the samples it names (any bytes: not played here).
    fn sfz(&self, name: &str, text: &str, samples: &[&str]) -> String {
        for s in samples {
            std::fs::write(self.dir.join("lib/samples").join(s), b"RIFF").unwrap();
        }
        let p = self.dir.join("lib").join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().replace('\\', "/")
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
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const PIANO: &str = "<control> default_path=samples/\n<group> ampeg_release=0.4\n<region> sample=c4.wav lokey=48 hikey=66 pitch_keycenter=60\n<region> sample=c5.wav lokey=67 hikey=84 pitch_keycenter=72\n";

#[test]
fn a_track_plays_an_sfz_file_and_the_song_keeps_its_path() {
    let mut e = T::new("load");
    let path = e.sfz("Soft Piano.sfz", PIANO, &["c4.wav", "c5.wav"]);
    let out = e.run(&format!("track set keys instrument=sfz:\"{path}\""));
    assert_eq!(out[1], "keys instrument: Soft Piano (SFZ file)", "{out:?}");
    assert!(out.iter().any(|l| l.contains("plugin sfz_keys: Soft Piano (SFZ file)") && l.contains(&format!("file {path}"))), "{out:?}");
    // nothing it leaves out, nothing missing: no more lines about the file
    assert!(!out.iter().any(|l| l.contains("isn't supported") || l.contains("missing")), "{out:?}");
    let p = e.inst("keys");
    let id = format!("builtin:sfz:{path}");
    assert_eq!((p.key.as_str(), p.id.as_str(), p.format.as_str(), p.name.as_str()), ("sfz_keys", id.as_str(), "builtin", "Soft Piano"));
    // it has an instrument's values: Attack and Release add to the file's own envelopes
    let out = e.run("fx keys set instrument release=250 volume=-3");
    assert!(out.last().unwrap().contains("Volume=-3") && out.last().unwrap().contains("Release=250"), "{out:?}");
    // the file writes back the same, and a reload keeps the path and the values
    let text = std::fs::read_to_string(&e.path).unwrap();
    assert!(text.contains(&format!("id = \"{id}\"")), "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    let song = Song::load(&e.path).unwrap();
    assert_eq!(music_model::builtin::check(song.instrument("keys").unwrap()), Ok(()));
    assert_eq!(e.inst("keys").params.len(), 2);
    // the same file again keeps its values; a backslash path is the same path
    e.run(&format!("track set keys instrument=sfz:\"{}\"", path.replace('/', "\\")));
    assert_eq!(e.inst("keys").params.len(), 2);
    // the track list names it
    let out = e.run("tracks");
    assert!(out.iter().any(|l| l.contains("instrument Soft Piano (SFZ file)")), "{out:?}");
}

#[test]
fn it_says_what_the_file_uses_that_isnt_supported_and_which_samples_are_missing() {
    let mut e = T::new("notes");
    let text = "<control> default_path=samples/
<region> sample=a.wav key=60 fil_type=lpf_2p cutoff=800\n<region> sample=gone.wav key=62\n<region> sample=b.wav key=64 pitchlfo_depth=50\n";
    let path = e.sfz("Odd.sfz", text, &["a.wav", "b.wav"]);
    let out = e.run(&format!("track set keys instrument=sfz:\"{path}\""));
    assert!(out.iter().any(|l| l.contains("Odd uses what isn't supported: cutoff, fil_type, pitchlfo_depth")), "{out:?}");
    assert!(out.iter().any(|l| l.contains("Odd is missing 1 sample, first") && l.contains("gone.wav")), "{out:?}");
}

#[test]
fn a_path_that_isnt_a_full_sfz_path_or_a_file_that_isnt_there_is_refused() {
    let mut e = T::new("bad");
    e.fails("track set keys instrument=sfz:\"piano.sfz\"", "give the .sfz file's full path");
    let path = e.sfz("p.sfz", PIANO, &["c4.wav", "c5.wav"]);
    e.fails(&format!("track set keys instrument=sfz:\"{}\"", path.replace(".sfz", ".txt")), "give the .sfz file's full path");
    e.fails(&format!("track set keys instrument=sfz:\"{}\"", path.replace("p.sfz", "none.sfz")), "not found:");
    e.fails(&format!("track set bus instrument=sfz:\"{path}\""), "'bus' is a group track");
    e.fails(&format!("track set keys instrument=sfz:\"{path}\" format=vst3"), "format= goes with instrument=plugin:");
    // every sample missing: nothing to play
    let empty = e.sfz("empty.sfz", "<region> sample=nothing.wav\n", &[]);
    e.fails(&format!("track set keys instrument=sfz:\"{empty}\""), "empty has no regions this player can play");
}

#[test]
fn a_song_whose_sfz_file_is_gone_still_opens_and_says_so() {
    let mut e = T::new("gone");
    let path = e.sfz("Gone.sfz", PIANO, &["c4.wav", "c5.wav"]);
    e.run(&format!("track set keys instrument=sfz:\"{path}\""));
    std::fs::remove_file(&path).unwrap();
    let song = Song::load(&e.path).unwrap();
    assert_eq!(music_model::builtin::check(song.instrument("keys").unwrap()), Ok(()));
    let out = e.run("tracks");
    assert!(out.iter().any(|l| l.contains(&format!("instrument Gone (SFZ file not found: {path})"))), "{out:?}");
}
