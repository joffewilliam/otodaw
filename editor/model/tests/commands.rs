//! The command tests of tools/music/daw/test_commands.py and the song tests of test_daw.py,
//! ported to the Rust model.
//!
//! Each test makes its own song in a new temp folder and runs commands on it. Audio goes
//! through `Fake`, a small SampleBuilder and Renderer that know four generated sources (hit,
//! bass, pad, off) by length and root note and follow the edits that change those (trim,
//! stretch, pitch, chop, resample). So these tests check the command layer: syntax, output
//! text, errors, song changes, undo, the lock, the log, notes, offers and git. What a real
//! engine hears (measure flags, rendered levels, a split playing the same, a resample following
//! its track, Surge builds) stays with the Python tests and the parity harness until the Rust
//! engine implements the seams.

use music_model::changes::ChangesLog;
use music_model::layout;
use music_model::commands::{self, join_tokens, run_batch, split_edits, tokenize, Env, Session, HISTORY_KEEP};
use music_model::seams::*;
use music_model::settings::{self, Settings};
use music_model::song::{Clip, Song};
use indexmap::IndexMap;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

// ---------------------------------------------------------------- the fake audio side
/// Generated test sources: (seconds, root MIDI note).
fn source(stem: &str) -> Option<(f64, Option<f64>)> {
    match stem {
        "hit" => Some((0.12, Some(45.0))),
        "bass" => Some((4.0, Some(36.0))),
        "pad" => Some((3.0, Some(60.0))),
        "off" => Some((1.0, Some(37.0))),
        _ => None,
    }
}

fn time_s(t: &str, beat_s: f64, len: f64) -> f64 {
    if t == "end" {
        len
    } else if let Some(b) = t.strip_suffix('b') {
        b.parse::<f64>().unwrap() * beat_s
    } else if let Some(m) = t.strip_suffix("ms") {
        m.parse::<f64>().unwrap() / 1000.0
    } else {
        t.trim_end_matches('s').parse::<f64>().unwrap()
    }
}

struct Built {
    secs: f64,
    root: Option<f64>,
    slices: Vec<(f64, f64)>,
}

fn fake_build(song: &Song, name: &str) -> SR<Built> {
    let base = name.split('.').next().unwrap();
    let sd = song.sample(base).map_err(SeamError::User)?;
    let (mut secs, mut root) = if sd.from == "resample" {
        let w: Vec<&str> = sd.edits[0].split_whitespace().collect();
        if w[1] == "synth" {
            (4.0 * song.beat_s(), None)
        } else {
            let t = song.track(w[2]).map_err(SeamError::User)?;
            let want = if w[1] == "track" { "track" } else { "group" };
            if t.kind != want {
                return Err(SeamError::User(format!("'{}' is a {} track", w[2], t.kind)));
            }
            let (a, b) = w[3].split_once('-').map(|(a, b)| (a.parse::<i64>().unwrap(), b.parse::<i64>().unwrap())).unwrap();
            ((b - a + 1) as f64 * song.bar_s(), None)
        }
    } else {
        let stem = Path::new(&sd.from).file_stem().unwrap().to_string_lossy().to_string();
        source(&stem).ok_or_else(|| SeamError::User(format!("no such file {}", sd.from)))?
    };
    let mut slices = vec![];
    for e in &sd.edits {
        let w: Vec<&str> = e.split_whitespace().collect();
        match w[0] {
            "pitch" => root = root.map(|r| r + w[1].parse::<f64>().unwrap()),
            "trim" => secs = time_s(w[2], song.beat_s(), secs) - time_s(w[1], song.beat_s(), secs),
            "stretch" => secs *= w[1].parse::<f64>().unwrap() / w.get(2).map(|x| x.parse::<f64>().unwrap()).unwrap_or(song.tempo()),
            "chop" if w[1] == "beats" => {
                let step = w[2].parse::<f64>().unwrap() * song.beat_s();
                slices = (0..(secs / step).round() as usize).map(|i| (i as f64 * step, ((i + 1) as f64 * step).min(secs))).collect();
            }
            "chop" => {
                // `chop at` keeps its times; the fake `chop onsets` finds a hit every 0.75 s
                let mut starts: Vec<f64> = if w[1] == "at" {
                    w[2..].iter().map(|t| time_s(t, song.beat_s(), secs)).filter(|&t| t > 0.0 && t < secs).collect()
                } else {
                    (1..).map(|i| i as f64 * 0.75).take_while(|&t| t < secs).collect()
                };
                starts.insert(0, 0.0);
                starts.sort_by(|a, b| a.partial_cmp(b).unwrap());
                slices = starts.iter().enumerate().map(|(i, &a)| (a, starts.get(i + 1).copied().unwrap_or(secs))).collect();
            }
            _ => {}
        }
    }
    if let Some(i) = name.split('.').nth(1) {
        let i: usize = i.parse().unwrap();
        if slices.is_empty() {
            return Err(SeamError::User("sample has no slices (add a chop edit)".into()));
        }
        if i >= slices.len() {
            return Err(SeamError::User(format!("slice {i}: the sample has {} slices (0..{})", slices.len(), slices.len() - 1)));
        }
        let (a, b) = slices[i];
        return Ok(Built { secs: b - a, root, slices: vec![] });
    }
    Ok(Built { secs, root, slices })
}

struct Fake;

const SR: f64 = 48000.0;

impl SampleBuilder for Fake {
    fn build(&mut self, song: &Song, name: &str) -> SR<BuiltSample> {
        let b = fake_build(song, name)?;
        Ok(BuiltSample {
            sr: SR as u32,
            frames: (b.secs * SR).round() as usize,
            peak_db: -6.0,
            slices: b.slices.iter().map(|(a, c)| ((a * SR).round() as usize, (c * SR).round() as usize)).collect(),
            build_s: 0.0,
        })
    }
    fn root_midi(&mut self, song: &Song, name: &str) -> SR<Option<f64>> {
        Ok(fake_build(song, name)?.root)
    }
    fn chroma_key(&mut self, _: &Song, _: &str) -> SR<KeyRead> {
        Ok(KeyRead { pc: None, mode: "minor".into(), corr: 0.0 })
    }
    fn write_wav(&mut self, song: &Song, name: &str, path: &Path) -> SR<()> {
        fake_build(song, name)?;
        std::fs::write(path, b"RIFF").map_err(|e| SeamError::User(e.to_string()))
    }
    fn write_wav32(&mut self, song: &Song, name: &str, path: &Path) -> SR<()> {
        self.write_wav(song, name, path)
    }
    /// A sample whose name starts with `w` measures: even slices low, loud hits; odd ones high,
    /// quiet tails. Every other sample gets no measurements, like an audio side without them.
    /// A sample whose name starts with `boom` panics, as a bug in the audio side does.
    fn slice_facts(&mut self, song: &Song, name: &str) -> SR<Vec<SliceFacts>> {
        if name.starts_with("boom") {
            panic!("index out of bounds: the len is 5760 but the index is 9000");
        }
        if !name.starts_with('w') {
            return Ok(vec![]);
        }
        let b = fake_build(song, name)?;
        Ok(b.slices
            .iter()
            .enumerate()
            .map(|(i, (a, _))| {
                let even = i % 2 == 0;
                SliceFacts { start_s: *a, peak_db: -6.0, loudest_db: if even { -9.0 } else { -24.0 }, median_hz: if even { 120.0 } else { 6000.0 }, rise_db: if even { 30.0 } else { 0.0 } }
            })
            .collect())
    }
}

thread_local! {
    /// The key check of this test's last fake `measure` or stems render.
    static KEY: RefCell<Option<music_model::render_check::KeyCheck>> = const { RefCell::new(None) };
    /// How many of this test's fake renders were renders for the checks.
    static CHECK_RENDERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The fake key check: every plain track whose name starts with `sour` is out of key.
fn fake_key_check(song: &Song) {
    use music_model::render_check::{KeyCheck, KeyProblem};
    let sour: Vec<&str> = song.tracks.iter().filter(|t| t.name.starts_with("sour")).map(|t| t.name.as_str()).collect();
    let rows: Vec<String> = song.tracks.iter().filter(|t| t.kind == "track").map(|t| format!("{} {}", t.name, if sour.contains(&t.name.as_str()) { "OUT (bars 1-2)" } else { "in key" })).collect();
    let k = KeyCheck {
        checked: true,
        lines: vec![format!("key of the stems: {}", rows.join(", "))],
        problems: sour.iter().map(|n| KeyProblem { track: n.to_string(), line: format!("out of key: bars 1-2: {n}: it sounds C#, not in C minor (40% of its tones); use another sample") }).collect(),
        ..KeyCheck::default()
    };
    KEY.with(|c| *c.borrow_mut() = Some(k));
}

impl Renderer for Fake {
    fn render(&mut self, song: &Song, first: i64, last: i64, out: &Path, mp3: bool, stems: bool) -> SR<RenderReport> {
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        std::fs::write(out, b"RIFF").unwrap();
        if mp3 {
            std::fs::write(out.with_extension("mp3"), b"ID3").unwrap();
        }
        if stems {
            fake_key_check(song);
        }
        Ok(RenderReport { bars: (first..=last).map(|b| (b, -12.0)).collect(), target_lufs: -7.0, ..Default::default() })
    }
    fn render_for_checks(&mut self, song: &Song, first: i64, last: i64, out: &Path, mp3: bool) -> SR<RenderReport> {
        CHECK_RENDERS.with(|c| c.set(c.get() + 1));
        self.render(song, first, last, out, mp3, true)
    }
    /// A plain track sounds in a bar when one of its clips plays there.
    fn sounding(&mut self, song: &Song, first: i64, last: i64, _: f64) -> SR<IndexMap<String, Vec<bool>>> {
        let mut out = IndexMap::new();
        for t in song.tracks.iter().filter(|t| t.kind == "track") {
            let row = (first..=last)
                .map(|b| {
                    song.clips_on(&t.name).iter().any(|(_, c)| {
                        let (t0, t1) = song.clip_span(c);
                        t0 < song.bar_time(b as f64 + 1.0) - 1e-9 && t1 > song.bar_time(b as f64) + 1e-9
                    })
                })
                .collect();
            out.insert(t.name.clone(), row);
        }
        Ok(out)
    }
    fn measure(&mut self, song: &Song, first: i64, last: i64) -> SR<Vec<String>> {
        fake_key_check(song);
        Ok(vec![format!("measure bars {first}-{last}")])
    }
    fn key_check(&mut self) -> Option<music_model::render_check::KeyCheck> {
        KEY.with(|c| c.borrow().clone())
    }
}

fn backends() -> Rc<RefCell<Backends>> {
    Rc::new(RefCell::new(Backends { samples: Box::new(Fake), render: Box::new(Fake), library: Box::new(NoAudio) }))
}

// ---------------------------------------------------------------- a test folder and its session
static N: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("daw_rs_test_{}_{}_{name}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn code() -> PathBuf {
    std::fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

fn env_for(dir: &Path) -> Rc<Env> {
    let st = Settings {
        tools: dir.join("tools"),
        projects: dir.join("projects"),
        sample_folders: vec![],
        instrument_folders: vec![],
        plugin_folders: vec![],
        song_folders: vec![dir.to_path_buf()],
        reports: dir.join("reports"),
        mcp_port: settings::MCP_PORT,
        file: None,
        code: code(),
    };
    let mut env = Env::new(st);
    env.cache = dir.join("cache");
    env.user_data = dir.join("user");
    Rc::new(env)
}

struct T {
    dir: PathBuf,
    path: PathBuf,
    env: Rc<Env>,
    s: Session,
    files: IndexMap<&'static str, String>,
}

impl T {
    fn new(name: &str) -> T {
        T::who(name, "claude")
    }
    fn who(name: &str, who: &str) -> T {
        let dir = temp_dir(name);
        let mut files = IndexMap::new();
        for n in ["hit", "bass", "pad", "off"] {
            let p = dir.join(format!("{n}.wav"));
            std::fs::write(&p, b"RIFF").unwrap();
            files.insert(n, p.to_string_lossy().replace('\\', "/"));
        }
        let env = env_for(&dir);
        let path = dir.join("t.song.toml");
        let s = Session::new(&path, Some(who), env.clone(), backends()).unwrap();
        T { dir, path, env, s, files }
    }
    fn run(&mut self, line: &str) -> Vec<String> {
        let toks = tokenize(line).unwrap();
        self.s.run(&toks).unwrap_or_else(|e| panic!("'{line}' failed: {e}"))
    }
    fn text(&self) -> Option<String> {
        std::fs::read_to_string(&self.path).ok()
    }
    /// The line fails with an error that holds `m`, and leaves the song file as it was.
    fn fails(&mut self, line: &str, m: &str) -> String {
        let before = self.text();
        let toks = tokenize(line).unwrap();
        match self.s.run(&toks) {
            Ok(out) => panic!("'{line}' did not fail (expected '{m}'): {out:?}"),
            Err(e) => {
                assert!(e.contains(m), "'{line}': error '{e}' lacks '{m}'");
                assert_eq!(self.text(), before, "'{line}' failed but changed the song file");
                e
            }
        }
    }
    fn other(&self, who: &str) -> Session {
        Session::new(&self.path, Some(who), self.env.clone(), backends()).unwrap()
    }
    fn song(&self) -> Song {
        Song::load(&self.path).unwrap()
    }
    fn basic(mut self, bars: i64) -> T {
        self.run(&format!("new key=\"C minor\" bpm=120 bars={bars} genre=riddim"));
        let (h, b, p) = (self.files["hit"].clone(), self.files["bass"].clone(), self.files["pad"].clone());
        self.run(&format!("sample hit \"{h}\""));
        self.run(&format!("sample bass \"{b}\" chop beats 0.5"));
        self.run(&format!("sample pad \"{p}\""));
        self.run("track add kick");
        self.run("track add bass_a");
        self.run("track add pad");
        self
    }
    fn clips(&self, track: &str) -> Vec<Clip> {
        self.song().clips_on(track).into_iter().map(|(_, c)| c.clone()).collect()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn u(s: &mut Session, line: &str) -> Vec<String> {
    s.run(&tokenize(line).unwrap()).unwrap_or_else(|e| panic!("'{line}' failed: {e}"))
}

fn v(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|x| x.to_string()).collect()
}

fn place(c: &Clip) -> ([i64; 2], f64, Option<f64>) {
    (c.bars, c.beat.v, c.beats.map(|b| b.v))
}

// ---------------------------------------------------------------- parsing
#[test]
fn tokenize_and_split_edits() {
    assert_eq!(tokenize("new key=\"D# minor\" bpm=140").unwrap(), v(&["new", "key=D# minor", "bpm=140"]));
    assert_eq!(
        tokenize("clip sub 9-16 sub notes '1 . . - | 1 . 5, .'  # the sub").unwrap(),
        v(&["clip", "sub", "9-16", "sub", "notes", "1 . . - | 1 . 5, ."])
    );
    assert!(tokenize("   # only a comment").unwrap().is_empty());
    assert_eq!(tokenize("sample x \"a b.wav\" tune D#1").unwrap(), v(&["sample", "x", "a b.wav", "tune", "D#1"]));
    match tokenize("new key=\"F minor") {
        Err(commands::CmdError::Bad(e)) => assert!(e.contains("quote"), "{e}"),
        o => panic!("an open quote must fail: {o:?}"),
    }
    assert_eq!(split_edits(&v(&["tune", "D#1", "trim", "0", "1.8s,", "fade", "out", "40ms"])), v(&["tune D#1", "trim 0 1.8s", "fade out 40ms"]));
}

#[test]
fn join_tokens_round_trip() {
    for line in [
        "new key=\"D# minor\" bpm=140",
        "clip sub 9-16 sub notes \"1 . 5' . | 1 . 5, .\"",
        "note add \"it's \\\"loud\\\" here\"",
        "fx bass add eq lowcut 120Hz",
        "sample x \"a b#c.wav\"",
    ] {
        let toks = tokenize(line).unwrap();
        assert_eq!(tokenize(&join_tokens(&toks)).unwrap(), toks, "{line} -> {}", join_tokens(&toks));
    }
}

// ---------------------------------------------------------------- commands
#[test]
fn new_song_section() {
    let mut e = T::new("new");
    e.fails("track add kick", "new key=");
    let out = e.run("new key=\"C minor\" bpm=120 bars=8");
    assert!(e.path.exists() && out[0].contains("120 BPM"), "{out:?}");
    e.fails("new key=\"F minor\"", "already exists");
    e.fails("new bpm=120", "");
    e.run("song bars=16 bpm=125");
    let sg = e.song();
    assert!(sg.info.bars == 16 && sg.info.bpm.unwrap().v == 125.0);
    e.run("section intro 1-8 drop 9-16");
    assert_eq!(e.song().info.sections.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["intro", "drop"]);
    e.fails("section outro 9-20", "run past");
    e.run("section remove intro");
    assert_eq!(e.song().info.sections.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["drop"]);
    e.fails("frobnicate", "unknown command");
    e.fails("levels render=1-16", "its own tool");
    e.fails("fx master", "isn't a track");
    assert!(e.fails("secton a 1-2", "unknown command").contains("did you mean"));
}

#[test]
fn sample_edits() {
    let mut e = T::new("sample").basic(8);
    let b = e.files["bass"].clone();
    let out = e.run(&format!("sample b2 \"{b}\" trim 0 2b, fade out 20ms pitch -12"));
    assert_eq!(e.song().samples["b2"].edits, v(&["trim 0 2b", "fade out 20ms", "pitch -12"]));
    assert!(out[1].contains("1.00 s") && out[1].contains("C1"), "{out:?}");
    e.run("sample b2 + normalize -3");
    assert_eq!(e.song().samples["b2"].edits.last().unwrap(), "normalize -3");
    e.run("sample b3 bass pitch 12");
    let sg = e.song();
    assert_eq!(sg.samples["b3"].edits, v(&["chop beats 0.5", "pitch 12"]));
    assert_eq!(sg.samples["b3"].from, sg.samples["bass"].from);
    let out = e.run("sample bass");
    assert!(out[0].contains("16 slices") && out[0].contains("C2"), "{out:?}");
    e.fails("sample b2 + stretch fast", "not a number");
    e.fails("sample x nothing_like_this_exists_anywhere", "not a file or a library id");
    e.run("sample remove b3");
    assert!(!e.song().samples.contains_key("b3"));
    let out = e.run("audition bass.3");
    assert!(e.dir.join("reports/t/audition/bass_3.wav").exists() && out[0].contains("0.25 s"), "{out:?}");
}

#[test]
fn slice_points() {
    let mut e = T::new("slices").basic(8);
    // bass is 4 s at 120 BPM with chop beats 0.5: 16 slices of 0.25 s
    let out = e.run("slice bass");
    assert!(out[0].starts_with("bass: 16 slices (0-15) at 0.000, 0.250, 0.500"), "{out:?}");
    // the chop edit becomes explicit points in its place; edits after it stay after it
    e.run("sample bass + normalize -3");
    e.run("slice bass equal 4");
    assert_eq!(e.song().samples["bass"].edits, v(&["chop at 1 2 3", "normalize -3"]));
    e.run("slice bass add 2.5s");
    assert_eq!(e.song().samples["bass"].edits[0], "chop at 1 2 2.5 3");
    e.run("slice bass move 3 2.75");
    assert_eq!(e.song().samples["bass"].edits[0], "chop at 1 2 2.75 3");
    // beats are kept as seconds: 3b at 120 BPM is 1.5 s
    e.run("slice bass move 1 3b");
    assert_eq!(e.song().samples["bass"].edits[0], "chop at 1.5 2 2.75 3");
    e.run("slice bass remove 2");
    assert_eq!(e.song().samples["bass"].edits[0], "chop at 1.5 2.75 3");
    let out = e.run("slice bass onsets");
    assert_eq!(e.song().samples["bass"].edits[0], "chop at 0.75 1.5 2.25 3 3.75");
    assert!(out[0].starts_with("bass: 6 slices (0-5)"), "{out:?}");
    // the points survive save and reopen, and the file reads back byte for byte
    let text = e.text().unwrap();
    assert!(text.contains("\"chop at 0.75 1.5 2.25 3 3.75\""), "{text}");
    let back = Song::loads(&text, Some(&e.path)).unwrap();
    assert_eq!(back.samples["bass"].edits[0], "chop at 0.75 1.5 2.25 3 3.75");
    assert_eq!(back.dumps(), text);
    // a sample without a chop edit gets one at the end
    e.run("slice pad add 1s");
    assert_eq!(e.song().samples["pad"].edits, v(&["chop at 1"]));
    e.run("slice pad clear");
    assert!(e.song().samples["pad"].edits.is_empty());
    // each change is one undo step
    e.run("slice pad equal 3");
    e.run("slice pad remove 1");
    assert_eq!(e.song().samples["pad"].edits, v(&["chop at 2"]));
    e.run("undo");
    assert_eq!(e.song().samples["pad"].edits, v(&["chop at 1 2"]));
    e.run("undo");
    assert!(e.song().samples["pad"].edits.is_empty());
    e.run("redo");
    assert_eq!(e.song().samples["pad"].edits, v(&["chop at 1 2"]));
    // errors leave the song as it was
    e.fails("slice bass.3", "not a slice");
    e.fails("slice nope", "nope");
    e.fails("slice bass move 0 1s", "slice 0 starts the sample");
    e.fails("slice bass remove 0", "slice 0 starts the sample");
    e.fails("slice bass remove 9", "the sample has 6 slices (0-5)");
    e.fails("slice bass move 2 0.5s", "stays between slice 1 and slice 3");
    e.fails("slice bass add 9s", "outside the sample");
    e.fails("slice bass add 0", "outside the sample");
    e.fails("slice bass add 1.5s", "within 1 ms");
    e.fails("slice bass add fast", "not a time");
    e.fails("slice bass equal 0", "from 1 to 128");
    e.fails("slice bass equal x", "from 1 to 128");
    e.fails("slice hit clear", "has no slices");
    e.fails("slice bass split", "use: slice <sample>");
    // a clip on a slice past the last one stops the change
    e.run("clip bass_a 1 bass.5");
    e.fails("slice bass remove 2", "bass.5 would be past the last slice (0-4)");
    e.fails("slice bass clear", "bass.5 would be past the last slice (no slices)");
    e.run("slice bass move 5 3.9s");
    assert_eq!(e.song().samples["bass"].edits[0], "chop at 0.75 1.5 2.25 3 3.9");
    // help
    let h = e.run("help slice");
    assert!(h.iter().any(|l| l.contains("slice <sample> [onsets")), "{h:?}");
}

/// `slice <sample> set <n> ...`: pitch, gain and reverse per slice, stored on the sample.
/// A command that panics fails its line like an internal error: the song stays as it was, the
/// lock goes, and the next command runs. Unwinding out of `run`, the panic ended the thread that
/// runs every song command, and the editor took no command until it restarted (2026-11-11).
#[test]
fn a_command_that_panics_fails_and_the_next_one_runs() {
    let mut e = T::new("panic").basic(4);
    let hit = e.files["hit"].clone();
    let err = e.fails(&format!("sample boom \"{hit}\" chop at 0.05"), "internal error in sample: index out of bounds: the len is 5760 but the index is 9000");
    assert!(err.ends_with("; the song is unchanged"), "{err}");
    assert!(!e.song().samples.contains_key("boom"));
    assert!(!PathBuf::from(format!("{}.lock", e.path.display())).exists(), "the lock is left after the panic");
    e.run("track add after_panic");
    assert!(e.song().has_track("after_panic"));
}

#[test]
fn slice_settings() {
    let mut e = T::new("slice_set").basic(8);
    e.run("slice bass equal 6");
    let out = e.run("slice bass set 2 pitch=3 gain=-2.5 reverse");
    assert_eq!(out, v(&["bass.2: pitch 3 st, gain -2.5 dB, reverse"]));
    e.run("slice bass set 4 pitch=-5");
    let set = |e: &T| e.song().samples["bass"].slices.iter().map(|x| (x.slice, x.pitch.v, x.gain_db.v, x.reverse)).collect::<Vec<_>>();
    assert_eq!(set(&e), vec![(2, 3.0, -2.5, true), (4, -5.0, 0.0, false)]);
    // the file keeps them, defaults left out, and reads back byte for byte
    let text = e.text().unwrap();
    assert!(text.contains("slices = [\n  { slice = 2, pitch = 3, gain_db = -2.5, reverse = true },\n  { slice = 4, pitch = -5 },\n]"), "{text}");
    let back = Song::loads(&text, Some(&e.path)).unwrap();
    assert_eq!(back.dumps(), text);
    assert_eq!(back.samples["bass"].slices, e.song().samples["bass"].slices);
    // all values back to the default drops the entry; a song without settings has no key
    e.run("slice bass set 4 pitch=0");
    assert_eq!(set(&e), vec![(2, 3.0, -2.5, true)]);
    e.run("slice bass set 2 forward gain=0 pitch=0");
    assert!(set(&e).is_empty());
    assert!(!e.text().unwrap().contains("slices ="));
    e.run("slice bass set 2 pitch=3 reverse");
    e.run("slice bass set 4 gain=6");
    // add and remove move the settings of the slices after them
    e.run("slice bass add 0.1s");
    assert_eq!(set(&e).iter().map(|x| x.0).collect::<Vec<_>>(), vec![3, 5]);
    e.run("slice bass remove 3");
    assert_eq!(set(&e).iter().map(|x| x.0).collect::<Vec<_>>(), vec![5 - 1]);
    // move keeps them; a new cut drops them; one undo step each
    e.run("slice bass move 4 3.1s");
    assert_eq!(set(&e).len(), 1);
    e.run("slice bass equal 3");
    assert!(set(&e).is_empty());
    e.run("undo");
    assert_eq!(set(&e).len(), 1);
    e.run("redo");
    assert!(set(&e).is_empty());
    // errors
    e.fails("slice bass set 9 pitch=1", "the sample has 3 slices (0-2)");
    e.fails("slice bass set 1 pitch=25", "pitch '25' should be a number from -24 to 24");
    e.fails("slice bass set 1 gain=13", "gain '13' should be a number from -60 to 12");
    e.fails("slice bass set 1 pitch=x", "pitch 'x'");
    e.fails("slice bass set 1 loud", "'loud' is not pitch=");
    e.fails("slice bass set 1", "give pitch=");
    e.fails("slice bass set", "use: slice <sample>");
    // a sample edit that keeps the source keeps the settings
    e.run("slice bass set 1 pitch=2");
    e.run("sample bass + drive 3dB");
    assert_eq!(set(&e).len(), 1);
    let h = e.run("help slice");
    assert!(h.iter().any(|l| l.contains("set <n>")), "{h:?}");
}

#[test]
fn tracks_groups_returns() {
    let mut e = T::new("tracks").basic(8);
    e.run("group drums kick vol=-3");
    e.run("group low bass_a");
    e.run("return verb reverb size=60% wet=100% vol=-3");
    e.run("send pad verb -12");
    e.run("sidechain bass_a pad from kick depth=8dB release=150ms");
    let sg = e.song();
    assert!(sg.track("kick").unwrap().group == "drums" && sg.track("drums").unwrap().kind == "group" && sg.track("drums").unwrap().volume_db.v == -3.0);
    assert!(sg.track("verb").unwrap().kind == "return" && sg.track("verb").unwrap().fx == v(&["reverb size=60% wet=100%"]));
    assert_eq!(sg.track("pad").unwrap().sends.iter().map(|(k, x)| (k.as_str(), x.v)).collect::<Vec<_>>(), [("verb", -12.0)]);
    let sc = &sg.track("bass_a").unwrap().sidechain;
    assert_eq!(sc.keys().collect::<Vec<_>>(), ["from", "depth_db", "release_ms"]);
    assert!(sc["from"].str() == "kick" && sc["depth_db"].as_num() == Some(8.0) && sc["release_ms"].as_num() == Some(150.0));
    e.run("track set pad vol=-6 pan=0.3 mute");
    let t = e.song().track("pad").unwrap().clone();
    assert!((t.volume_db.v, t.pan.v, t.mute) == (-6.0, 0.3, true));
    e.run("track pad unmute");
    assert!(!e.song().track("pad").unwrap().mute);
    e.fails("track add kick", "already exists");
    e.fails("track set pad vol=20", "outside");
    e.fails("send pad nowhere -3", "no such track");
    e.fails("sidechain pad from nobody", "no such track");
    e.run("sidechain pad off");
    e.run("send pad verb off");
    e.run("track rename pad keys");
    assert!(e.song().has_track("keys"));
    e.fails("track remove kick", "");
    e.run("track remove keys");
    assert!(!e.song().has_track("keys"));
}

#[test]
fn pre_fader_sends_and_sends_to_groups() {
    let mut e = T::new("presend").basic(8);
    e.run("group drums kick");
    e.run("return verb reverb size=60% wet=100%");
    e.run("send pad verb -12");
    let post = e.text().unwrap();
    assert!(post.contains("sends = { verb = -12.0 }"), "{post}");
    // pre: written as a table, read back, written the same
    e.run("send pad verb -12 pre");
    assert!(e.song().track("pad").unwrap().pre_sends.contains("verb"));
    let pre = e.text().unwrap();
    assert!(pre.contains("sends = { verb = { db = -12.0, pre = true } }"), "{pre}");
    assert_eq!(Song::loads(&pre, None).unwrap().dumps(), pre);
    // a level alone keeps the mode; pre or post alone changes only the mode
    e.run("send pad verb -6");
    assert!(e.song().track("pad").unwrap().pre_sends.contains("verb"));
    e.run("send pad verb post");
    assert!(e.song().track("pad").unwrap().pre_sends.is_empty());
    assert_eq!(e.song().track("pad").unwrap().sends["verb"].v, -6.0);
    e.run("send pad verb -12");
    assert_eq!(e.text().unwrap(), post, "post is the default and is not written");
    e.fails("send pad drums pre", "no send to drums");
    e.fails("send pad verb -12 early", "use pre or post");
    e.fails("send pad verb pre post", "send <track>");
    // the mode is one undo step
    e.run("send pad verb pre");
    e.run("undo");
    assert_eq!(e.text().unwrap(), post);
    // a rename follows the mode; off drops it
    e.run("send pad verb pre");
    e.run("track rename verb room");
    assert!(e.song().track("pad").unwrap().pre_sends.contains("room"));
    e.run("send pad room off");
    assert!(e.song().track("pad").unwrap().pre_sends.is_empty());
    // sends to a group
    e.run("send pad drums -6");
    assert_eq!(e.song().track("pad").unwrap().sends["drums"].v, -6.0);
    // sends to a plain track, and the loop one back would make
    e.run("send pad bass_a -6");
    assert_eq!(e.song().track("pad").unwrap().sends["bass_a"].v, -6.0);
    e.fails("send bass_a pad -6", "would make a loop (bass_a -> pad -> bass_a)");
    e.run("send pad bass_a off");
    // loops: a group sent into its own child, and a group into itself
    e.run("group outer drums");
    e.fails("send outer drums -6", "would make a loop (outer -> drums -> outer)");
    e.fails("send outer outer -6", "would make a loop");
    e.run("send drums outer -6");
    e.fails("send outer drums -3", "loop");
    e.run("send drums outer off");
    // a track's send to the group it is in is no loop
    e.run("send kick drums -6");
}

#[test]
fn comp_and_gate_look_ahead() {
    let mut e = T::new("lookahead").basic(8);
    e.run("fx bass_a add comp threshold=-20dB lookahead=4ms");
    e.run("fx bass_a add gate -50dB lookahead=0ms");
    assert_eq!(e.song().track("bass_a").unwrap().fx, v(&["comp threshold=-20dB lookahead=4ms", "gate -50dB lookahead=0ms"]));
    // the default (1 ms) is not written, so old songs are the same bytes
    e.run("fx bass_a set comp lookahead=1ms");
    e.run("fx bass_a set gate lookahead=1");
    assert_eq!(e.song().track("bass_a").unwrap().fx, v(&["comp threshold=-20dB", "gate -50dB"]));
    e.fails("fx bass_a set comp lookahead=11ms", "outside");
    e.fails("fx bass_a set comp lookahead=2.5ms", "whole milliseconds");
    e.run("fx bass_a set 1 lookahead=10ms");
    e.run("undo");
    assert_eq!(e.song().track("bass_a").unwrap().fx, v(&["comp threshold=-20dB", "gate -50dB"]));
}

#[test]
fn limiter_flanger_phaser_and_pitch_effects() {
    let mut e = T::new("engine_fx").basic(8);
    e.run("fx bass_a add limiter gain=6dB ceiling=-2dB");
    e.run("fx bass_a add flanger rate=0.5Hz feedback=-40% mix=30%");
    e.run("fx bass_a add phaser stages=6 center=2kHz");
    e.run("fx bass_a add pitch -5 formant=3 formant_comp=on formant_base=110");
    e.run("fx bass_a add pitch 2.5");
    assert_eq!(
        e.song().track("bass_a").unwrap().fx,
        v(&[
            "limiter gain=6dB ceiling=-2dB",
            "flanger rate=0.5Hz feedback=-40% mix=30%",
            "phaser stages=6 center=2kHz",
            "pitch -5 formant=3 formant_comp=on formant_base=110",
            "pitch 2.5",
        ])
    );
    // defaults are not written: a bare effect is its name (as typed; a set writes the canonical line)
    e.run("fx bass_a add limiter");
    e.run("fx bass_a add flanger");
    e.run("fx bass_a add pitch");
    let fx = e.song().track("bass_a").unwrap().fx.clone();
    assert_eq!(&fx[5..], &v(&["limiter", "flanger", "pitch"])[..]);
    // set keeps the rest; a value back at its default is dropped from the line
    e.run("fx bass_a set 1 ceiling=-1dB");
    e.run("fx bass_a set 4 formant_comp=off formant_base=150");
    let fx = e.song().track("bass_a").unwrap().fx.clone();
    assert_eq!(fx[0], "limiter gain=6dB");
    assert_eq!(fx[3], "pitch -5 formant=3");
    // ranges are checked, not clamped
    e.fails("fx bass_a add limiter gain=30dB", "outside");
    e.fails("fx bass_a add limiter ceiling=1dB", "outside");
    e.fails("fx bass_a add flanger feedback=95%", "outside");
    e.fails("fx bass_a add phaser stages=13", "outside");
    e.fails("fx bass_a add phaser stages=3.5", "whole number");
    e.fails("fx bass_a add pitch 25", "outside");
    e.fails("fx bass_a add pitch formant=-13", "outside");
    e.fails("fx bass_a add pitch formant_base=2kHz", "outside");
    e.fails("fx bass_a add pitch formant_comp=maybe", "use one of off, on");
    e.fails("fx bass_a add limiter 3dB", "extra value");
    // bypass, move and undo work as for any effect
    e.run("fx bass_a bypass 4");
    assert!(e.song().track("bass_a").unwrap().fx[3].ends_with(" bypass"));
    e.run("undo");
    assert!(!e.song().track("bass_a").unwrap().fx[3].ends_with(" bypass"));
    // automation: the marked values only
    e.run("automate bass_a semitones 1:0 5:-12 fx=4");
    e.run("automate bass_a gain 1:0 5:6 fx=1");
    e.fails("automate bass_a ceiling 1:-1 5:-3 fx=1", "can't be automated");
    e.fails("automate bass_a semitones 1:0 5:30 fx=4", "outside");
    // the list shows them
    let out = e.run("fx list");
    let all = out.join("\n");
    for name in ["limiter: gain", "flanger: rate", "phaser: rate", "pitch: semitones -24..24 (0)"] {
        assert!(all.contains(name), "{name} missing from fx list:\n{all}");
    }
    assert!(all.contains("formant_comp off|on (off)") && all.contains("formant_base 0Hz..1kHz (150Hz)"), "{all}");
}

#[test]
fn fx_and_automate() {
    let mut e = T::new("fx").basic(8);
    e.run("fx bass_a add eq lowcut 120Hz");
    e.run("fx bass_a add filter lp 3kHz res=0.3");
    e.run("fx bass_a ott 35%");
    e.run("fx bass_a add sat 6dB at=1");
    assert_eq!(e.song().track("bass_a").unwrap().fx, v(&["sat 6dB", "eq lowcut 120Hz", "filter lp 3kHz res=0.3", "ott 35%"]));
    e.run("fx bass_a set ott 50%");
    e.run("fx bass_a set filter res=0.2");
    let ch = e.song().track("bass_a").unwrap().fx.clone();
    assert!(ch[3] == "ott 50%" && ch[2] == "filter lp 3kHz res=0.2", "{ch:?}");
    e.run("fx bass_a set 1 clip 3dB");
    assert_eq!(e.song().track("bass_a").unwrap().fx[0], "clip 3dB");
    e.fails("fx bass_a add eq bell 1kHz 20dB", "outside");
    e.fails("fx bass_a add wobble", "unknown effect");
    e.fails("fx bass_a set ott depth=300%", "outside");
    e.run("automate bass_a cutoff 1:250Hz 4.5:1.2kHz 5:3kHz");
    let fx_n = |e: &T, i: usize| match &e.song().automation[i].fx {
        Some(music_model::song::FxRef::N(n)) => Some(*n),
        None => None,
        o => panic!("{o:?}"),
    };
    let a = e.song().automation[0].clone();
    assert_eq!(fx_n(&e, 0), Some(3));
    assert_eq!(a.points.iter().map(|p| (p.bar.v, p.value.v)).collect::<Vec<_>>(), [(1.0, 250.0), (4.5, 1200.0), (5.0, 3000.0)]);
    e.run("fx bass_a add gain 0dB at=1");
    assert_eq!(fx_n(&e, 0), Some(4));
    e.run("fx bass_a remove 1");
    assert_eq!(fx_n(&e, 0), Some(3));
    e.run("automate pad volume 1:0 4.9:0 5:-10dB");
    assert_eq!(e.song().automation[1].param, "volume_db");
    e.fails("automate bass_a ratio 1:2", "no effect on bass_a has 'ratio'");
    e.fails("automate bass_a cutoff 1:30kHz", "outside");
    e.run("fx bass_a add filter hp 40Hz");
    e.fails("automate bass_a cutoff 1:300Hz", "add fx=");
    e.run("automate bass_a cutoff 1:300Hz fx=5");
    e.run("automate bass_a cutoff off fx=5");
    e.run("fx bass_a remove 5");
    e.run("fx bass_a remove filter");
    assert!(e.song().automation.iter().all(|x| x.fx.is_none()), "removing an effect drops its automation");
    assert!(e.run("fx list").join("\n").contains("eq:"));
}

#[test]
fn automate_curves_and_holds() {
    use music_model::song::{Bend, Num};
    let mut e = T::new("automate_curves").basic(16);
    let out = e.run("automate pad volume 1:0~0.5 5:-10dB~hold 9:-20 13:0~0");
    assert_eq!(out, v(&["automated pad volume_db: 1:0~0.5, 5:-10~hold, 9:-20, 13:0"]));
    let a = e.song().automation[0].clone();
    assert_eq!(a.points.iter().map(|p| p.bend).collect::<Vec<_>>(), [Bend::Curve(music_model::song::Num::f(0.5)), Bend::Hold, Bend::Line, Bend::Line]);
    // a straight line (no ~, or ~0) is written as a plain [bar, value]
    assert!(e.text().unwrap().contains("points = [[1.0, 0.0, 0.5], [5.0, -10.0, \"hold\"], [9.0, -20.0], [13.0, 0.0]]"), "{}", e.text().unwrap());
    e.run("fx pad add eq lowcut 120Hz");
    e.run("automate pad freq 1:200Hz~-1 9:2kHz");
    assert!(e.text().unwrap().contains("points = [[1.0, 200.0, -1.0], [9.0, 2000.0]]"));
    e.fails("automate pad volume 1:0~2 9:-10", "after ~ give a curve from -1 to 1, or hold");
    e.fails("automate pad volume 1:0~bend 9:-10", "after ~ give a curve from -1 to 1, or hold");
    // a plain lane writes exactly what it did before curves
    e.run("automate pad volume 1:0 9:-10");
    assert!(e.text().unwrap().contains("points = [[1.0, 0.0], [9.0, -10.0]]"));
    e.run("undo");
    assert!(e.text().unwrap().contains("[5.0, -10.0, \"hold\"]"), "undo brings the curves back");
}

/// `ungroup`: the tracks go to where the group fed, keep their places, the group goes with its
/// effects and lanes; a sidechain key stays; one undo step.
#[test]
fn ungroup_takes_tracks_out() {
    let mut e = T::new("ungroup").basic(8);
    e.run("group bus kick bass_a");
    e.run("group drums pad");
    e.run("track set drums group=bus");
    e.run("fx drums add filter lp 3kHz");
    e.run("automate drums volume 1:0 5:-6");
    let before = e.text().unwrap();
    let out = e.run("ungroup drums");
    assert_eq!(out, v(&["ungrouped drums: pad -> group bus"]));
    let s = e.song();
    assert!(!s.has_track("drums"));
    assert_eq!(s.track("pad").unwrap().group, "bus");
    assert!(s.automation.iter().all(|a| a.track != "drums"), "the group's lanes go");
    let names: Vec<&str> = s.tracks.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["kick", "bass_a", "pad", "bus"]);
    let out = e.run("ungroup bus");
    assert_eq!(out, v(&["ungrouped bus: kick, bass_a, pad -> master"]));
    assert!(e.song().tracks.iter().all(|t| t.group.is_empty()));
    e.run("undo");
    e.run("undo");
    assert_eq!(e.text().unwrap(), before, "each ungroup is one undo step");
    // errors leave the song as it was
    e.fails("ungroup pad", "'pad' is a track track, not a group");
    e.fails("ungroup nosuch", "no track 'nosuch'");
    e.fails("ungroup", "ungroup <group>");
    e.run("sidechain kick from drums");
    e.fails("ungroup drums", "used by kick");
    e.run("group empty");
    assert_eq!(e.run("ungroup empty"), v(&["removed group empty"]));
}

#[test]
fn a_send_level_has_its_own_lane() {
    let mut e = T::new("automate_send").basic(8);
    e.run("return verb reverb size=60% wet=100%");
    e.fails("automate pad send verb 1:-30 5:-6", "pad has no send to verb; add one first: send pad verb -12dB");
    e.run("send pad verb -12");
    let out = e.run("automate pad send verb 1:-30dB 4.9:-30~hold 5:-6");
    assert_eq!(out, v(&["automated pad send:verb: 1:-30, 4.9:-30~hold, 5:-6"]));
    let text = e.text().unwrap();
    assert!(text.contains("[[automation]]\ntrack = \"pad\"\nparam = \"send:verb\"\npoints = "), "{text}");
    assert_eq!(e.song().dumps(), text);
    // the written form works too, and an LFO centres on the send's level
    let out = e.run("automate pad send:verb lfo sine 1 depth=6dB");
    assert_eq!(out, v(&["automated pad send:verb: lfo sine 1 depth=6 center=-12"]));
    e.fails("automate pad send verb 1:10", "outside -120 .. 6");
    e.fails("automate pad send verb 1:-6 fx=1", "a send's level is the track's: leave out fx=");
    // an automation clip on the send
    e.run("automate clip new pad send:verb 5 9 5:-20 9:-6");
    // renaming the return renames the lanes
    e.run("track rename verb room");
    let s = e.song();
    assert_eq!(s.automation[0].param, "send:room");
    assert_eq!(s.automation_clips[0].param, "send:room");
    // the send going removes its lane and its clips
    e.run("send pad room off");
    let s = e.song();
    assert!(s.automation.is_empty() && s.automation_clips.is_empty(), "{:?}", s.automation);
    assert!(e.run("help automate").join("\n").contains("send <return>"));
}

#[test]
fn automate_lfo_lanes() {
    let mut e = T::new("automate_lfo").basic(8);
    e.run("fx bass_a add filter lp 3kHz");
    let out = e.run("automate bass_a cutoff lfo sine 1/4 depth=50% center=1kHz");
    assert_eq!(out, v(&["automated bass_a cutoff (effect 1: filter): lfo sine 1/4 depth=500Hz center=1kHz"]));
    let text = e.text().unwrap();
    assert!(text.contains("[[automation]]\ntrack = \"bass_a\"\nparam = \"cutoff\"\nfx = 1\nlfo = { shape = \"sine\", rate = \"1/4\", depth = 500.0, center = 1000.0 }\n"), "{text}");
    assert!(!text.contains("points = "), "an LFO lane has no points");
    // read and written back unchanged
    let s = e.song();
    assert_eq!(s.dumps(), text);
    let a = &s.automation[0];
    assert!(a.points.is_empty() && a.lfo.is_some());
    // volume: center defaults to the fader, n% of a dB center, phase and Hz
    e.run("track set pad vol=-6");
    let out = e.run("automate pad volume lfo triangle 2 depth=3dB phase=90");
    assert_eq!(out, v(&["automated pad volume_db: lfo triangle 2 depth=3 center=-6 phase=90"]));
    e.run("automate kick pan lfo square 0.5hz depth=0.5");
    assert!(e.text().unwrap().contains("lfo = { shape = \"square\", hz = 0.5, depth = 0.5, center = 0.0 }"));
    e.run("automate kick volume lfo random 1/8 depth=6 center=-10 seed=7");
    assert!(e.text().unwrap().contains("lfo = { shape = \"random\", rate = \"1/8\", depth = 6.0, center = -10.0, seed = 7 }"));
    // errors leave the song as it was
    e.fails("automate pad volume lfo wobble 1/4 depth=3", "shape 'wobble': use sine, triangle, saw, square, random, smooth");
    e.fails("automate pad volume lfo sine 1/5 depth=3", "rate '1/5': use 1/16");
    e.fails("automate pad volume lfo sine 40Hz depth=3", "a speed from 0.01Hz to 20Hz");
    e.fails("automate pad volume lfo sine 1/4", "give depth=");
    e.fails("automate pad volume lfo sine 1/4 depth=10 center=6", "value: 16.0 is outside -120 .. 12");
    e.fails("automate bass_a cutoff lfo sine 1/4 depth=5kHz center=1kHz", "outside");
    e.fails("automate pad volume lfo sine 1/4 depth=3 phase=400", "outside");
    // points replace an LFO lane and an LFO replaces points; undo is one step back
    e.run("automate pad volume 1:0 9:-10");
    assert!(e.text().unwrap().contains("points = [[1.0, 0.0], [9.0, -10.0]]"));
    e.run("undo");
    assert!(e.text().unwrap().contains("lfo = { shape = \"triangle\", rate = \"2\", depth = 3.0, center = -6.0, phase = 90.0 }"));
    e.run("automate pad volume off");
    assert!(!e.text().unwrap().contains("shape = \"triangle\""));
    assert!(e.run("help automate").join("\n").contains("lfo <shape> <rate>"));
}

#[test]
fn lfo_values_and_points() {
    use music_model::song::{Bend, Lfo, Num};
    let l = |shape: &str, rate: Option<&str>, hz: Option<f64>, phase: f64| Lfo {
        shape: shape.into(),
        rate: rate.map(|r| r.to_string()),
        hz: hz.map(Num::f),
        depth: Num::f(6.0),
        center: Num::f(-6.0),
        phase: if phase == 0.0 { None } else { Some(Num::f(phase)) },
        seed: None,
    };
    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let bar_s = 2.0; // 120 bpm, 4/4
    // sine at a quarter bar: 0 at bar 1, the top a sixteenth of a bar in, back at the quarter
    let s = l("sine", Some("1/4"), None, 0.0);
    assert!(near(s.value_at(1.0, bar_s), -6.0));
    assert!(near(s.value_at(1.0625, bar_s), 0.0));
    assert!(near(s.value_at(1.1875, bar_s), -12.0));
    assert!(near(s.value_at(1.25, bar_s), -6.0));
    // phase 90: starts at the top
    let s90 = l("sine", Some("1/4"), None, 90.0);
    assert!(near(s90.value_at(1.0, bar_s), 0.0));
    assert!(near(s90.value_at(1.0625, bar_s), -6.0));
    // Hz follows the tempo: 0.5 Hz at 2 s a bar is one cycle a bar; at 4 s a bar, half a cycle
    let h = l("saw", None, Some(0.5), 0.0);
    assert!(near(h.cycle_bars(2.0), 1.0) && near(h.cycle_bars(4.0), 0.5));
    assert!(near(h.value_at(1.5, 2.0), -6.0) && near(h.value_at(1.5, 4.0), -12.0));
    // depth scales the swing
    let mut d = l("square", Some("1"), None, 0.0);
    d.depth = Num::f(2.0);
    assert!(near(d.value_at(1.2, bar_s), -4.0) && near(d.value_at(1.7, bar_s), -8.0));
    // triangle corners, saw jump, held square: the points carry them exactly
    let t = l("triangle", Some("1"), None, 0.0).points(2, bar_s);
    let tv: Vec<(f64, f64)> = t.iter().map(|p| (p.bar.v, p.value.v)).collect();
    assert_eq!(&tv[..4], &[(1.0, -6.0), (1.25, 0.0), (1.75, -12.0), (2.0, -6.0)]);
    let w = l("saw", Some("1"), None, 0.0).points(1, bar_s);
    let wv: Vec<(f64, f64)> = w.iter().map(|p| (p.bar.v, p.value.v)).collect();
    assert_eq!(wv, [(1.0, -12.0), (2.0, 0.0), (2.0, -12.0), (3.0, 0.0), (3.0, -12.0)]);
    let q = l("square", Some("1/2"), None, 0.0).points(1, bar_s);
    assert!(q.iter().all(|p| p.bend == Bend::Hold));
    // sine: 32 pieces a cycle, each point on the wave
    let sp = s.points(4, bar_s);
    assert_eq!(sp.len(), 17 * 32 + 1);
    for p in &sp {
        assert!(near(p.value.v, s.value_at(p.bar.v, bar_s)), "{p:?}");
    }
    // random: the same seed gives the same values, held for a cycle; another seed others
    let mut r = l("random", Some("1/4"), None, 0.0);
    let a: Vec<f64> = r.points(2, bar_s).iter().map(|p| p.value.v).collect();
    assert_eq!(a, r.points(2, bar_s).iter().map(|p| p.value.v).collect::<Vec<_>>());
    assert!(a.iter().all(|v| (-12.0..=0.0).contains(v)));
    assert!(near(r.value_at(1.1, bar_s), a[0]) && near(r.value_at(1.3, bar_s), a[1]));
    r.seed = Some(Num::i(3));
    assert_ne!(a, r.points(2, bar_s).iter().map(|p| p.value.v).collect::<Vec<_>>());
    // smooth: the random values at each cycle start, half a cosine between them; one point a
    // cycle, each a smooth segment
    let m = l("smooth", Some("1/2"), None, 0.0);
    let mp = m.points(2, bar_s);
    assert_eq!(mp.len(), 6);
    assert!(mp.iter().all(|p| p.bend == Bend::Smooth));
    let rv: Vec<f64> = (0..6).map(|k| -6.0 + 6.0 * music_model::song::lfo_random(0, k)).collect();
    assert_eq!(mp.iter().map(|p| (p.bar.v, p.value.v)).collect::<Vec<_>>(), (0..6).map(|k| (1.0 + k as f64 * 0.5, rv[k])).collect::<Vec<_>>());
    assert!(near(m.value_at(1.0, bar_s), rv[0]) && near(m.value_at(1.25, bar_s), (rv[0] + rv[1]) / 2.0));
    let q1 = rv[0] + (rv[1] - rv[0]) * (0.5 - 0.5 * (std::f64::consts::PI * 0.25).cos());
    assert!(near(m.value_at(1.125, bar_s), q1));
    assert!(near(m.value_at(1.5, bar_s), rv[1]));
    // the numbers song.py's test checks too (test_daw.py test_lfo_lanes)
    assert_eq!(music_model::song::lfo_random(0, 0), 0.7666216164272852);
    assert_eq!(music_model::song::lfo_random(7, 3), 0.9780946116157556);
}

#[test]
fn fx_bypass_and_move() {
    let mut e = T::new("fxmove").basic(8);
    e.run("fx bass_a add eq lowcut 120Hz");
    e.run("fx bass_a add filter lp 3kHz res=0.3");
    e.run("fx bass_a add ott 35%");
    e.run("fx bass_a add sat 6dB");
    // bypass by number and by name; the other words of the effect stay
    let out = e.run("fx bass_a bypass 2");
    assert!(out[0].contains("2. filter lp 3kHz res=0.3 bypass"), "{out:?}");
    e.run("fx bass_a bypass ott");
    assert_eq!(e.song().track("bass_a").unwrap().fx, v(&["eq lowcut 120Hz", "filter lp 3kHz res=0.3 bypass", "ott 35% bypass", "sat 6dB"]));
    // a value change keeps the bypass; enable takes it off
    e.run("fx bass_a set ott 50%");
    assert_eq!(e.song().track("bass_a").unwrap().fx[2], "ott 50% bypass");
    e.run("fx bass_a enable 3");
    e.run("fx bass_a enable filter");
    assert_eq!(e.song().track("bass_a").unwrap().fx, v(&["eq lowcut 120Hz", "filter lp 3kHz res=0.3", "ott 50%", "sat 6dB"]));
    e.run("fx bass_a bypass 1");
    e.run("fx bass_a bypass 1");
    assert_eq!(e.song().track("bass_a").unwrap().fx[0], "eq lowcut 120Hz bypass");
    // bypass can be typed in an add too, and a bypassed effect is still a valid effect
    e.run("fx bass_a add width 1.4 bypass");
    assert_eq!(e.song().track("bass_a").unwrap().fx[4], "width 1.4 bypass");
    e.run("fx bass_a remove 5");
    e.fails("fx bass_a bypass 9", "the chain has 4");
    e.fails("fx bass_a bypass", "fx <track> bypass");
    e.fails("fx bass_a bypass reverb", "not in the chain");
    // undo steps back one change: the remove
    e.run("undo");
    assert_eq!(e.song().track("bass_a").unwrap().fx[4], "width 1.4 bypass");
    e.run("fx bass_a remove 5");
    assert_eq!(e.song().track("bass_a").unwrap().fx[0], "eq lowcut 120Hz bypass");
    // move: down, up, by name; the other effects keep their order
    e.run("fx bass_a move 1 to 3");
    assert_eq!(e.song().track("bass_a").unwrap().fx, v(&["filter lp 3kHz res=0.3", "ott 50%", "eq lowcut 120Hz bypass", "sat 6dB"]));
    e.run("fx bass_a move sat to 1");
    assert_eq!(e.song().track("bass_a").unwrap().fx, v(&["sat 6dB", "filter lp 3kHz res=0.3", "ott 50%", "eq lowcut 120Hz bypass"]));
    e.run("fx bass_a move 2 to 2");
    assert_eq!(e.song().track("bass_a").unwrap().fx[1], "filter lp 3kHz res=0.3");
    e.fails("fx bass_a move 1 to 7", "the chain has 4");
    e.fails("fx bass_a move 1 to ott", "fx <track> move");
    e.fails("fx bass_a move 1 2", "fx <track> move");
}

#[test]
fn fx_move_keeps_automation_on_its_effect() {
    let mut e = T::new("fxmoveauto").basic(8);
    e.run("fx bass_a add eq lowcut 120Hz");
    e.run("fx bass_a add filter lp 3kHz");
    e.run("fx bass_a add sat 6dB");
    e.run("automate bass_a cutoff 1:250Hz 4.5:1.2kHz 5:3kHz");
    let n = |e: &T| match &e.song().automation[0].fx {
        Some(music_model::song::FxRef::N(n)) => *n,
        o => panic!("{o:?}"),
    };
    assert_eq!(n(&e), 2);
    e.run("fx bass_a move sat to 1");
    assert_eq!(n(&e), 3, "the filter is third now");
    e.run("fx bass_a move 3 to 1");
    assert_eq!(n(&e), 1, "the filter moved itself");
    e.run("fx bass_a move 1 to 3");
    e.run("fx bass_a move 2 to 1");
    assert_eq!(n(&e), 3);
    let song = e.song();
    assert_eq!(song.track("bass_a").unwrap().fx[n(&e) as usize - 1], "filter lp 3kHz", "{:?}", song.track("bass_a").unwrap().fx);
}

#[test]
fn clips() {
    let mut e = T::new("clips").basic(8);
    e.run("clip kick 1-8 hit loop gain=-3");
    let c = e.song().clips[0].clone();
    assert!(c.r#loop && c.gain_db.v == -3.0 && c.bars == [1, 8]);
    e.run("clip bass_a 2:1.5 bass.1 beats=0.5");
    let c = e.song().clips[1].clone();
    assert_eq!((place(&c), c.sample.as_str()), (([2, 2], 1.5, Some(0.5)), "bass.1"));
    e.run("clip bass_a 3:4 bass.2 beats=2");
    assert_eq!(e.song().clips[2].bars, [3, 4]);
    e.run("clip pad 1-4 bass notes \"1 . . - | 3 . 5, .\" glide=60ms");
    let c = e.song().clips[3].clone();
    assert!(c.is_note() && c.glide_ms.v == 60.0 && c.notes.as_deref() == Some("1 . . - | 3 . 5, ."));
    e.run("clip pad 5-8 pad start=0.5");
    assert_eq!(e.song().clips[4].start.v, 0.5);
    e.fails("clip bass_a 1 bass.99", "slice 99");
    e.fails("clip bass_a 1-9 bass", "run past");
    e.fails("clip bass_a 1 nosuch", "no sample");
    e.fails("clip pad 1-2 bass notes \"1 2 3\" loop", "for audio clips");
    e.fails("clip bass_a 1 bass speed=2", "unknown clip option");
    let out = e.run("clip bass_a");
    assert!(out[0].contains("2 clips"), "{out:?}");
    e.run("clip remove bass_a 3-4");
    assert_eq!(e.song().clips_on("bass_a").len(), 1);
    // nothing plays there: a remove has nothing to do and says so
    assert_eq!(e.run("clip remove bass_a 6-8"), ["no clips on bass_a in bars 6-8: nothing to remove"]);
    e.fails("clip remove bass_a 6-8 bass.1", "no clips on bass_a start in bars 6-8 with bass.1");
}

#[test]
fn hz_lfo_keeps_its_speed_across_tempo_changes() {
    // 120 BPM, 60 BPM from bar 3 (4 s), 3/4 from bar 5 (12 s): a 1 Hz saw starts a cycle each
    // second wherever the bars fall; a synced rate stays in bars
    let mut e = T::new("lfo_tempo").basic(8);
    e.run("tempo 3 60");
    e.run("signature 5 3/4");
    let song = e.song();
    assert!((song.bar_time(5.0) - 12.0).abs() < 1e-9);
    let t = song.timing();
    let hz = music_model::song::Lfo {
        shape: "saw".into(),
        rate: None,
        hz: Some(music_model::song::Num::f(1.0)),
        depth: music_model::song::Num::f(1.0),
        center: music_model::song::Num::f(0.0),
        phase: None,
        seed: None,
    };
    let pts = hz.points_on(8, &t);
    let starts: Vec<f64> = pts.iter().filter(|p| (p.value.v + 1.0).abs() < 1e-9).map(|p| song.bar_time(p.bar.v)).collect();
    assert!(starts.len() >= 17, "{starts:?}");
    for (k, s) in starts.iter().enumerate() {
        assert!((s - k as f64).abs() < 1e-9, "cycle {k} starts at {s} s");
    }
    // halfway through a cycle at 4.5 s (bar 3 and an eighth of a 4 s bar) and 12.5 s (bar 5 plus
    // a sixth of a 3 s bar)
    assert!(hz.value_at_on(3.125, &t).abs() < 1e-9);
    assert!(hz.value_at_on(5.0 + 1.0 / 6.0, &t).abs() < 1e-9);
    // a song without tempo changes makes the points it made before
    let steady = T::new("lfo_steady").basic(8).song();
    assert_eq!(hz.points_on(8, &steady.timing()), hz.points(8, steady.bar_s()));
    // a synced rate is in bars on any song
    let bars = music_model::song::Lfo { rate: Some("1".into()), hz: None, ..hz.clone() };
    assert_eq!(bars.points_on(8, &t), bars.points(8, 2.0));
}

#[test]
fn tempo_ramps() {
    let mut e = T::new("ramp").basic(32);
    let plain = e.text().unwrap();
    // a step at bar 9, a ramp to 160 from bar 9 to bar 17
    e.run("tempo 9 100");
    assert_eq!(e.run("tempo 17 160 ramp"), v(&["tempo: bar 1 120 BPM, bar 9 100 BPM, bar 17 160 BPM (ramp from bar 9)"]));
    assert_eq!(e.run("tempo"), v(&["tempo: bar 1 120 BPM, bar 9 100 BPM, bar 17 160 BPM (ramp from bar 9)"]));
    let text = e.text().unwrap();
    assert!(text.contains("[[tempo]]\nbar = 17\nbpm = 160.0\nramp = true\n"), "{text}");
    assert_eq!(text.matches("ramp = ").count(), 1, "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // bar 17: 8 bars at 120 (16 s), then 100 -> 160 over 32 beats: 60 / k ln(1.6), k = 60 / 32
    let k: f64 = 60.0 / 32.0;
    let s = e.song();
    assert!((s.bar_time(17.0) - (16.0 + 60.0 / k * 1.6f64.ln())).abs() < 1e-9);
    assert!((s.timing().bpm_at_beat(s.timing().beat_at(13.0)) - 130.0).abs() < 1e-9);
    // checked on load
    let bad = Song::loads(&text.replace("ramp = true", "ramp = 1"), None).unwrap_err();
    assert!(bad.contains("tempo[1] ramp: must be true or false, not 1"), "{bad}");
    let bad = Song::loads(&text.replace("ramp = true", "ramp = \"yes\""), None).unwrap_err();
    assert!(bad.contains("tempo[1] ramp: must be true or false"), "{bad}");
    // move keeps the ramp; a plain tempo at the bar makes it a step
    e.run("tempo move 17 to 21");
    assert!(e.song().tempos.iter().any(|t| t.bar == 21 && t.ramp));
    assert_eq!(e.run("tempo 21 160"), v(&["tempo: bar 1 120 BPM, bar 9 100 BPM, bar 21 160 BPM"]));
    e.run("tempo 21 160 ramp");
    e.fails("tempo 21 160 fast", "use: tempo <bar> <bpm> [ramp]");
    // time insert outside a ramp moves it whole (inside it: time_with_ramps)
    e.run("time insert 25 bars=1");
    e.run("time insert 5 bars=1");
    assert!(e.song().tempos.iter().any(|t| t.bar == 22 && t.ramp), "{:?}", e.song().tempos);
    // the change list names a ramp
    let a = e.song();
    let mut b = a.clone();
    b.set_tempo(22, Some(music_model::song::Num::f(150.0)), true).unwrap();
    let texts: Vec<String> = music_model::changes::diff(Some(&a), Some(&b)).into_iter().map(|c| c.text).collect();
    assert_eq!(texts, v(&["tempo at bar 22 160 BPM ramp -> 150 BPM ramp"]));
    // off takes a ramp out: the song writes as it did with no changes
    let mut e = T::new("ramp_off").basic(32);
    let plain = e.text().unwrap();
    e.run("tempo 17 160 ramp");
    e.run("tempo 17 off");
    assert_eq!(e.text().unwrap(), plain);
    // an Hz LFO keeps its speed in seconds across a ramp
    let mut e = T::new("ramp_lfo").basic(8);
    e.run("tempo 5 180 ramp");
    let song = e.song();
    let t = song.timing();
    let hz = music_model::song::Lfo {
        shape: "saw".into(),
        rate: None,
        hz: Some(music_model::song::Num::f(1.0)),
        depth: music_model::song::Num::f(1.0),
        center: music_model::song::Num::f(0.0),
        phase: None,
        seed: None,
    };
    let starts: Vec<f64> = hz.points_on(8, &t).iter().filter(|p| (p.value.v + 1.0).abs() < 1e-9).map(|p| song.bar_time(p.bar.v)).collect();
    assert!(starts.len() >= 10, "{starts:?}");
    for (k, s) in starts.iter().enumerate() {
        assert!((s - k as f64).abs() < 1e-9, "cycle {k} starts at {s} s");
    }
    assert!(hz.value_at_on(t.time_bar(4.5), &t).abs() < 1e-9);
}

#[test]
fn tempo_and_signature_changes() {
    let mut e = T::new("tempo").basic(32);
    let plain = e.text().unwrap();
    assert!(!plain.contains("[[tempo]]") && !plain.contains("[[signature]]"));
    assert_eq!(e.run("tempo 17 150"), v(&["tempo: bar 1 120 BPM, bar 17 150 BPM"]));
    assert_eq!(e.run("tempo 9 90"), v(&["tempo: bar 1 120 BPM, bar 9 90 BPM, bar 17 150 BPM"]));
    let text = e.text().unwrap();
    assert!(text.contains("[[tempo]]\nbar = 9\nbpm = 90.0\n\n[[tempo]]\nbar = 17\nbpm = 150.0\n"), "{text}");
    // file round trip: read and write back byte for byte
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // bar 17 at 8 bars of 120 (16 s) + 8 bars of 90 (21.333 s)
    assert!((e.song().bar_time(17.0) - (16.0 + 32.0 * 60.0 / 90.0)).abs() < 1e-9);
    e.run("tempo move 9 to 13");
    assert_eq!(e.song().tempos.iter().map(|t| t.bar).collect::<Vec<_>>(), [13, 17]);
    e.run("tempo 13 off");
    assert_eq!(e.song().tempos.len(), 1);
    e.fails("tempo 1 130", "song bpm=");
    e.fails("tempo 40 130", "outside the song's bars");
    e.fails("tempo 5 500", "is outside 40 .. 300");
    e.fails("tempo 5 off", "no tempo change at bar 5");
    e.fails("tempo move 5 to 6", "no tempo change at bar 5");
    e.fails("tempo move 17 to 1", "song bpm=");
    // signatures
    assert_eq!(e.run("signature 9 7/8"), v(&["time signature: bar 1 4/4, bar 9 7/8"]));
    e.fails("signature 9 7/9", "is not a time signature");
    e.fails("signature 9 seven", "should be like 7/8");
    let sg = e.song();
    assert_eq!(sg.timing().bar_beats(9), 3.5);
    assert_eq!(sg.timing().beat_at(11.0), 32.0 + 7.0);
    e.run("signature 1 3/4");
    assert_eq!(e.run("signature"), v(&["time signature: bar 1 3/4, bar 9 7/8"]));
    let text = e.text().unwrap();
    assert!(text.contains("[[signature]]\nbar = 1\nnum = 3\nden = 4\n"), "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // one undo step each
    e.run("undo");
    assert_eq!(e.song().sigs.len(), 1);
    e.run("undo");
    assert!(e.song().sigs.is_empty());
    e.run("redo");
    // a bar-long clip under 7/8 runs to its bar's end; beats= clips find the bar they end in
    e.run("clip pad 9-10 pad");
    let s = e.song();
    let (t0, t1) = s.clip_span(&s.clips_on("pad")[0].1.clone());
    assert!((t0 - s.bar_time(9.0)).abs() < 1e-12 && (t1 - s.bar_time(11.0)).abs() < 1e-12);
    e.run("clip kick 9 hit beats=5");
    assert_eq!(place(&e.clips("kick")[0]), ([9, 10], 1.0, Some(5.0)));
    // a move by whole bars keeps bar-long clips bar long; a move by beats lands on the bar it reaches
    e.run("clip move pad 9 to 12");
    assert_eq!(place(&e.clips("pad")[0]), ([12, 13], 1.0, None));
    e.run("clip move kick 9 to 9:3.5");
    assert_eq!(place(&e.clips("kick")[0]), ([9, 11], 3.5, Some(5.0)));
    // the song can't lose the bars its changes are on
    e.fails("song bars=12", "outside the song's bars");
    // the change list names them
    let a = e.song();
    let mut b = a.clone();
    b.set_tempo(17, Some(music_model::song::Num::f(160.0)), false).unwrap();
    b.set_tempo(25, Some(music_model::song::Num::f(100.0)), false).unwrap();
    b.set_signature(9, None).unwrap();
    let texts: Vec<String> = music_model::changes::diff(Some(&a), Some(&b)).into_iter().map(|c| c.text).collect();
    assert_eq!(texts, v(&["tempo at bar 17 150 BPM -> 160 BPM", "tempo at bar 25 added: 100 BPM", "time signature at bar 9 removed (7/8)"]));
}

#[test]
fn song_markers() {
    let mut e = T::new("marker").basic(32);
    let plain = e.text().unwrap();
    assert!(!plain.contains("[[marker]]"));
    assert_eq!(e.run("marker"), v(&["markers: none"]));
    assert_eq!(e.run("marker 17 \"Build\""), v(&["markers: bar 17 \"Build\""]));
    assert_eq!(e.run("marker 9 Drop"), v(&["markers: bar 9 \"Drop\", bar 17 \"Build\""]));
    // naming a bar again renames it
    assert_eq!(e.run("marker 9 \"Big Drop\""), v(&["markers: bar 9 \"Big Drop\", bar 17 \"Build\""]));
    let text = e.text().unwrap();
    assert!(text.contains("[[marker]]
bar = 9
name = \"Big Drop\"

[[marker]]
bar = 17
name = \"Build\"
"), "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // markers change nothing in the timing
    assert!((e.song().bar_time(17.0) - 32.0).abs() < 1e-9);
    // move
    e.run("marker move 9 to 13");
    assert_eq!(e.song().markers.iter().map(|m| (m.bar, m.name.as_str())).collect::<Vec<_>>(), [(13, "Big Drop"), (17, "Build")]);
    e.fails("marker move 13 to 17", "bar 17 already has a marker");
    e.fails("marker move 5 to 6", "no marker at bar 5");
    e.fails("marker 5 off", "no marker at bar 5");
    e.fails("marker zero Drop", "is not a bar number");
    e.fails("marker 0 Drop", "is not a bar number");
    e.fails("marker 5", "use: marker");
    assert_eq!(e.song().markers.len(), 2);
    assert_eq!(e.run("marker 13 off"), v(&["markers: bar 17 \"Build\""]));
    // one undo step each
    e.run("undo");
    assert_eq!(e.song().markers.len(), 2);
    e.run("undo");
    assert_eq!(e.song().markers[0].bar, 9);
    e.run("redo");
    assert_eq!(e.song().markers[0].bar, 13);
    // the change list names them
    let a = e.song();
    let mut b = a.clone();
    b.set_marker(17, Some("Final".into())).unwrap();
    b.set_marker(25, Some("Out".into())).unwrap();
    b.set_marker(13, None).unwrap();
    let texts: Vec<String> = music_model::changes::diff(Some(&a), Some(&b)).into_iter().map(|c| c.text).collect();
    assert_eq!(texts, v(&["marker at bar 17 Build -> Final", "marker at bar 25 added: Out", "marker at bar 13 removed (Big Drop)"]));
}

/// A song for the `time` tests: clips across the edges of bars 9-12, a tempo change and a
/// signature inside and after them, markers, sections and a volume lane.
fn timed() -> T {
    let mut e = T::new("time").basic(32);
    for l in [
        "clip pad 5-12 pad",
        "clip pad 13-16 pad start=1",
        "clip bass_a 14:1 bass.1 beats=2",
        "clip kick 11-16 hit",
        "tempo 11 150",
        "tempo 17 100",
        "signature 15 7/8",
        "marker 10 Gone",
        "marker 20 Out",
        "section intro 1-8 drop 9-24 out 25-32",
        "automate pad volume 1:0 9:-10 13:-20 17:0",
    ] {
        e.run(l);
    }
    e
}

fn bars_of(e: &T, track: &str) -> Vec<([i64; 2], f64, Option<f64>, f64)> {
    e.clips(track).iter().map(|c| (c.bars, c.beat.v, c.beats.map(|b| b.v), py_round(c.start.v))).collect()
}

fn py_round(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}

fn lane(e: &T) -> Vec<(f64, f64)> {
    e.song().automation[0].points.iter().map(|p| (p.bar.v, p.value.v)).collect()
}

/// (bar, bpm, ramp) of each tempo change.
fn marks(e: &T) -> Vec<(i64, f64, bool)> {
    e.song().tempos.iter().map(|t| (t.bar, t.bpm.v, t.ramp)).collect()
}

/// The BPM at a bar position.
fn bpm_at(e: &T, bar: f64) -> f64 {
    let t = e.song().timing();
    t.bpm_at_beat(t.beat_at(bar))
}

#[test]
fn time_with_ramps() {
    // 120 to bar 9, 100 from bar 9, a ramp 100 -> 160 over bars 9-17, 140 from bar 25
    let mut e = T::new("time_ramp").basic(32);
    for l in ["clip kick 13-14 hit", "clip pad 21-22 pad", "automate pad volume 9:0 17:-12", "tempo 9 100", "tempo 17 160 ramp", "tempo 25 140"] {
        e.run(l);
    }
    let before = e.text().unwrap();
    let undo = |e: &mut T| {
        e.run("undo");
        assert_eq!(e.text().unwrap(), before);
    };
    // insert inside the ramp: it keeps 100 and 160 and runs over 12 bars; everything after moves
    e.run("time insert 13 bars=4");
    assert_eq!(marks(&e), [(9, 100.0, false), (21, 160.0, true), (29, 140.0, false)]);
    assert!((bpm_at(&e, 15.0) - 130.0).abs() < 1e-9);
    assert!((bpm_at(&e, 21.0) - 160.0).abs() < 1e-9);
    assert_eq!(e.clips("kick")[0].bars, [17, 18]);
    assert_eq!(e.clips("pad")[0].bars, [25, 26]);
    assert_eq!(lane(&e), [(9.0, 0.0), (13.0, -6.0), (17.0, -6.0), (21.0, -12.0)]);
    undo(&mut e);
    // insert before the ramp's end bar stretches it; before its first bar moves it whole
    e.run("time insert 17 bars=2");
    assert_eq!(marks(&e), [(9, 100.0, false), (19, 160.0, true), (27, 140.0, false)]);
    undo(&mut e);
    e.run("time insert 9 bars=2");
    assert_eq!(marks(&e), [(11, 100.0, false), (19, 160.0, true), (27, 140.0, false)]);
    undo(&mut e);
    // delete inside the ramp: it keeps 100 and 160 and runs over 4 bars
    e.run("time delete 11 to 15");
    assert_eq!(marks(&e), [(9, 100.0, false), (13, 160.0, true), (21, 140.0, false)]);
    assert!((bpm_at(&e, 11.0) - 130.0).abs() < 1e-9);
    assert!(e.clips("kick").is_empty());
    assert_eq!(e.clips("pad")[0].bars, [17, 18]);
    undo(&mut e);
    // across its start: what is left starts at the cut, from 100
    e.run("time delete 5 to 11");
    assert_eq!(marks(&e), [(5, 100.0, false), (11, 160.0, true), (19, 140.0, false)]);
    undo(&mut e);
    // across its end: it ends at the cut and reaches 160; the bars after keep their tempo
    e.run("time delete 13 to 21");
    assert_eq!(marks(&e), [(9, 100.0, false), (13, 160.0, true), (17, 140.0, false)]);
    assert!((bpm_at(&e, 11.0) - 130.0).abs() < 1e-9);
    undo(&mut e);
    // ... and reaches the tempo after the cut when another change was in it
    e.run("time delete 13 to 27");
    assert_eq!(marks(&e), [(9, 100.0, false), (13, 140.0, true)]);
    undo(&mut e);
    // a cut that starts on the ramp's end bar or ends on it
    e.run("time delete 17 to 19");
    assert_eq!(marks(&e), [(9, 100.0, false), (17, 160.0, true), (23, 140.0, false)]);
    undo(&mut e);
    e.run("time delete 13 to 17");
    assert_eq!(marks(&e), [(9, 100.0, false), (13, 160.0, true), (21, 140.0, false)]);
    undo(&mut e);
    // the whole ramp: it goes; from the cut on the song plays at 160 as before
    e.run("time delete 9 to 17");
    assert_eq!(marks(&e), [(9, 160.0, false), (17, 140.0, false)]);
    undo(&mut e);
    e.run("time delete 7 to 21");
    assert_eq!(marks(&e), [(7, 160.0, false), (11, 140.0, false)]);
    undo(&mut e);
    // the change after a ramp that starts on bar b: it keeps its start bar at the cut
    e.run("tempo 29 120 ramp");
    e.run("time delete 21 to 25");
    assert_eq!(marks(&e), [(9, 100.0, false), (17, 160.0, true), (21, 140.0, false), (25, 120.0, true)]);
    e.run("undo");
    e.run("time delete 23 to 27");
    assert_eq!(marks(&e), [(9, 100.0, false), (17, 160.0, true), (23, 140.0, false), (25, 120.0, true)]);
    e.run("undo");
    e.run("tempo 29 off");
    assert_eq!(e.text().unwrap(), before);
    // a cut to the end of the song: a ramp cut at its end ends on the last bar
    e.run("time delete 13 to 33");
    assert_eq!(marks(&e), [(9, 100.0, false), (12, 160.0, true)]);
    assert_eq!(e.song().info.bars, 12);
    undo(&mut e);
    e.run("time delete 10 to 33");
    assert_eq!(marks(&e), [(9, 100.0, false)]);
    undo(&mut e);
    // a change in a cut to the end of the song goes with it (the song has no bar after)
    e.run("signature 30 3/4");
    e.run("time delete 26 to 33");
    assert_eq!(marks(&e), [(9, 100.0, false), (17, 160.0, true), (25, 140.0, false)]);
    assert!(e.song().sigs.is_empty());
    e.run("undo");
    e.run("signature 30 off");
    assert_eq!(e.text().unwrap(), before);

    // a ramp from bar 1
    let mut e = T::new("time_ramp1").basic(16);
    e.run("tempo 9 160 ramp");
    let before = e.text().unwrap();
    let undo = |e: &mut T| {
        e.run("undo");
        assert_eq!(e.text().unwrap(), before);
    };
    // bars put in before bar 1 play at the song BPM; the ramp keeps its bars
    e.run("time insert 1 bars=2");
    assert_eq!(marks(&e), [(3, 120.0, false), (11, 160.0, true)]);
    assert!((bpm_at(&e, 7.0) - 140.0).abs() < 1e-9);
    undo(&mut e);
    e.run("time insert 5 bars=2");
    assert_eq!(marks(&e), [(11, 160.0, true)]);
    undo(&mut e);
    e.run("time delete 1 to 3");
    assert_eq!(marks(&e), [(7, 160.0, true)]);
    assert_eq!(e.song().info.bpm.unwrap().v, 120.0);
    undo(&mut e);
    e.run("time delete 1 to 11");
    assert_eq!(marks(&e), []);
    assert_eq!(e.song().info.bpm.unwrap().v, 160.0);
    undo(&mut e);
}

#[test]
fn time_delete_pulls_everything_left() {
    let mut e = timed();
    let before = e.text().unwrap();
    let out = e.run("time delete 9 to 13");
    assert_eq!(out, v(&["deleted bars 9-12 (4 bars, 2 clips); the song has 28 bars"]));
    let s = e.song();
    assert_eq!(s.info.bars, 28);
    // the pad clip across bar 9 is cut there; the kick across bar 13 keeps its second half at bar 9
    assert_eq!(bars_of(&e, "pad"), [([5, 8], 1.0, None, 0.0), ([9, 12], 1.0, None, 1.0)]);
    assert_eq!(bars_of(&e, "bass_a"), [([10, 10], 1.0, Some(2.0), 0.0)]);
    // kick 11-16 at 150 BPM from bar 11: the part from bar 13 starts 8 beats (3.2 s) into the hit
    assert_eq!(bars_of(&e, "kick"), [([9, 12], 1.0, None, 3.2)]);
    // bar 13's tempo (150) now starts at bar 9; the later tempo change and the signature move left
    assert_eq!(s.tempos.iter().map(|t| (t.bar, t.bpm.v)).collect::<Vec<_>>(), [(9, 150.0), (13, 100.0)]);
    assert_eq!(s.sigs.iter().map(|t| (t.bar, t.num, t.den)).collect::<Vec<_>>(), [(11, 7, 8)]);
    assert_eq!(s.markers.iter().map(|m| (m.bar, m.name.as_str())).collect::<Vec<_>>(), [(16, "Out")]);
    assert_eq!(s.info.sections.iter().map(|x| (x.name.as_str(), x.bars)).collect::<Vec<_>>(), [("intro", [1, 8]), ("drop", [9, 20]), ("out", [21, 28])]);
    // the lane ends at -10 at bar 9, then goes on from bar 13's -20
    assert_eq!(lane(&e), [(1.0, 0.0), (9.0, -10.0), (9.0, -20.0), (13.0, 0.0)]);
    // the time after the cut plays as before: old bars 13-16 (two 4/4 and two 7/8 bars at 150) are new bars 9-12
    let t = s.timing();
    assert!((t.bar_time(13.0) - t.bar_time(9.0) - (4.0 + 4.0 + 3.5 + 3.5) * 0.4).abs() < 1e-9);
    // one undo step
    e.run("undo");
    assert_eq!(e.text().unwrap(), before);
    // from bar 1: the song BPM becomes bar b's tempo
    e.run("time delete 1 to 13");
    let s = e.song();
    assert_eq!(s.info.bpm.unwrap().v, 150.0);
    assert_eq!(s.tempos.iter().map(|t| (t.bar, t.bpm.v)).collect::<Vec<_>>(), [(5, 100.0)]);
    assert_eq!(s.sigs.iter().map(|t| (t.bar, t.num, t.den)).collect::<Vec<_>>(), [(3, 7, 8)]);
    e.run("undo");
    e.fails("time delete 9 to 9", "is not after bar 9");
    e.fails("time delete 1 to 33", "the whole song");
    e.fails("time delete 9 to 40", "ends at bar 33 at the latest");
    e.fails("time delete 9", "use: time delete");
    e.fails("time stretch 9 to 13", "no 'stretch'");
}

#[test]
fn time_insert_pushes_everything_right() {
    let mut e = timed();
    let before = e.text().unwrap();
    assert_eq!(e.run("time insert 9 bars=4"), v(&["put 4 empty bars in at bar 9; the song has 36 bars"]));
    let s = e.song();
    assert_eq!(bars_of(&e, "pad"), [([5, 8], 1.0, None, 0.0), ([13, 16], 1.0, None, 8.0), ([17, 20], 1.0, None, 1.0)]);
    assert_eq!(bars_of(&e, "bass_a"), [([18, 18], 1.0, Some(2.0), 0.0)]);
    assert_eq!(bars_of(&e, "kick"), [([15, 20], 1.0, None, 0.0)]);
    assert_eq!(s.tempos.iter().map(|t| (t.bar, t.bpm.v)).collect::<Vec<_>>(), [(15, 150.0), (21, 100.0)]);
    assert_eq!(s.sigs.iter().map(|t| (t.bar, t.num, t.den)).collect::<Vec<_>>(), [(19, 7, 8)]);
    assert_eq!(s.markers.iter().map(|m| (m.bar, m.name.as_str())).collect::<Vec<_>>(), [(14, "Gone"), (24, "Out")]);
    assert_eq!(s.info.sections.iter().map(|x| (x.name.as_str(), x.bars)).collect::<Vec<_>>(), [("intro", [1, 8]), ("drop", [13, 28]), ("out", [29, 36])]);
    // the lane holds its bar-9 value through the new bars
    assert_eq!(lane(&e), [(1.0, 0.0), (9.0, -10.0), (13.0, -10.0), (17.0, -20.0), (21.0, 0.0)]);
    e.run("undo");
    assert_eq!(e.text().unwrap(), before);
    // inside a lane segment: the new bars hold the value there
    e.run("time insert 11 bars=2");
    assert_eq!(lane(&e), [(1.0, 0.0), (9.0, -10.0), (11.0, -15.0), (13.0, -15.0), (15.0, -20.0), (19.0, 0.0)]);
    e.run("undo");
    e.fails("time insert 9", "bars=<n>");
    e.fails("time insert 9 bars=0", "not a whole number");
    e.fails("time insert 40 bars=2", "at bar 33 at the latest");
}

/// A lane's value at a bar, with the engine's shapes (a curve of tension t is x^(8^t)).
fn lane_value(e: &T, bar: f64) -> f64 {
    use music_model::song::Bend;
    let pts = e.song().automation[0].points.clone();
    let i = pts.partition_point(|p| p.bar.v <= bar);
    if i == 0 {
        return pts[0].value.v;
    }
    if i == pts.len() {
        return pts[i - 1].value.v;
    }
    let (a, b) = (&pts[i - 1], &pts[i]);
    let x = (bar - a.bar.v) / (b.bar.v - a.bar.v);
    let k = match a.bend {
        Bend::Line => x,
        Bend::Hold => 0.0,
        Bend::Curve(t) => x.powf(8f64.powf(t.v)),
        Bend::Smooth => unreachable!(),
    };
    a.value.v + (b.value.v - a.value.v) * k
}

fn lane_bends(e: &T) -> Vec<String> {
    e.song().automation[0].points.iter().map(|p| format!("{:?}", p.bend)).collect()
}

#[test]
fn time_delete_and_insert_refit_a_curved_lane() {
    for tension in ["0.6", "-0.5"] {
        // one curved segment from bar 1 to bar 17
        let mut e = T::new("time_curve").basic(16);
        e.run(&format!("automate pad volume 1:0~{tension} 17:-20"));
        let original = |bar: f64| {
            let x = (bar - 1.0) / 16.0;
            -20.0 * x.powf(8f64.powf(tension.parse::<f64>().unwrap()))
        };
        // take out bars 5-8 (inside the segment): the part before the cut is the same curve
        // cut short; the part after it is a refitted curve over the bars left
        e.run("time delete 5 to 9");
        assert_eq!(e.song().automation[0].points.len(), 4);
        for bar in [1.0, 2.0, 3.0, 4.0, 4.99] {
            assert!((lane_value(&e, bar) - original(bar)).abs() < 1e-3, "tension {tension} before the cut, bar {bar}");
        }
        let mut worst: f64 = 0.0;
        for k in 0..=16 {
            let bar = 5.0 + k as f64 / 2.0;
            worst = worst.max((lane_value(&e, bar) - original(bar + 4.0)).abs());
        }
        assert!((lane_value(&e, 9.0) - original(13.0)).abs() < 1e-3, "tension {tension}: the middle of the rest");
        assert!(worst < 0.8, "tension {tension}: the rest keeps its shape (off by {worst} dB at most)");
        assert!(lane_bends(&e)[2].starts_with("Curve"), "the rest is still a curve");
        e.run("undo");
        // put four bars in at bar 9: the curve before bar 9 is whole, the rest is refitted, and the
        // lane holds its value through the new bars
        e.run("time insert 9 bars=4");
        for bar in [3.0, 6.0, 9.0] {
            assert!((lane_value(&e, bar) - original(bar)).abs() < 1e-3, "tension {tension} before the insert, bar {bar}");
        }
        assert!((lane_value(&e, 11.0) - original(9.0)).abs() < 1e-3);
        assert!((lane_value(&e, 21.0) - original(17.0)).abs() < 1e-3);
        let mut worst: f64 = 0.0;
        for k in 0..=16 {
            let bar = 13.0 + k as f64 / 2.0;
            worst = worst.max((lane_value(&e, bar) - original(bar - 4.0)).abs());
        }
        assert!(worst < 0.8, "tension {tension}: the rest after the insert keeps its shape (off by {worst} dB at most)");
    }
    // lines and holds are not changed, and a curve past the cut keeps its tension
    let mut e = T::new("time_curve_kept").basic(16);
    e.run("automate pad volume 1:0 5:-10~hold 9:-20~0.3 17:0");
    e.run("time delete 3 to 4");
    assert_eq!(lane_bends(&e), ["Line", "Line", "Line", "Hold", "Curve(Num { v: 0.3, int: false })", "Line"]);
    e.run("undo");
    // a cut inside the curve: the point before it stays, the rest is a refitted curve
    e.run("time delete 9 to 13");
    assert_eq!(lane(&e)[2], (9.0, -20.0));
    assert!(lane_bends(&e)[3].starts_with("Curve"), "{:?}", lane_bends(&e));
    assert_ne!(lane_bends(&e)[3], "Curve(Num { v: 0.3, int: false })");
}

#[test]
fn time_split_clear_and_clips() {
    let mut e = timed();
    assert_eq!(e.run("time split 9 to 13"), v(&["split 2 clips at bars 9 and 13"]));
    assert_eq!(bars_of(&e, "pad").len(), 3);
    e.run("undo");
    let before = e.text().unwrap();
    // clips: the range's clips cut at its edges, as JSON; the song stays as it is
    let out = e.run("time clips 11 to 15");
    assert_eq!(e.text().unwrap(), before);
    let j: serde_json::Value = serde_json::from_str(&out[0]).unwrap();
    // bars 11-12 at 150 then 13-14 at 150: 16 beats
    assert_eq!(j["len"], 16.0);
    let list = j["clips"].as_array().unwrap();
    let got: Vec<(String, f64, f64, f64)> =
        list.iter().map(|c| (c["clip"]["track"].as_str().unwrap().to_string(), c["at"].as_f64().unwrap(), c["beats"].as_f64().unwrap(), c["clip"]["start"].as_f64().unwrap())).collect();
    assert_eq!(
        got,
        [("pad".to_string(), 0.0, 8.0, 12.0), ("pad".to_string(), 8.0, 8.0, 1.0), ("bass_a".to_string(), 12.0, 2.0, 0.0), ("kick".to_string(), 0.0, 16.0, 0.0)]
    );
    // clear: the clips go, the bars stay
    assert_eq!(e.run("time clear 9 to 13"), v(&["took 2 clips out of bars 9-12"]));
    assert_eq!(e.song().info.bars, 32);
    assert_eq!(bars_of(&e, "pad"), [([5, 8], 1.0, None, 0.0), ([13, 16], 1.0, None, 1.0)]);
    assert_eq!(bars_of(&e, "kick"), [([13, 16], 1.0, None, 3.2)]);
    e.run("undo");
    assert_eq!(e.text().unwrap(), before);
}

#[test]
fn loop_song_keeps_only_what_the_bars_play() {
    let mut e = timed();
    let before = e.text().unwrap();
    let cut = music_model::commands::loop_song(&mut e.s, 9, 12).unwrap();
    assert_eq!(e.text().unwrap(), before, "the song stays as it is");
    // the same clips as clearing everything outside bars 9-12
    e.run("time clear 1 to 9");
    e.run("time clear 13 to 33");
    let want = e.song();
    assert!(!want.clips.is_empty());
    assert_eq!(format!("{:?}", cut.clips), format!("{:?}", want.clips));
    assert_eq!(cut.info.bars, want.info.bars);
    assert!(music_model::commands::loop_song(&mut e.s, 30, 40).is_err());
}

#[test]
fn export_loop_options() {
    let mut e = T::new("export_loop").basic(4);
    e.fails("export wav loop=0", "loop= is the seconds of tail");
    e.fails("export wav loop=61", "at most 60");
    e.fails("export wav loop=x", "loop= is the seconds of tail");
    // good options get as far as the missing audio engine
    for ok in ["export wav 1-2 loop", "export wav loop=4", "export ogg loop=12.5s stems=outputs"] {
        e.fails(ok, "no audio engine");
    }
}

#[test]
fn pattern() {
    let mut e = T::new("pattern").basic(8);
    let out = e.run("pattern bass_a 1-4 bass \"0 1 - 2 . - 8 - | 0 1 - - 12 . - 3\" loop");
    let cl = e.clips("bass_a");
    assert_eq!(cl.len(), 16);
    let first: Vec<_> = cl[..4].iter().map(|c| (place(c), c.sample.as_str(), c.r#loop)).collect();
    assert_eq!(
        first,
        [
            (([1, 1], 1.0, Some(0.5)), "bass.0", true),
            (([1, 1], 1.5, Some(0.5)), "bass.1", true),
            (([1, 1], 2.5, Some(1.0)), "bass.2", true),
            (([1, 1], 4.0, Some(0.5)), "bass.8", true)
        ]
    );
    assert_eq!((cl[6].bars, cl[6].beat.v, cl[6].sample.as_str()), ([2, 2], 3.0, "bass.12"));
    assert!(out[0].contains("4.0 per bar"), "{out:?}");
    e.run("pattern kick 1-8 hit \"x x x x\"");
    assert_eq!(e.clips("kick").len(), 32);
    e.run("pattern kick 1-8 hit \"x . . . . . . . | - - - - x . . .\"");
    let k = e.clips("kick");
    assert!(k.len() == 8 && k[0].beats.unwrap().v == 4.0 && place(&k[1]) == ([2, 2], 3.0, Some(2.0)), "{:?}", &k[..2]);
    e.run("pattern kick 1-8 hit \"x - - -\" add");
    assert_eq!(e.clips("kick").len(), 16);
    e.run("pattern pad 1-2 pad \"x . . . . -\" step=1/8");
    let p: Vec<_> = e.clips("pad").iter().map(|c| (c.bars[0], c.beat.v, c.beats.unwrap().v)).collect();
    assert_eq!(p, [(1, 1.0, 2.5), (1, 4.0, 2.5), (2, 3.0, 2.0)]);
    e.run("pattern bass_a 1-2 bass \"x . . . . . . . . . . .\" step=1/8");
    let h: Vec<Clip> = e.clips("bass_a").into_iter().filter(|c| c.bars[0] <= 2).collect();
    assert_eq!((h[0].bars, h[0].beats.unwrap().v, h[1].bars, h[1].beat.v, h[1].beats.unwrap().v), ([1, 2], 6.0, [2, 2], 3.0, 2.0));
    e.fails("pattern kick 1-8 hit \"x x x x x\"", "5 steps");
    e.fails("pattern bass_a 1-2 bass \"0 99 - -\"", "slice 99");
    e.fails("pattern kick 1-8 nosuch \"x x x x\"", "no sample");
}

#[test]
fn tracks_named_like_option_words_parse() {
    let mut e = T::new("option_words").basic(8);
    e.run("track add loop");
    e.run("track add mute");
    // the track's place takes the name, and the same word later is still the option
    e.run("pattern loop 1-2 hit \"x - - -\" loop");
    assert_eq!(e.clips("loop").len(), 2);
    assert!(e.clips("loop").iter().all(|c| c.r#loop));
    e.run("clip set loop 1 gain=-3 mute");
    let c = e.clips("loop");
    assert!(c[0].gain_db.v == -3.0 && c[0].mute, "{:?}", c[0]);
    e.run("clip move loop 2 to 4");
    assert_eq!(e.clips("loop").iter().map(|c| c.bars[0]).collect::<Vec<_>>(), [1, 4]);
    e.run("clip mute 1-2 hit");
    e.run("clip set mute 1 gain=-6");
    assert_eq!(e.clips("mute")[0].gain_db.v, -6.0);
    e.run("automate mute volume 1:0 5:-6");
    assert_eq!(e.song().automation[0].track, "mute");
    e.run("sidechain loop from kick depth=6dB");
    assert!(!e.song().track("loop").unwrap().sidechain.is_empty());
    e.run("sidechain loop off");
    assert!(e.song().track("loop").unwrap().sidechain.is_empty());
    e.run("pattern new beat");
    e.run("pattern row beat loop sample=hit \"x - - - - - - - - - - - - - - -\"");
    e.run("pattern row beat mute sample=hit \"- - - - x - - - - - - - - - - -\"");
    assert_eq!(e.song().patterns[0].rows.iter().map(|r| r.track.as_str()).collect::<Vec<_>>(), ["loop", "mute"]);
    e.run("pattern row beat loop remove");
    assert_eq!(e.song().patterns[0].rows.len(), 1);
}

#[test]
fn a_one_line_pattern_takes_the_marks_of_a_named_row() {
    let mut e = T::new("one_line_marks").basic(8);
    e.run("pattern kick 1 hit \"x@80 xp-40 x@64t7f800q4 x\" gain=-3");
    let k = e.clips("kick");
    let got: Vec<_> = k.iter().map(|c| (c.gain_db.v, c.pan.v, c.pitch.v, c.filter_hz.v, c.filter_q.v)).collect();
    let q = k[0].filter_q.v; // the default resonance, as a clip with no filter writes it
    let g80 = music_model::pattern::gain_of(80);
    let g64 = music_model::pattern::gain_of(64);
    assert_eq!(
        got,
        [
            (((-3.0 + g80) * 100.0).round() / 100.0, 0.0, 0.0, k[0].filter_hz.v, q),
            (-3.0, -0.4, 0.0, k[0].filter_hz.v, q),
            (((-3.0 + g64) * 100.0).round() / 100.0, 0.0, 7.0, 800.0, 4.0),
            (-3.0, 0.0, 0.0, k[0].filter_hz.v, q)
        ]
    );
    // the same marks as a named row's step at the same velocity: the same clip gain
    e.run("pattern new beat");
    e.run("pattern row beat kick sample=hit \"x@80 - - - - - - - - - - - - - - -\"");
    e.run("pattern place beat 5");
    let placed = e.clips("kick").into_iter().find(|c| c.bars[0] == 5).unwrap();
    assert_eq!(placed.gain_db.v, g80);
    // slices and other samples take them after an @
    e.run("pattern bass_a 1 bass \"0@100 1@50p30 - -\"");
    let b = e.clips("bass_a");
    let b1: Vec<_> = b.iter().filter(|c| c.bars[0] == 1).map(|c| (c.sample.as_str(), c.gain_db.v, c.pan.v)).collect();
    assert_eq!(b1, [("bass.0", music_model::pattern::gain_of(100), 0.0), ("bass.1", music_model::pattern::gain_of(50), 0.3)]);
    e.fails("pattern kick 1 hit \"x@200 - - -\"", "bad step 'x@200'");
    e.fails("pattern kick 1 hit \"xp-140 - - -\"", "pan is -100 to 100");
}

// ---------------------------------------------------------------- named patterns (the channel rack)
fn rack(name: &str) -> T {
    let mut e = T::new(name).basic(8);
    e.run("track add hat");
    e
}

const KICK16: &str = "x - - - x - - - x - - - x - - -";

#[test]
fn pattern_new_row_place() {
    let mut e = rack("pat_place");
    let out = e.run("pattern new beat");
    assert!(out[0].contains("1 bar, step 1/16, swing 50, 0 rows, 0 hits, not placed"), "{out:?}");
    e.run(&format!("pattern row beat kick sample=hit \"{KICK16}\""));
    e.run("pattern row beat hat sample=hit \"- - x@64 - - - x@64 - - - x@64 - - - x@64 -\"");
    let p = e.song().patterns[0].clone();
    assert_eq!(p.rows.len(), 2);
    assert_eq!(p.rows[0].steps, KICK16);
    assert_eq!(p.rows[1].steps, "- - x@64 - - - x@64 - - - x@64 - - - x@64 -");
    // placing makes one clip per hit
    let out = e.run("pattern place beat 3 times=2");
    assert!(out[0].contains("bar 3 2 times (to bar 4): 16 clips"), "{out:?}");
    let k = e.clips("kick");
    assert_eq!(k.len(), 8);
    assert_eq!((k[0].bars, k[0].beat.v, k[0].beats.unwrap().v, k[0].gain_db.v, k[0].sample.as_str()), ([3, 3], 1.0, 1.0, 0.0, "hit"));
    assert_eq!((k[4].bars, k[4].beat.v), ([4, 4], 1.0));
    let h = e.clips("hat");
    assert_eq!((h[0].bars, h[0].beat.v, h[0].beats.unwrap().v, h[0].gain_db.v), ([3, 3], 1.5, 1.0, -5.95));
    assert_eq!(e.song().patterns[0].placed, [3, 4]);
    // the song file reads back the same
    let text = e.text().unwrap();
    assert!(text.contains("[[patterns]]\nname = \"beat\"\nbars = 1\nstep = \"1/16\"\nplaced = [3, 4]\nrows = ["), "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // list
    let l = e.run("pattern");
    assert!(l[0].contains("pattern beat: 1 bar") && l[1].starts_with("  kick (hit): x - - -"), "{l:?}");
    e.fails("pattern place beat 4", "already placed at bar 4");
    e.fails("pattern place beat 9", "would run to bar 9");
}

#[test]
fn pattern_edits_follow_their_placements() {
    let mut e = rack("pat_follow");
    e.run("pattern new beat bars=2");
    e.run(&format!("pattern row beat kick sample=hit \"{KICK16} | - - - - - - - - - - - - - - - -\""));
    e.run("pattern place beat 1 times=2");
    assert_eq!(e.clips("kick").len(), 8);
    // a hand edit: a clip the user moved stays
    e.run("clip move kick 1:4 to 2:4");
    let mine = e.clips("kick").len();
    assert_eq!(mine, 8);
    e.run("pattern row beat hat sample=hit \"x - - - - - - - - - - - - - - - | - - - - - - - - - - - - - - - -\"");
    assert_eq!(e.clips("kick").len(), 9);
    // swing moves the odd steps' hits; the placed clips are made again
    e.run("pattern row beat hat sample=hit \"x x x x x x x x x x x x x x x x | - - - - - - - - - - - - - - - -\"");
    let before = e.clips("hat").len();
    assert_eq!(before, 32);
    let out = e.run("pattern set beat swing=66.7");
    assert!(out[0].contains("swing 66.7"), "{out:?}");
    let h = e.clips("hat");
    assert_eq!(h.len(), 32);
    // step 1 is 0.25 beat + (66.7-50)/100*2*0.25 = 0.0835 later
    assert!((h[1].beat.v - 1.3335).abs() < 1e-6, "{}", h[1].beat.v);
    assert!((h[0].beats.unwrap().v - 0.3335).abs() < 1e-6);
    // a shorter row: removing a row removes its clips
    e.run("pattern row beat hat remove");
    assert!(e.clips("hat").is_empty());
    // the moved kick stayed where the user put it; the rest were made again
    assert_eq!(e.clips("kick").len(), 9);
    // unplace and remove
    let out = e.run("pattern unplace beat 1");
    assert!(out[0].contains("clips removed"), "{out:?}");
    e.fails("pattern unplace beat 1", "not placed at bar 1");
    let out = e.run("pattern remove beat clips");
    assert!(out[0].contains("and"), "{out:?}");
    assert!(e.song().patterns.is_empty());
}

#[test]
fn pattern_length_and_step_changes() {
    let mut e = rack("pat_len");
    e.run("pattern new beat step=1/8");
    e.run("pattern row beat kick sample=hit \"x - x@50 - - - - -\"");
    e.run("pattern place beat 1");
    e.run("pattern set beat step=1/16 bars=2");
    let p = e.song().patterns[0].clone();
    assert_eq!((p.step.as_str(), p.bars), ("1/16", 2));
    assert_eq!(p.rows[0].steps, "x - - - x@50 - - - - - - - - - - - | - - - - - - - - - - - - - - - -");
    // two hits: the second is 2 beats long, up to the end of the longer pattern
    let k = e.clips("kick");
    assert_eq!((k.len(), k[0].beats.unwrap().v, k[1].beat.v, k[1].beats.unwrap().v, k[1].bars), (2, 1.0, 2.0, 7.0, [1, 2]));
    assert_eq!(p.placed, [1]);
    // hits off the grid are refused
    e.run(&format!("pattern row beat kick \"x x - - x - - - - - - - - - - - | {}\"", "- ".repeat(16).trim()));
    e.fails("pattern set beat step=1/8", "don't land on the 1/8 grid");
    e.fails("pattern set beat swing=95", "swing=");
    e.fails("pattern set beat bars=65", "bars=");
    // growing the pattern past the song is refused and leaves the file alone
    e.run("pattern set beat bars=8");
    e.fails("pattern set beat bars=9", "would end at bar 9");
}

#[test]
fn pattern_rename_clone_and_track_links() {
    let mut e = rack("pat_names");
    e.run("pattern new a");
    e.run(&format!("pattern row a kick sample=hit \"{KICK16}\""));
    e.run("pattern place a 1");
    e.run("pattern clone a b");
    let s = e.song();
    assert_eq!((s.patterns[1].name.as_str(), s.patterns[1].placed.len(), s.patterns[1].rows.len()), ("b", 0, 1));
    e.fails("pattern clone a b", "already exists");
    e.fails("pattern new bad!name", "letters, digits");
    e.fails("pattern rename a b", "already exists");
    e.run("pattern rename a verse");
    assert_eq!(e.song().patterns[0].name, "verse");
    // a track with a row can't go until the row does; a rename follows the row
    e.fails("track remove kick clips", "has a row in pattern verse, b");
    e.run("track rename kick bd");
    assert_eq!(e.song().patterns[1].rows[0].track, "bd");
    e.fails("sample remove hit", "");
    e.fails("pattern row verse nosuch sample=hit", "no track");
    e.fails("pattern row verse hat", "needs sample=");
    e.fails("pattern row verse bd \"x x\"", "2 steps");
    e.fails("pattern row verse bd \"x y - - - - - - - - - - - - - -\"", "bad step 'y'");
    e.fails("pattern place nosuch 1", "no pattern 'nosuch'; patterns: verse, b");
    // undo takes a whole gesture back
    e.run("pattern place b 3");
    assert!(!e.clips("bd").is_empty());
    e.run("undo");
    assert_eq!(e.song().patterns[1].placed.len(), 0);
}

#[test]
fn pattern_one_shot_form_still_works_next_to_named_patterns() {
    let mut e = rack("pat_both");
    e.run("pattern new beat");
    // a track named like a pattern word keeps the one-shot form
    e.run("track add set");
    e.run("pattern set 1-2 hit \"x x x x\"");
    assert_eq!(e.clips("set").len(), 8);
    e.run("pattern kick 1-2 hit \"x x x x\"");
    assert_eq!(e.clips("kick").len(), 8);
}

#[test]
fn pattern_changes_are_logged() {
    let mut e = rack("pat_log");
    e.run("pattern new beat");
    e.run(&format!("pattern row beat kick sample=hit \"{KICK16}\""));
    e.run("pattern set beat swing=60");
    e.run("pattern place beat 1");
    let log = ChangesLog::new(&e.dir.join("reports").join("t")).entries();
    let text: Vec<String> = log.iter().flat_map(|r| r.changed.iter().map(|c| c.text.clone())).collect();
    assert!(text.iter().any(|t| t == "pattern beat added"), "{text:?}");
    assert!(text.iter().any(|t| t == "pattern beat steps changed"), "{text:?}");
    assert!(text.iter().any(|t| t == "pattern beat swing 50 -> 60"), "{text:?}");
    assert!(text.iter().any(|t| t.starts_with("pattern beat placed bars nowhere -> 1")), "{text:?}");
}

#[test]
fn batch_stops_at_failing_line() {
    let mut e = T::new("batch");
    let h = e.files["hit"].clone();
    let text = [
        "new key=\"C minor\" bpm=120 bars=8".to_string(),
        format!("sample hit \"{h}\"   # the kick"),
        String::new(),
        "# a comment line".into(),
        "track add kick".into(),
        "clip kick 1-8 hit loop".into(),
        "fx kick add clip 99dB".into(),
        "track add never".into(),
    ]
    .join("\n");
    let (lines, ok) = run_batch(&mut e.s, &text);
    assert!(!ok);
    let joined = lines.join("\n");
    assert!(joined.contains("line 7 failed: fx kick add clip 99dB") && joined.contains("outside"), "{joined}");
    assert!(joined.contains("4 commands before line 7 are saved"), "{joined}");
    let sg = e.song();
    assert!(sg.has_track("kick") && sg.clips.len() == 1 && !sg.has_track("never") && sg.track("kick").unwrap().fx.is_empty());
    let (lines, ok) = run_batch(&mut e.s, "track add never\nshow");
    assert!(ok && e.song().has_track("never") && lines.last().unwrap() == "ok: 2 commands", "{lines:?}");
}

#[test]
fn undo_and_history() {
    let mut e = T::new("undo").basic(8);
    let n0 = e.s.history().len();
    e.run("track add extra");
    e.run("track set extra vol=-6");
    e.run("undo");
    assert_eq!(e.song().track("extra").unwrap().volume_db.v, 0.0);
    e.run("undo");
    assert!(!e.song().has_track("extra"));
    assert_eq!(e.s.history().len(), n0);
    e.run("undo 2");
    assert!(!e.song().has_track("pad") && !e.song().has_track("bass_a"));
    e.fails("undo 999", "outside 1 .. 500");
    let n = e.s.history().len() + 1;
    e.fails(&format!("undo {n}"), "can be undone");
    for i in 0..HISTORY_KEEP + 5 {
        e.run(&format!("song bars={}", 10 + i));
    }
    assert_eq!(e.s.history().len(), HISTORY_KEEP);
    let hd = e.s.history_dir();
    assert!(hd.parent().unwrap().file_name().unwrap() == ".history" && hd.parent().unwrap().parent().unwrap() == e.dir);
    e.run("show");
    assert_eq!(e.s.history().len(), HISTORY_KEEP);
    let mut e2 = T::new("undo_new");
    e2.run("new key=\"C minor\"");
    e2.run("undo");
    assert!(!e2.path.exists(), "undo of new removes the file");
}

#[test]
fn show() {
    let mut e = T::new("show").basic(8);
    e.run("group low bass_a");
    e.run("section a 1-4 b 5-8");
    e.run("clip kick 1-8 hit loop");
    e.run("pattern bass_a 5-8 bass \"0 1 2 3\"");
    e.run("track set pad mute");
    e.run("clip pad 1-2 pad");
    let out = e.run("show");
    let row = |out: &[String], k: &str| out.iter().find(|l| l.split_whitespace().next() == Some(k)).unwrap().clone();
    assert!(row(&out, "kick").ends_with("1======="), "{}", row(&out, "kick"));
    assert!(row(&out, "bass_a").ends_with("....4444"), "{}", row(&out, "bass_a"));
    assert!(row(&out, "pad").contains("pad M") && row(&out, "layers").ends_with("11112222"), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("low (group)")));
    let out = e.run("show 5-8 sound");
    assert!(row(&out, "bass_a").ends_with("####") && row(&out, "layers").ends_with("2222"), "{out:?}");
    let out = e.run("show sections");
    assert!(out.join("\n").contains("4/4") && out.last().unwrap().split_whitespace().next() == Some("layers"), "{out:?}");
}

/// A name-only project: new with no key, bpm or genre; song sets them later (app_shell part 4).
#[test]
fn a_genre_with_no_file_is_written_not_swapped() {
    let mut e = T::new("own_genre");
    e.run("new bars=8");
    let err = e.fails("song genre=dubstep", "no genre file dubstep");
    assert!(err.contains("Don't use another genre"), "{err}");
    e.fails("song genre=../x", "bad genre name");
    let out = e.run("genre template");
    let own = e.dir.join("projects").join("Genres");
    assert!(out[0].contains("Genres") && own.is_dir(), "{}", out[0]);
    assert!(out.iter().any(|l| l.starts_with("[tempo]")), "{out:?}");
    let file = own.join("dubstep.toml");
    std::fs::write(&file, "[meta]\nid = \"dubstep\"\n").unwrap();
    e.fails("genre check dubstep", "[tempo] bpm");
    e.fails("song genre=dubstep", "[tempo] bpm");
    let good = "[meta]\nid = \"dubstep\"\n[tempo]\nbpm = { min = 138, max = 145, common = 140 }\n[drums]\na = 1\n[bass]\na = 1\n[harmony]\na = 1\n[melody]\na = 1\n[layers]\na = 1\n[arrangement]\na = 1\n[mix]\nloudness_lufs = { min = -10, max = -6, common = -8 }\n[rules]\na = 1\n[sources]\nlist = [ { title = \"x\", url = \"https://example.com\", used_for = \"tempo\" } ]\n";
    std::fs::write(&file, good).unwrap();
    assert!(e.run("genre check dubstep")[0].starts_with("dubstep: ok"));
    e.run("song genre=dubstep");
    assert_eq!(e.song().info.genre, "dubstep");
    let list = e.run("genre");
    assert!(list[0].contains("dubstep") && list[0].contains("riddim"), "{list:?}");
    // the short form, then the file by its parts
    let shown = e.run("genre show dubstep");
    assert!(shown.iter().any(|l| l == "tempo: 138 to 145, most often 140 BPM"), "{shown:?}");
    assert!(shown.last().unwrap().contains("genre show dubstep <part>, part one of: meta, tempo, drums, bass, harmony, melody, layers, arrangement, mix, rules, sources, all"), "{shown:?}");
    assert_eq!(e.run("genre show dubstep rules"), ["[rules]", "a = 1"]);
    assert_eq!(e.run("genre show dubstep all").join("\n"), good.trim_end());
    e.fails("genre show dubstep drumz", "genre dubstep has no part 'drumz'; parts: meta, tempo, drums,");
}

#[test]
fn new_without_key_or_genre() {
    let mut e = T::new("bare");
    let out = e.run("new bars=64");
    assert!(out[0].contains("no genre yet, no BPM yet, no key yet, 64 bars"), "{out:?}");
    let text = e.text().unwrap();
    assert!(!text.contains("bpm") && !text.contains("key") && !text.contains("genre"), "{text}");
    let sg = e.song();
    assert!(sg.info.bpm.is_none() && sg.info.key.is_empty() && sg.info.genre.is_empty() && sg.tempo() == 120.0);
    assert!(e.run("song")[0].contains("no BPM yet"));
    e.run("song bpm=140 key=\"F minor\"");
    let sg = e.song();
    assert!(sg.info.bpm.unwrap().v == 140.0 && sg.info.key == "F minor");
    e.run("song bpm= key="); // cleared again: no clips yet
    let sg = e.song();
    assert!(sg.info.bpm.is_none() && sg.info.key.is_empty());
    e.fails("song genre=nosuchgenre", "no genre file");
    e.fails("song bpm=500", "outside");
    assert_eq!(e.run("synth"), v(&["no genre yet: synth sounds come from the genre (song genre=riddim)"]));
    // samples and tracks can come first; clips ask for the bpm, note clips for the key
    let h = e.files["hit"].clone();
    e.run(&format!("sample hit \"{h}\""));
    e.run("track add kick");
    e.fails("clip kick 1-2 hit", "no BPM yet");
    e.run("song bpm=120");
    e.run("clip kick 1-2 hit");
    e.fails("song bpm=", "keeps a BPM");
    e.fails("clip kick 3-4 hit notes \"1 . . .\"", "need the song key");
    assert!(e.run("render 1-2 nomp3")[0].contains("rendered bars 1-2"));
    // the change log says what was not set
    let rows = ChangesLog::new(&e.dir.join("reports").join("t")).entries();
    let details: Vec<String> = rows.iter().flat_map(|r| r.changed.iter().map(|c| c.text.clone())).collect();
    assert!(details.iter().any(|d| d == "new song: no BPM yet, no key yet, 64 bars"), "{details:?}");
    assert!(details.iter().any(|d| d == "song bpm not set -> 140 BPM"), "{details:?}");
    // a hand-made file with clips and no bpm: rendering asks for the bpm
    let hand = e.text().unwrap().replace("bpm = 120.0\n", "");
    assert!(!hand.contains("bpm"), "{hand}");
    std::fs::write(&e.path, hand).unwrap();
    e.fails("render 1-2", "the song has no BPM yet; set it first: song bpm=140");
    assert!(e.song().need_tempo().is_err());
}

/// A song in a folder of its own name is a project: history, logs and renders stay inside it,
/// samples/... is relative to it, player output goes to the cache (app_shell part 2).
#[test]
fn project_layout() {
    let d = temp_dir("projects_home");
    let proj = d.join("lofi_rain");
    std::fs::create_dir_all(proj.join("samples")).unwrap();
    std::fs::write(proj.join("samples").join("pad.wav"), b"RIFF").unwrap();
    let mut env = (*env_for(&d)).clone();
    env.settings.projects = d.clone();
    let env = Rc::new(env);
    let song_file = |p: &Path| p.join("lofi_rain.song.toml");
    let mut s = Session::new(&song_file(&proj), Some("user"), env.clone(), backends()).unwrap();
    let lay = s.layout();
    assert!(lay.project && lay.history == proj.join(".history") && lay.logs == proj && lay.renders == proj.join("renders"));
    assert_eq!(lay.outputs, d.join("cache").join(layout::cache_name("lofi_rain", &proj)));
    u(&mut s, "new bars=64");
    assert!(proj.join("commands.log").exists() && proj.join(".history").is_dir());
    assert!(!d.join("reports").exists(), "a project writes nothing to the reports folder");
    u(&mut s, "song bpm=90");
    u(&mut s, "sample rain samples/pad.wav");
    assert_eq!(Song::load(&song_file(&proj)).unwrap().samples["rain"].from, "samples/pad.wav");
    u(&mut s, "track add keys");
    u(&mut s, "clip keys 1-2 rain");
    let out = u(&mut s, "render 1-2 nomp3");
    assert!(proj.join("renders").join("lofi_rain_b1-2.wav").exists(), "{out:?}");
    let measured = lay.outputs.join(layout::MEASURED_RENDERS);
    let out = u(&mut s, "render 3-4 nomp3 stems");
    assert!(measured.join("lofi_rain_b3-4.wav").exists(), "{out:?}");
    assert!(!proj.join("renders").join("lofi_rain_b3-4.wav").exists(), "stems stay out of the project");
    u(&mut s, "render 5-6 nomp3 stems");
    assert!(measured.join("lofi_rain_b5-6.wav").exists() && !measured.join("lofi_rain_b3-4.wav").exists(), "only the newest is kept");
    // the cache folder says whose it is, and nothing holds it once the render is done
    let (marked_song, used) = music_model::song_cache::marked(&lay.outputs).expect("the cache folder is marked");
    assert!(marked_song == song_file(&proj) && used > 0, "{marked_song:?} {used}");
    assert!(!music_model::song_cache::is_busy(&lay.outputs));
    assert!(std::fs::read_dir(&lay.outputs).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with("busy-")));
    // `check` asks the renderer for a render for the checks; without it the stems are files
    assert_eq!(CHECK_RENDERS.with(|c| c.get()), 0);
    u(&mut s, "render 7-8 nomp3 stems check");
    assert_eq!(CHECK_RENDERS.with(|c| c.get()), 1);
    assert!(measured.join("lofi_rain_b7-8.wav").exists() && !measured.join("lofi_rain_b5-6.wav").exists(), "only the newest is kept");
    // cleaning the cache with this song's file in place leaves the folder; with the song gone it goes
    let cache = lay.outputs.parent().unwrap().to_path_buf();
    assert!(music_model::song_cache::clean(&cache, &[], None, std::time::SystemTime::now()).removed.is_empty());
    u(&mut s, "undo");
    assert!(Song::load(&song_file(&proj)).unwrap().clips.is_empty());
    // a command for the old place fails and doesn't make the folder again
    let moved = d.join("moved").join("lofi_rain");
    std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
    std::fs::rename(&proj, &moved).unwrap();
    let mut old = Session::new(&song_file(&proj), Some("user"), env.clone(), backends()).unwrap();
    assert!(old.run(&tokenize("song bpm=100").unwrap()).is_err());
    assert!(!proj.exists(), "the old project folder came back");
    // the project still plays after the folder moves
    let mut s2 = Session::new(&song_file(&moved), Some("user"), env.clone(), backends()).unwrap();
    u(&mut s2, "redo");
    assert!(u(&mut s2, "render 1-2 nomp3")[0].contains("rendered"));
    // a name finds the project in the projects folder
    std::fs::create_dir_all(d.join("other")).unwrap();
    std::fs::write(d.join("other").join("other.song.toml"), "[song]\nname = \"other\"\nbars = 4\n").unwrap();
    assert_eq!(env.song_path("other"), d.join("other").join("other.song.toml"));
    // a flat song keeps the old places
    let flat = Session::new(&d.join("flat").join("f.song.toml"), Some("user"), env.clone(), backends()).unwrap();
    assert!(!flat.layout().project && flat.layout().logs == d.join("reports").join("f"));
    assert_eq!(flat.layout().history, d.join("flat").join(".history").join("f"));
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn render_and_measure_go_through_the_renderer() {
    let mut e = T::new("render").basic(8);
    e.run("clip kick 1-8 hit loop");
    e.run("section drop 1-8");
    let out = e.run("render 1-2");
    let wav = e.dir.join("reports/t/t_b1-2.wav");
    assert!(wav.exists() && wav.with_extension("mp3").exists(), "{out:?}");
    assert!(out[1].contains("before master") && out[3].starts_with("rms dB bars 1-2"), "{out:?}");
    e.run("render drop nomp3");
    assert!(e.dir.join("reports/t/t_drop.wav").exists() && !e.dir.join("reports/t/t_drop.mp3").exists());
    assert_eq!(e.run("measure drop"), v(&["measure bars 1-8"]));
    e.fails("render 9", "");
}

#[test]
fn resample_samples_are_song_data() {
    let mut e = T::new("resample").basic(8);
    e.run("group low bass_a");
    e.run("pattern bass_a 1-2 bass \"0 1 2 3\"");
    let out = e.run("sample trk resample track bass_a 1-2 chop beats 1");
    let sg = e.song();
    assert!(sg.samples["trk"].from == "resample" && sg.samples["trk"].edits == v(&["resample track bass_a 1-2", "chop beats 1"]));
    assert!(out[1].contains("4.00 s") && out[1].contains("8 slices"), "{out:?}");
    e.run("sample grp resample group low 1-2");
    e.fails("sample bad resample group bass_a 1-2", "is a track track");
}

#[test]
fn log_who_column() {
    let mut e = T::new("who").basic(8);
    let mut user = e.other("user");
    u(&mut user, "track set kick vol=-3");
    e.fails("track set kick vol=99", "outside");
    let log = std::fs::read_to_string(e.dir.join("reports/t/commands.log")).unwrap();
    let rows: Vec<Vec<&str>> = log.lines().map(|l| l.split('\t').collect()).collect();
    assert!(rows.iter().all(|r| r.len() == 4));
    assert!(rows[0][1] == "claude" && rows[0][2] == "ok" && rows[0][3].starts_with("new key="));
    assert_eq!(rows[rows.len() - 2][1..], ["user", "ok", "track set kick vol=-3"]);
    let last = &rows[rows.len() - 1];
    assert!(last[1] == "claude" && last[2].starts_with("error: ") && last[2].contains("outside"), "{last:?}");
    assert!(Session::new(&e.path, Some("bad name"), e.env.clone(), backends()).err().unwrap().contains("who"));
    u(&mut e.other("agent:codex"), "track set kick vol=-4");
    let log = std::fs::read_to_string(e.dir.join("reports/t/commands.log")).unwrap();
    let last: Vec<&str> = log.lines().last().unwrap().split('\t').collect();
    assert_eq!(last[1..], ["agent:codex", "ok", "track set kick vol=-4"]);
    for bad in ["agent:", ":codex", "agent:co:dex"] {
        assert!(Session::new(&e.path, Some(bad), e.env.clone(), backends()).is_err(), "who '{bad}' must fail");
    }
}

#[test]
fn reload_and_lock() {
    let mut e = T::new("lock").basic(8);
    let mut user = e.other("user");
    u(&mut user, "track set kick vol=-5");
    e.run("track set pad vol=-2");
    let sg = e.song();
    assert!(sg.track("kick").unwrap().volume_db.v == -5.0 && sg.track("pad").unwrap().volume_db.v == -2.0);
    let lock = PathBuf::from(format!("{}.lock", e.path.display()));
    assert!(!lock.exists(), "the lock goes after each command");
    // two sessions in two threads, each adding tracks: every change lands
    let ts: Vec<_> = [("user", "a"), ("codex", "b")]
        .into_iter()
        .map(|(who, p)| {
            let (dir, path) = (e.dir.clone(), e.path.clone());
            std::thread::spawn(move || {
                let mut s = Session::new(&path, Some(who), env_for(&dir), backends()).unwrap();
                for i in 0..15 {
                    u(&mut s, &format!("track add {p}{i}"));
                }
            })
        })
        .collect();
    for t in ts {
        t.join().unwrap();
    }
    let names: Vec<String> = e.song().tracks.iter().map(|t| t.name.clone()).collect();
    assert!((0..15).all(|i| names.contains(&format!("a{i}")) && names.contains(&format!("b{i}"))), "{names:?}");
    // a lock held by a live process makes a command wait, then fail with who holds it
    std::fs::write(&lock, format!("{{\"pid\": {}, \"who\": \"codex\", \"command\": \"synth g1 growl\", \"since\": \"now\"}}", std::process::id())).unwrap();
    let mut s2 = e.other("claude");
    s2.lock.timeout = 0.3;
    for line in ["track add z", "show"] {
        let err = s2.run(&tokenize(line).unwrap()).err().unwrap_or_default();
        assert!(err.contains("busy") && err.contains("codex") && err.contains("synth g1 growl"), "{line}: {err}");
    }
    assert!(!e.song().has_track("z"));
    // a stale lock (its process ended) is taken over
    let mut p = if cfg!(windows) { std::process::Command::new("cmd").args(["/c", "exit"]).spawn() } else { std::process::Command::new("true").spawn() }.unwrap();
    let pid = p.id();
    p.wait().unwrap();
    std::fs::write(&lock, format!("{{\"pid\": {pid}, \"who\": \"codex\", \"command\": \"x\", \"since\": \"then\"}}")).unwrap();
    s2.lock.timeout = 5.0;
    u(&mut s2, "track add z");
    assert!(e.song().has_track("z") && !lock.exists());
    // an empty lock (a process killed between making and filling it) is taken over once it is old
    let f = std::fs::File::create(&lock).unwrap();
    f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(10)).unwrap();
    drop(f);
    s2.lock.timeout = 1.0;
    u(&mut s2, "track add empty_lock");
    assert!(e.song().has_track("empty_lock") && !lock.exists());
    s2.lock.timeout = 5.0;
    // a lock released while waiting: the command runs after it
    let mut held = music_model::lock::SongLock::new(&e.path, "user", 600.0);
    held.acquire().unwrap();
    let t = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        held.release().unwrap();
    });
    let t0 = std::time::Instant::now();
    u(&mut s2, "track add z2");
    t.join().unwrap();
    assert!(t0.elapsed().as_secs_f64() >= 0.35 && e.song().has_track("z2"));
}

#[test]
fn redo() {
    let mut e = T::new("redo").basic(8);
    e.run("track add extra");
    e.run("track set extra vol=-6");
    let out = e.run("undo 2");
    assert!(!e.song().has_track("extra") && out[0].contains("2 can be redone"), "{out:?}");
    e.run("redo");
    assert_eq!(e.song().track("extra").unwrap().volume_db.v, 0.0);
    e.run("redo");
    assert_eq!(e.song().track("extra").unwrap().volume_db.v, -6.0);
    e.fails("redo", "nothing to redo");
    e.run("undo");
    e.run("track add other");
    e.fails("redo", "nothing to redo");
    assert_eq!(e.song().track("extra").unwrap().volume_db.v, 0.0);
    let mut e2 = T::new("redo_new");
    e2.run("new key=\"C minor\"");
    e2.run("undo");
    assert!(!e2.path.exists());
    e2.run("redo");
    assert!(e2.path.exists() && e2.song().info.key == "C minor");
    e2.run("undo");
    let rows = ChangesLog::new(&e2.dir.join("reports").join("t")).entries();
    let cmds: Vec<&str> = rows.iter().filter(|r| r.mark.is_none()).map(|r| r.command.as_str()).collect();
    assert_eq!(cmds[cmds.len() - 3..], ["undo", "redo", "undo"]);
}

#[test]
fn clip_positions_follow_the_bar() {
    let mut e = T::new("pos_bar").basic(16);
    e.run("clip kick 2 hit");
    e.run("signature 5 7/8");
    e.run("signature 6 5/4");
    e.run("signature 7 12/8");
    e.run("signature 8 4/4");
    let said = e.fails("clip split kick 5:4.5", "beats run");
    assert!(said.contains("beats run 1 to 4.49 in bar 5 (7/8)"), "{said}");
    let said = e.fails("clip split kick 6:6", "beats run");
    assert!(said.contains("beats run 1 to 5.99 in bar 6 (5/4)"), "{said}");
    let said = e.fails("clip split kick 7:7", "beats run");
    assert!(said.contains("beats run 1 to 6.99 in bar 7 (12/8)"), "{said}");
    e.fails("clip split kick 8:5", "bars start at 1 and beats run 1 to 4.99");
    e.fails("clip split kick 5:4.49", "no kick clip plays across");
    e.fails("clip split kick 6:5.5", "no kick clip plays across");
    e.fails("clip split kick 7:6.99", "no kick clip plays across");
}

#[test]
fn a_signature_that_shortens_a_bar_moves_clips_past_its_end_on() {
    let mut e = T::new("sig_fit").basic(16);
    e.run("clip kick 5:2 hit beats=0.5");
    e.run("clip kick 5:4.5 hit beats=0.5");
    e.run("clip kick 6:4.5 hit beats=0.5");
    e.run("clip pad 9-10 pad beats=8");
    // 7/8 from bar 5: bars 5 on are 3.5 beats; a clip at beat 4.5 starts where the next bar does
    e.run("signature 5 7/8");
    assert_eq!(
        e.clips("kick").iter().map(place).collect::<Vec<_>>(),
        [([5, 5], 2.0, Some(0.5)), ([6, 6], 1.0, Some(0.5)), ([7, 7], 1.0, Some(0.5))]
    );
    // the pad's 8 beats need three 3.5-beat bars
    assert_eq!(place(&e.clips("pad")[0]), ([9, 11], 1.0, Some(8.0)));
}

#[test]
fn clip_move_copy() {
    let mut e = T::new("move").basic(16);
    e.run("track add k2");
    e.run("clip kick 2 hit");
    e.run("clip kick 3:2.5 hit beats=0.5");
    e.run("clip pad 5-6 pad");
    let out = e.run("clip move kick 2-3 to 6");
    assert_eq!(e.clips("kick").iter().map(place).collect::<Vec<_>>(), [([6, 6], 1.0, None), ([7, 7], 2.5, Some(0.5))]);
    assert!(out[0].contains("moved 2 kick clips: now bars 6-7"), "{out:?}");
    e.run("clip move kick 6 to 6:3");
    assert_eq!(place(&e.clips("kick")[0]), ([6, 7], 3.0, Some(4.0)));
    e.run("clip move kick 7:2.5 to 8:1");
    assert_eq!(e.clips("kick").iter().map(|c| (c.bars[0], c.beat.v)).collect::<Vec<_>>(), [(6, 3.0), (8, 1.0)]);
    let out = e.run("clip copy pad 5 to 9 track=k2");
    assert!(e.clips("pad").len() == 1 && e.clips("k2")[0].bars == [9, 10], "{out:?}");
    assert!(out[0].contains("copied 1 pad clip to k2: the copies play bars 9-10"), "{out:?}");
    e.run("clip copy pad 5-6 to 13");
    assert_eq!(e.clips("pad").iter().map(|c| c.bars).collect::<Vec<_>>(), [[5, 6], [13, 14]]);
    let out = e.run("clip copy pad 5-6 to 13");
    assert!(out.len() == 2 && out[1].contains("1 of them land on an identical clip"), "{out:?}");
    assert_eq!(e.clips("pad").len(), 3);
    e.run("undo");
    e.fails("clip move pad 13 to 16", "run past");
    e.fails("clip move kick 1-16 to 1", "already at");
    e.fails("clip move kick 1 to 2", "no clips on kick start in bars 1-1");
    e.fails("clip move kick 6 to 9 track=nobody", "no track");
    e.fails("clip move kick 6 to 0", "bars start at 1");
    e.fails("clip move kick 6 to 7:5", "beats run 1 to 4.99");
    e.fails("clip move kick 6 9", "clip move <track|*> <bars> to");
}

#[test]
fn clip_index_picks() {
    // clip=<index,...> limits move, copy, remove and split to the named clips (the editor's
    // hand edits name each clip this way)
    let mut e = T::new("ids").basic(16);
    e.run("track add k2");
    e.run("pattern kick 1 hit \"x x x x\"");
    let ids: Vec<usize> = e.song().clips_on("kick").into_iter().map(|(i, _)| i).collect();
    assert_eq!(ids.len(), 4);
    // one clip of four in the bar: beat 2 to bar 3 beat 2
    let out = e.run(&format!("clip move kick 1:2 to 3:2 clip={}", ids[1]));
    assert!(out[0].contains("moved 1 kick clip: now bar 3"), "{out:?}");
    let k: Vec<_> = e.clips("kick").iter().map(|c| (c.bars[0], c.beat.v)).collect();
    assert_eq!(k, [(1, 1.0), (3, 2.0), (1, 3.0), (1, 4.0)], "the index order stays");
    // two clips, from the first one's place, onto another track
    let out = e.run(&format!("clip move kick 1:3-1 to 5:1 clip={},{} track=k2", ids[3], ids[2]));
    assert!(out[0].contains("moved 2 kick clips to k2"), "{out:?}");
    assert_eq!(e.clips("k2").iter().map(|c| (c.bars[0], c.beat.v)).collect::<Vec<_>>(), [(5, 1.0), (5, 2.0)]);
    // copy one, the rest stay
    e.run(&format!("clip copy kick 1-3 to 9 clip={}", ids[0]));
    assert_eq!(e.clips("kick").iter().map(|c| (c.bars[0], c.beat.v)).collect::<Vec<_>>(), [(1, 1.0), (3, 2.0), (9, 1.0)]);
    // remove one of two that start in bars 1-9
    let n = e.song().clips.len();
    e.run(&format!("clip remove kick 1-9 clip={}", n - 1));
    assert_eq!(e.clips("kick").iter().map(|c| (c.bars[0], c.beat.v)).collect::<Vec<_>>(), [(1, 1.0), (3, 2.0)]);
    // split only the named clip when two play across the point
    e.run("clip pad 1-2 pad");
    e.run("clip pad 1-2 pad gain=-6");
    let pads: Vec<usize> = e.song().clips_on("pad").into_iter().map(|(i, _)| i).collect();
    e.run(&format!("clip split pad 2:1 clip={}", pads[1]));
    let p: Vec<_> = e.clips("pad").iter().map(|c| (c.bars, c.gain_db.v)).collect();
    assert_eq!(p, [([1, 2], 0.0), ([1, 1], -6.0), ([2, 2], -6.0)]);
    // errors name the clip and leave the song as it was
    e.fails(&format!("clip move kick 1 to 2 clip={}", pads[0]), &format!("clip [{}] is not a kick clip at 1", pads[0]));
    e.fails("clip move kick 1 to 2 clip=x", "not a clip index");
    e.fails(&format!("clip remove kick 1-9 clip={}", pads[0]), "is not a kick clip that starts in bars 1-9");
    e.fails("clip remove kick 1-9 clip=999", "clip [999] is not a kick clip");
    e.fails(&format!("clip split pad 1:3 clip={}", ids[0]), "must play across the point");
    e.fails("clip move kick 1 to 2 gain=1", "unknown option 'gain='");
}

#[test]
fn track_move() {
    let mut e = T::new("tmove").basic(8);
    let order = |e: &T| e.song().tracks.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
    assert_eq!(order(&e), ["kick", "bass_a", "pad"]);
    let out = e.run("track move pad before kick");
    assert_eq!(out, ["moved track pad: now first"]);
    assert_eq!(order(&e), ["pad", "kick", "bass_a"]);
    let out = e.run("track move pad after kick");
    assert_eq!(out, ["moved track pad: now between kick and bass_a"]);
    e.run("track move kick last");
    assert_eq!(order(&e), ["pad", "bass_a", "kick"]);
    e.run("track move kick first");
    assert_eq!(order(&e), ["kick", "pad", "bass_a"]);
    e.run("undo");
    assert_eq!(order(&e), ["pad", "bass_a", "kick"]);
    // the agent sees the user's reorder in changes
    let mut user = e.other("user");
    u(&mut user, "track move kick first");
    let out = e.run("changes");
    assert!(out.iter().any(|l| l.contains("track move kick first") && l.contains("track order now kick, pad, bass_a")), "{out:?}");
    e.fails("track move kick before kick", "can't move before itself");
    e.fails("track move kick before nobody", "no track 'nobody'");
    e.fails("track move nobody first", "no track 'nobody'");
    e.fails("track move kick up", "track move <name> before|after");
}

#[test]
fn clip_set() {
    let mut e = T::new("set").basic(8);
    e.run("pattern bass_a 1 bass \"0 1 2 3\"");
    e.run("clip pad 2-3 bass notes \"1 . . - | 3 . 5, .\"");
    let out = e.run("clip set bass_a 1:2 gain=-3 sample=bass.5");
    let c = e.clips("bass_a")[1].clone();
    assert!((c.gain_db.v, c.sample.as_str(), c.beat.v) == (-3.0, "bass.5", 2.0) && out[0].contains("gain -3 dB"), "{out:?}");
    e.run("clip set bass_a 1:4 beats=2.5 fade_out=10ms");
    let c = e.clips("bass_a")[3].clone();
    assert!((c.beats.unwrap().v, c.bars, c.fade_out_ms.v) == (2.5, [1, 2], 10.0));
    e.run("clip set pad 2 notes=\"1 . 3 .\" glide=40ms");
    let c = e.clips("pad")[0].clone();
    assert!(c.notes.as_deref() == Some("1 . 3 .") && c.glide_ms.v == 40.0);
    e.fails("clip set bass_a 1 gain=-1", "4 bass_a clips start there");
    e.fails("clip set bass_a 1:1.5 gain=-1", "start at beats 1, 2, 3, 4");
    e.fails("clip set pad 2 start=0.5", "for audio clips");
    e.fails("clip set bass_a 1:1 glide=10ms", "for note clips");
    e.fails("clip set bass_a 1:1 sample=bass.99", "slice 99");
    e.fails("clip set bass_a 1:1", "nothing to set");
    e.run("clip bass_a 1 hit beats=1 gain=-6");
    e.fails("clip set bass_a 1:1 gain=0", "clip=<index>");
    let idx = e.song().clips_on("bass_a").into_iter().find(|(_, c)| c.sample == "hit").unwrap().0;
    e.run(&format!("clip set bass_a 1:1 clip={idx} gain=-1"));
    assert_eq!(e.song().clips[idx].gain_db.v, -1.0);
}

#[test]
fn clip_split() {
    let mut e = T::new("split").basic(8);
    e.run("clip kick 1-2 bass");
    e.run("clip pad 1-4 pad loop start=0.25");
    e.run("clip bass_a 3-4 hit beats=6 loop");
    e.run("clip split kick 1:3.5");
    let k = e.clips("kick");
    assert_eq!(k.iter().map(place).collect::<Vec<_>>(), [([1, 1], 1.0, Some(2.5)), ([1, 2], 3.5, Some(5.5))]);
    assert!((k[1].start.v - 2.5 * 0.5).abs() < 1e-9 && k[0].fade_out_ms.v == 0.0 && k[1].fade_in_ms.v == 0.0);
    let out = e.run("clip split pad 2:2");
    let p = e.clips("pad");
    assert!(p.len() == 3 && !p[1].r#loop && p[2].r#loop && out[0].contains("3 clips now"), "{out:?}");
    // the 3 s sample looped from 0.25 s repeats every 2.75 s; the split at 2.5 s is 2.5 s into the
    // first pass: the middle part plays the last 0.25 s (0.5 beats) from 2.75 s, then the loop restarts
    assert!((p[1].start.v - 2.75).abs() < 1e-9 && place(&p[1]) == ([2, 2], 2.0, Some(0.5)), "{:?}", p[1]);
    assert!(p[2].start.v == 0.25 && place(&p[2]) == ([2, 4], 2.5, Some(10.5)), "{:?}", p[2]);
    e.run("clip split bass_a 4");
    e.fails("clip split kick 1:1", "no kick clip plays across");
    e.fails("clip split kick 9", "no kick clip plays across");
    // note clips: the rest of the held note, then the pattern from the next step
    e.run("clip pad 5-8 bass notes \"1 . . - | 3 . 5, .\"");
    e.run("clip split pad 5:2");
    let n: Vec<_> = e.clips("pad").into_iter().filter(|c| c.is_note()).map(|c| (place(&c), c.notes.clone().unwrap())).collect();
    assert_eq!(
        n,
        [
            (([5, 5], 1.0, Some(1.0)), "1 . . - | 3 . 5, .".to_string()),
            (([5, 5], 2.0, Some(2.0)), "1".to_string()),
            (([5, 8], 4.0, Some(13.0)), "- 3 . 5, | . 1 . .".to_string())
        ]
    );
    e.fails("clip split pad 6:1.1", "1/12-beat grid");
    // a place is kept to a millionth of a beat, so a third (1.333333) and a sixth (1.166667) of a
    // beat still count as on the 1/12-beat grid; a 1/32 beat (1.03125) does not
    e.run("clip split pad 6:1.333333");
    e.run("clip split pad 7:1.166667");
    e.fails("clip split pad 8:1.03125", "1/12-beat grid");
}

#[test]
fn changes_and_hand_edits() {
    let mut e = T::new("changes").basic(8);
    e.run("pattern kick 1-2 hit \"x - - -\"");
    e.fails("done \"first pass\"", "no render of the whole song");
    e.run("track set bass_a vol=-1");
    e.run("done \"first pass\"");
    let mut user = e.other("user");
    u(&mut user, "track set kick vol=-6dB");
    u(&mut user, "clip move kick 2 to 3");
    u(&mut user, "clip remove kick 1");
    let (lines, ok) = run_batch(&mut e.s, "show");
    assert!(ok && lines.last().unwrap() == "3 hand edits: run changes", "{lines:?}");
    let out = e.run("changes");
    assert_eq!(out.len(), 3, "{out:?}");
    assert!(out[0].contains("user") && out[0].contains("track set kick vol=-6dB") && out[0].contains("kick volume 0 dB -> -6 dB"), "{out:?}");
    assert!(out[1].contains("kick clip now bar 3") && out[2].contains("removed 1 kick clip in bar 1"), "{out:?}");
    assert_eq!(e.run("changes"), v(&["no changes by others since your last changes"]));
    let (lines, _) = run_batch(&mut e.s, "show");
    assert!(lines.last().unwrap().starts_with("ok:"));
    let out = e.run("track set kick vol=-4");
    assert!(out.iter().any(|l| l.starts_with("you changed kick volume at ") && l.contains("(0 dB -> -6 dB)")), "{out:?}");
    let out = e.run("track set kick vol=-3");
    assert!(!out.iter().any(|l| l.contains("you changed")), "said once, not on every touch: {out:?}");
    let out = e.run("track set pad vol=-4");
    assert!(!out.iter().any(|l| l.contains("you changed")), "{out:?}");
    e.run("done \"kick back up a little: the drop needs the punch\"");
    let out = e.run("track set kick vol=-5");
    assert!(!out.iter().any(|l| l.contains("you changed")), "after done, older hand edits are no longer news");
    u(&mut e.other("codex"), "fx pad add eq lowcut 200Hz");
    let (lines, _) = run_batch(&mut e.s, "show");
    assert_eq!(lines.last().unwrap(), "1 change by others: run changes");
    let out = e.run("changes");
    assert!(out[0].contains("codex") && out[0].contains("pad effects: added eq lowcut 200Hz"), "{out:?}");
    let (lines, _) = run_batch(&mut user, "show");
    assert!(lines.last().unwrap().starts_with("ok:"), "the editor gets no waiting line");
}

#[test]
fn notes() {
    let mut e = T::new("notes").basic(8);
    e.run("section drop 5-8");
    let mut user = e.other("user");
    let out = u(&mut user, "note add \"hats too loud here\" bars=drop tracks=kick,pad");
    u(&mut user, "note add \"more bass\"");
    assert_eq!(out, v(&["note [1] (bars 5-8; kick, pad): hats too loud here"]));
    u(&mut user, "note edit 2 \"more bass, less pad\"");
    let (lines, _) = run_batch(&mut e.s, "show");
    assert_eq!(lines.last().unwrap(), "2 new notes: run notes");
    let out = e.run("notes");
    assert!(out[0] == "2 new notes:" && out[1].contains("[1] (bars 5-8; kick, pad) hats too loud here") && out[2].contains("less pad"), "{out:?}");
    assert_eq!(e.run("notes"), v(&["no new notes"]));
    e.fails("note edit 1 \"x\"", "was read");
    e.fails("note remove 2", "was read");
    e.run("note answer 1 \"took the kick down 3 dB in the drop\"");
    u(&mut user, "note add \"remove me\"");
    u(&mut user, "note remove 3");
    let d: toml::Table = std::fs::read_to_string(e.dir.join("t.notes.toml")).unwrap().parse().unwrap();
    let notes = d["notes"].as_array().unwrap();
    let n1 = notes[0].as_table().unwrap();
    assert_eq!(n1["bars"].as_array().unwrap().iter().map(|x| x.as_integer().unwrap()).collect::<Vec<_>>(), [5, 8]);
    assert_eq!(n1["tracks"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect::<Vec<_>>(), ["kick", "pad"]);
    assert!(!n1["read"].as_str().unwrap().is_empty() && n1["answer"].as_str().unwrap().starts_with("took"));
    assert!(notes.len() == 2 && notes[1]["text"].as_str() == Some("more bass, less pad") && notes[1].get("bars").is_none());
    let out = e.run("notes all");
    assert!(out[0].starts_with("[2]") && out.iter().any(|l| l.contains("answer: took the kick")), "{out:?}");
    e.fails("note answer 9 \"x\"", "no note 9");
    e.fails("note add \"x\" bars=99-100", "the song has bars");
    e.fails("note add \"x\" tracks=nobody", "no track");
}

#[test]
fn offer_and_pick() {
    let mut e = T::new("offer").basic(8);
    e.run("section drop 1-4");
    e.run("track add bsrc");
    e.run("pattern bsrc 1 bass \"0 1 2 3\"");
    e.run("pattern bass_a 1-4 bass \"0 1 - 2\"");
    let batch = [
        "offer bass \"Bass\" drop",
        "option 1 \"Low\" sample bass2 bass pitch -12",
        "option 1 \"Low\" pattern bass_a 1-4 bass2 \"0 1 - 2\"",
        "option 2 \"Resampled\" sample bres resample track bsrc 1-1 chop beats 1",
        "option 2 pattern bass_a 1-4 bres \"0 1 - 2\"",
        "option 3 \"Both layered\" current",
        "offer end",
    ]
    .join("\n");
    let before = e.text();
    let (lines, ok) = run_batch(&mut e.s, &batch);
    assert!(ok, "{lines:?}");
    assert_eq!(e.text(), before, "an offer does not change the song");
    let odir = e.dir.clone();
    let opts = || -> toml::Table { std::fs::read_to_string(odir.join("t.options.toml")).unwrap().parse().unwrap() };
    let d = opts();
    let o = d["offers"][0].as_table().unwrap();
    assert_eq!(
        (o["name"].as_str(), o["title"].as_str(), o["where"].as_str(), o["state"].as_str(), o["by"].as_str()),
        (Some("bass"), Some("Bass"), Some("drop"), Some("open"), Some("claude"))
    );
    assert_eq!(o["bars"].as_array().unwrap().iter().map(|x| x.as_integer().unwrap()).collect::<Vec<_>>(), [1, 4]);
    let os = o["options"].as_array().unwrap();
    assert_eq!(os.iter().map(|x| x["n"].as_integer().unwrap()).collect::<Vec<_>>(), [1, 2, 3]);
    assert!(os[2]["commands"].as_array().unwrap().is_empty());
    assert_eq!(
        os[0]["commands"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect::<Vec<_>>(),
        ["sample bass2 bass pitch -12", "pattern bass_a 1-4 bass2 \"0 1 - 2\""]
    );
    let (lines, ok) = run_batch(&mut e.s, "offer hats \"Hats\" 1-2\noption 1 \"A\" track set kick vol=-3\noption 2 \"B\" track set nobody vol=-3\noffer end");
    let text = lines.join("\n");
    assert!(!ok && text.contains("option 2 \"B\", line 3") && text.contains("no track 'nobody'") && text.contains("not saved"), "{text}");
    assert_eq!(opts()["offers"].as_array().unwrap().len(), 1);
    let (lines, ok) = run_batch(&mut e.s, "offer hats \"Hats\" 1-2\noption 1 \"A\" current\noffer end");
    assert!(!ok && lines.join("\n").contains("2 to 6 options"), "{lines:?}");
    let (lines, ok) = run_batch(&mut e.s, "offer hats \"Hats\" 1-2\noption 1 \"A\" current\noption 2 \"B\" render");
    assert!(!ok && lines.join("\n").contains("can't be part of an option"), "{lines:?}");
    let (lines, ok) = run_batch(&mut e.s, "offer hats \"Hats\" 1-2\noption 1 \"A\" current");
    assert!(ok && lines.last().unwrap().contains("offer hats was not saved"), "{lines:?}");
    e.fails("option 1 \"A\" current", "start the offer first");
    let mut user = e.other("user");
    let out = u(&mut user, "pick bass 2");
    let sg = e.song();
    assert!(sg.samples.contains_key("bres") && sg.clips_on("bass_a").iter().all(|(_, c)| c.sample.starts_with("bres")), "{out:?}");
    assert!(out[0].contains("picked 2 \"Resampled\", ran 2 commands") && out[1].contains("nothing committed"), "{out:?}");
    e.fails("pick bass 1", "no open offer 'bass'");
    let (lines, _) = run_batch(&mut e.s, "show");
    assert_eq!(lines.last().unwrap(), "1 pick, 1 hand edit: run picks, changes");
    assert_eq!(e.run("picks"), v(&["bass (drop): picked 2 \"Resampled\""]));
    assert_eq!(e.run("picks"), v(&["no new picks"]));
    let out = e.run("changes");
    assert!(out[0].contains("pick bass 2") && out[0].contains("sample bres added"), "{out:?}");
    u(&mut user, "undo");
    assert!(!e.song().samples.contains_key("bres"));
    let (lines, ok) = run_batch(&mut e.s, "offer hats \"Hats\" 1-2\noption 1 \"A\" track set kick vol=-3\noption 2 \"B\" current\noffer end");
    assert!(ok, "{lines:?}");
    u(&mut user, "pick hats none");
    // undo of the bass pick opened that offer again (an intended change from daw.py,
    // docs/editor.md part 6)
    assert_eq!(e.run("picks"), v(&["hats (bars 1-2): none", "still open: bass (drop)"]));
    run_batch(&mut e.s, "offer pads \"Pads\" 3-4\noption 1 \"A\" track set pad vol=-3\noption 2 \"B\" current\noffer end");
    let offered = opts()["offers"].as_array().unwrap().last().unwrap()["offered"].as_str().unwrap().to_string();
    e.run("offer remove bass");
    assert_eq!(e.run("offer"), vec![format!("pads \"Pads\" (bars 3-4): 2 options, open since {offered}")]);
    e.run("offer remove pads");
    assert_eq!(e.run("offer"), v(&["no open offers"]));
}

#[test]
fn undo_and_redo_of_a_pick_take_the_offer_with_them() {
    let mut e = T::new("offer_undo").basic(8);
    e.run("section drop 1-4");
    let (lines, ok) = run_batch(
        &mut e.s,
        "offer kick \"Kick\" drop\noption 1 \"Quiet\" track set kick vol=-9\noption 2 \"As is\" current\noffer end",
    );
    assert!(ok, "{lines:?}");
    let odir = e.dir.clone();
    let state = || -> (String, i64) {
        let d: toml::Table = std::fs::read_to_string(odir.join("t.options.toml")).unwrap().parse().unwrap();
        let o = d["offers"][0].as_table().unwrap();
        (o["state"].as_str().unwrap().to_string(), o.get("picked").and_then(|x| x.as_integer()).unwrap_or(0))
    };
    let vol = |e: &T| e.song().tracks.iter().find(|t| t.name == "kick").unwrap().volume_db.v;
    let v0 = vol(&e);
    let mut user = e.other("user");
    let steps = e.s.history().len();
    u(&mut user, "pick kick 1");
    assert_eq!((state(), vol(&e)), (("picked".into(), 1), -9.0));
    assert_eq!(e.s.history().len(), steps + 1, "a pick is one undo step");
    u(&mut user, "undo");
    assert_eq!((state(), vol(&e)), (("open".into(), 0), v0), "undo opens the offer again and puts the song back");
    u(&mut user, "redo");
    assert_eq!((state(), vol(&e)), (("picked".into(), 1), -9.0), "redo picks it again");
    u(&mut user, "undo");
    assert_eq!(state(), ("open".into(), 0));
    // an option that is the song as it is, and none, change no song but are still one undo step each
    let steps = e.s.history().len();
    u(&mut user, "pick kick 2");
    assert_eq!((state(), e.s.history().len()), (("picked".into(), 2), steps + 1));
    u(&mut user, "undo");
    assert_eq!(state(), ("open".into(), 0));
    u(&mut user, "pick kick none");
    assert_eq!(state().0, "none");
    u(&mut user, "undo");
    assert_eq!(state().0, "open");
    // a new change clears the redo steps and their options files
    u(&mut user, "track set kick vol=-2");
    e.fails("redo", "nothing to redo");
    assert_eq!(state().0, "open");
}

#[test]
fn done_commits_only_the_song_files() {
    let mut e = T::new("git").basic(8);
    let gdir = e.dir.clone();
    let git = |args: &[&str]| -> String {
        let o = std::process::Command::new("git").args(args).current_dir(&gdir).output().unwrap();
        assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
        String::from_utf8_lossy(&o.stdout).to_string()
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "test"]);
    std::fs::write(e.dir.join("other.txt"), "not a song file").unwrap();
    git(&["add", "other.txt"]);
    e.run("note add \"x\"");
    let out = e.run("done \"first version of t\"");
    assert!(out[0].starts_with("turn done: committed ") && out[0].contains("t.song.toml") && out[0].contains("t.notes.toml"), "{out:?}");
    assert_eq!(git(&["log", "-1", "--format=%s"]).trim(), "first version of t");
    let mut files: Vec<String> = git(&["show", "--name-only", "--format=", "HEAD"]).split_whitespace().map(|x| x.to_string()).collect();
    files.sort();
    assert_eq!(files, ["t.notes.toml", "t.song.toml"]);
    assert!(git(&["diff", "--cached", "--name-only"]).contains("other.txt"), "the other staged file stays staged");
    assert_eq!(e.run("done \"again\""), v(&["turn done: nothing to commit: the song files match the last commit"]));
    e.run("track set kick vol=-2");
    e.run("done \"kick down\"");
    assert_eq!(git(&["log", "-1", "--format=%s"]).trim(), "kick down");
    e.fails("done", "needs a summary");
}

fn song_with_raw_track() -> T {
    let mut e = T::new("rawdone").basic(8);
    e.run("clip kick 1 hit");
    e.run("clip pad 1 pad");
    e.run("fx kick add eq lowcut 30Hz");
    e
}

#[test]
fn done_stops_once_then_goes_through_and_says_what_is_left() {
    let mut e = song_with_raw_track();
    let text = e.fails("done \"first go\"", "no render of the whole song");
    assert!(text.starts_with(&format!("not done yet; {}:\n- ", music_model::quality::ONCE_HOW)) && text.contains("\n- no render of the whole song with stems"), "{text}");
    assert!(!text.contains("no effects") && !text.contains("say why"), "a track without an effect is not a problem by itself: {text}");
    // the same done again, with nothing changed: refused, with the same lines
    let again = e.fails("done \"first go\"", "not done: the song has not changed since done stopped for these; do what each line says, then done:\n- ");
    assert!(again.contains("\n- no render of the whole song") && !again.contains("say why"), "{again}");
    // a change to the song: the lines it stopped for once don't stop it again
    e.run("track set pad vol=-1");
    let out = e.run("done \"first go\"");
    assert!(out[0].starts_with("turn done:"), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("still unresolved: no render of the whole song")), "{out:?}");
    // the next turn starts over
    e.run("clip pad 3 pad");
    e.fails("done \"more pad\"", "no render of the whole song");
}

/// A song whose `sour` track the fake key check finds out of key. Both tracks have an effect, so
/// the only lines `done` has are about the render and the key.
fn song_with_sour_track() -> T {
    let mut e = T::new("sourdone").basic(8);
    e.run("track add sour");
    e.run("clip kick 1 hit");
    e.run("clip sour 1-2 pad");
    e.run("fx kick add eq lowcut 30Hz");
    e.run("fx sour add eq lowcut 120Hz");
    e
}

fn key_file(e: &T) -> PathBuf {
    e.s.layout().outputs.join(music_model::render_check::KEY_CHECK_FILE)
}

#[test]
fn measure_and_a_render_with_stems_keep_their_key_check() {
    let mut e = song_with_sour_track();
    assert!(!key_file(&e).exists());
    // a render without stems checks no key
    e.run("render all nomp3");
    assert!(!key_file(&e).exists());
    e.run("measure 1-4");
    let k = music_model::render_check::KeyCheck::load(&key_file(&e)).unwrap();
    assert_eq!((k.first, k.last, k.mix.as_str(), k.checked), (1, 4, "", true));
    assert_eq!(k.problems.len(), 1);
    assert_eq!(k.problems[0].track, "sour");
    assert!(!k.time.is_empty());
    // a render with stems lists the key problems and names its file
    let out = e.run("render all nomp3 stems");
    let at = out.iter().position(|l| l == "key problems (1):").unwrap_or_else(|| panic!("{out:?}"));
    assert_eq!(out[at + 1], "  - out of key: bars 1-2: sour: it sounds C#, not in C minor (40% of its tones); use another sample");
    let k = music_model::render_check::KeyCheck::load(&key_file(&e)).unwrap();
    assert_eq!((k.first, k.last, k.mix.as_str()), (1, 8, "t_all.wav"));
}

#[test]
fn done_stops_until_the_key_is_checked_and_while_a_key_problem_is_left() {
    let mut e = song_with_sour_track();
    // nothing measured since the clips went in
    let text = e.fails("done \"built\"", "key not checked since this turn's changes to kick, sour (bars 1-2): send levels all (or measure all), then done");
    assert!(!text.contains("out of key"), "{text}");
    e.fails("done \"built\"", "the song has not changed since done stopped");
    e.run("track set kick vol=-1");
    let out = e.run("done \"built\"");
    assert!(out.iter().any(|l| l.starts_with("still unresolved: key not checked since")), "{out:?}");

    // the next turn changes the sour track and measures: the key problem stops done once
    e.run("clip set sour 1 transpose=1");
    e.run("measure all");
    let text = e.fails("done \"moved\"", "out of key: bars 1-2: sour: it sounds C#, not in C minor");
    assert!(!text.contains("key not checked"), "{text}");
    e.fails("done \"moved\"", "the song has not changed since done stopped for these");
    e.run("track set kick vol=-1.5");
    let out = e.run("done \"moved\"");
    assert!(out[0].starts_with("turn done:"), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("still unresolved: out of key: bars 1-2: sour")), "{out:?}");

    // a change after the measure: the check is old again. One second apart, as the log counts
    e.run("measure all");
    std::thread::sleep(std::time::Duration::from_millis(1100));
    e.run("clip set sour 1 transpose=2");
    e.fails("done \"again\"", "key not checked since this turn's changes to sour (bars 1-2)");
    e.run("track set kick vol=-2");
    e.run("done \"again\"");

    // a check of other bars does not cover the track
    e.run("clip set sour 1 transpose=0");
    e.run("measure 5-8");
    e.fails("done \"part\"", "key not checked since this turn's changes to sour (bars 1-2)");
    e.run("track set kick vol=-3");
    e.run("done \"part\"");

    // a turn that changes no pitch is not asked for anything, and one that changes only the
    // kick is not told about the sour track
    e.run("track set sour vol=-3");
    let out = e.run("done \"level\"");
    assert!(out[0].starts_with("turn done:") && !out.iter().any(|l| l.contains("unresolved")), "{out:?}");
    e.run("clip set kick 1 transpose=1");
    e.run("measure all");
    let out = e.run("done \"kick\"");
    assert!(out[0].starts_with("turn done:") && !out.iter().any(|l| l.contains("unresolved")), "{out:?}");
}

/// A stop for a missing render or key check is met by the render alone: the song needn't change.
#[test]
fn done_after_a_stop_for_a_check_goes_through_once_the_check_ran() {
    let mut e = song_with_sour_track();
    e.run("measure all");
    e.fails("done \"built\"", "out of key");
    e.run("track set sour vol=-1");
    e.run("done \"built\"");
    e.run("clip pad 3-4 pad");
    e.fails("done \"pad\"", "no stems newer than this turn's changes: send levels all");
    e.fails("done \"pad\"", "the song has not changed since done stopped for these");
    e.run("render all nomp3 stems");
    // the stand-in renderer writes no stems: an empty stems folder beside the mix
    std::fs::create_dir_all(e.s.layout().outputs.join(music_model::layout::MEASURED_RENDERS).join("t_all_stems")).unwrap();
    let out = e.run("done \"pad\"");
    assert!(out[0].starts_with("turn done:") && !out.iter().any(|l| l.contains("unresolved")), "{out:?}");
}

#[test]
fn done_lists_the_notes_a_turn_left_outside_the_key() {
    let mut e = T::new("outsidedone").basic(8);
    e.run("fx pad add eq lowcut 120Hz");
    e.run("clip pad 1-2 pad notes=\"1 . n3 . | 5 . . .\"");
    e.run("measure all");
    let text = e.fails("done \"line\"", "notes outside the key: bars 1-2: pad: E1 at 1:3 in the clip at bar 1 is not in C minor");
    assert!(text.contains("roll pad 1 ...") && text.contains("keep them if they are meant"), "{text}");
    e.run("track set pad vol=-1");
    let out = e.run("done \"line\"");
    assert!(out.iter().any(|l| l.starts_with("still unresolved: notes outside the key: bars 1-2: pad")), "{out:?}");
    // the next turn writes other notes outside the key and means them: the done after the stop
    // goes through with nothing changed, and still names them
    e.run("clip set pad 1 notes=\"1 . n6 . | 5 . . .\"");
    e.run("measure all");
    e.fails("done \"meant\"", "notes outside the key: bars 1-2: pad");
    let out = e.run("done \"meant\"");
    assert!(out[0].starts_with("turn done:") && out.iter().any(|l| l.starts_with("still unresolved: notes outside the key: bars 1-2: pad")), "{out:?}");
    // fixed notes leave nothing
    e.run("clip set pad 1 notes=\"1 . 3 . | 5 . . .\"");
    e.run("measure all");
    let out = e.run("done \"fixed\"");
    assert!(out[0].starts_with("turn done:") && !out.iter().any(|l| l.contains("unresolved")), "{out:?}");
}

#[test]
fn a_track_raw_on_purpose_is_left_out_and_shows_in_its_line() {
    let mut e = song_with_raw_track();
    e.run("track set pad raw=\"lo-fi, left dry on purpose\"");
    assert!(e.run("track pad").iter().any(|l| l.contains("raw on purpose: lo-fi")));
    assert!(e.song().tracks.iter().any(|t| t.name == "pad" && t.raw == "lo-fi, left dry on purpose"));
    e.run("track set pad raw=none");
    assert!(e.song().tracks.iter().any(|t| t.name == "pad" && t.raw.is_empty()));
}

#[test]
fn a_small_edit_on_an_old_song_is_not_stopped() {
    let mut e = song_with_raw_track();
    // the song is old: a turn built it and finished
    e.fails("done \"built\"", "no render of the whole song");
    e.run("track set kick vol=-1");
    e.run("done \"built\"");
    // make the hat quieter: no new sound, no render, nothing to do
    e.run("track set pad vol=-3");
    let out = e.run("done \"pad down\"");
    assert!(out[0].starts_with("turn done:") && !out.iter().any(|l| l.contains("unresolved")), "{out:?}");
}

#[test]
fn the_user_is_never_stopped_and_job_is_checked() {
    let mut e = T::who("rawuser", "user").basic(8);
    e.run("clip pad 1 pad");
    assert!(e.run("done \"mine\"")[0].starts_with("turn done:"));
    e.fails("track set pad job=nonsense", "job 'nonsense'");
    e.run("track set pad job=vocal");
    assert!(e.song().tracks.iter().any(|t| t.name == "pad" && t.job == "vocal"));
}

#[test]
fn settings_and_song_folders() {
    let d = temp_dir("settings");
    std::fs::create_dir_all(d.join("songsA")).unwrap();
    std::fs::create_dir_all(d.join("songsB")).unwrap();
    let f = d.join("settings.toml");
    std::fs::write(&f, "tools = \"tools\"\nsample_folders = [\"E:/s\"]\nsong_folders = [\"songsA\", \"songsB\"]\n").unwrap();
    let st = settings::load(Some(&f)).unwrap();
    let canon = |p: PathBuf| music_model::paths::resolve(&p);
    assert_eq!(st.tools, canon(d.join("tools")));
    assert_eq!(st.song_folders, vec![canon(d.join("songsA")), canon(d.join("songsB"))]);
    assert!(st.sample_folders == vec![PathBuf::from("E:/s")] && st.plugin_folders.is_empty() && st.file.as_deref() == Some(f.as_path()));
    assert_eq!(st.reports, st.code.join("reports").join("daw"));
    assert!(st.mcp_port == 7391 && st.dumps().contains("# mcp_port = 7391"));
    std::fs::write(&f, "mcp_port = 7400\n").unwrap();
    let st = settings::load(Some(&f)).unwrap();
    assert!(st.mcp_port == 7400 && st.dumps().contains("\nmcp_port = 7400"));
    for bad in ["0", "70000", "\"7391\"", "true"] {
        std::fs::write(&f, format!("mcp_port = {bad}\n")).unwrap();
        assert!(settings::load(Some(&f)).err().unwrap().contains("mcp_port"), "mcp_port = {bad} must fail");
    }
    // the tables the editor's settings window writes (docs/app_shell.md, part 8) are not unknown
    std::fs::write(&f, "playback = \"rust\"\n[audio]\noutput = \"Speakers\"\n[agent]\nuse = \"claude\"\n[agent.claude]\nauth = \"key\"\n[versions]\ngit = true\n").unwrap();
    settings::load(Some(&f)).unwrap();
    std::fs::write(&f, "tools = \"x\"\nsongs = \"y\"\n").unwrap();
    assert!(settings::load(Some(&f)).err().unwrap().contains("unknown setting songs"));
    let none = settings::load(Some(&d.join("missing.toml"))).unwrap();
    assert!(none.file.is_none() && none.song_folders == vec![none.code.join("tools").join("music").join("songs")]);
    let mut st = settings::load(Some(&d.join("missing.toml"))).unwrap();
    st.song_folders = vec![d.join("songsA"), d.join("songsB")];
    let env = Env::new(st);
    std::fs::write(d.join("songsB").join("x.song.toml"), "").unwrap();
    assert_eq!(env.song_path("x"), d.join("songsB").join("x.song.toml"));
    assert_eq!(env.song_path("y"), d.join("songsA").join("y.song.toml"));
    let _ = std::fs::remove_dir_all(&d);
}

// ---------------------------------------------------------------- test_daw.py: the song file
const BASE: &str = r#"
[song]
name = "t"
genre = "riddim"
bpm = 120.0
key = "C minor"
bars = 8
sections = [ { name = "a", bars = [1, 4] }, { name = "b", bars = [5, 8] } ]

[samples.hit]
from = "hit.wav"
edits = ["trim 0 1b"]

[samples.tone]
from = "tone.wav"
edits = []

[[tracks]]
name = "kick"
group = "drums"

[[tracks]]
name = "drums"
kind = "group"
sends = { verb = -6.0 }

[[tracks]]
name = "pad"
sidechain = { from = "kick", depth_db = 12.0 }

[[tracks]]
name = "verb"
kind = "return"
fx = ["reverb wet=100%"]

[[clips]]
track = "kick"
bars = [1, 8]
sample = "hit"
loop = true

[[clips]]
track = "pad"
bars = [1, 8]
sample = "tone"
loop = true
"#;

fn make_song() -> Song {
    Song::loads(BASE, None).unwrap()
}

fn raises<T: std::fmt::Debug>(r: Result<T, String>, m: &str) {
    match r {
        Ok(x) => panic!("no error (expected '{m}'): {x:?}"),
        Err(e) => assert!(e.contains(m), "error '{e}' lacks '{m}'"),
    }
}

#[test]
fn song_keys() {
    let mut s = make_song();
    raises(Song::loads(&s.dumps().replace("bpm = 120.0", "bpm = 120.0\ntempo = 3"), None), "unknown key tempo");
    raises(Song::loads(&s.dumps().replacen("loop = true", "loop = true\nwobble = 1", 1), None), "unknown key wobble");
    let mut t = music_model::song::Track::new("x");
    t.group = "pad".into();
    raises(s.add_track(t), "not a group track");
    raises(s.add_clip(Clip::new("pad", [7, 9], "tone")), "run past");
    let mut t = music_model::song::Track::new("y");
    t.fx = vec!["eq bell 1kHz 20dB".into()];
    raises(s.add_track(t), "outside");
    raises(s.set_sample("bad", "x.wav", vec!["stretch fast".into()]), "not a number");
    raises(
        s.set_automation("pad", "cutoff", vec![music_model::song::AutoPoint::line(music_model::song::Num::i(1), music_model::song::Num::i(1))], Some(music_model::song::FxRef::N(1))),
        "fx 1",
    );
    raises(s.remove_track("kick", false), "clips");
    let n = s.tracks.len();
    let mut t = music_model::song::Track::new("z");
    t.sends.insert("nowhere".into(), music_model::song::Num::f(-3.0));
    assert!(s.add_track(t).is_err());
    assert_eq!(s.tracks.len(), n, "a failed add must leave the song unchanged");
}

#[test]
fn round_trip_stable() {
    let mut s = make_song();
    let a = s.dumps();
    let b = Song::loads(&a, None).unwrap().dumps();
    assert_eq!(a, b, "dumps -> loads -> dumps changed the text");
    s.set_track("pad", |t| t.volume_db = music_model::song::Num::f(-3.0)).unwrap();
    let old: Vec<&str> = a.lines().collect();
    let new = s.dumps();
    let diff: Vec<&str> = new.lines().filter(|l| !old.contains(l)).collect();
    assert_eq!(diff, ["volume_db = -3.0"], "one change gave a diff of {diff:?}");
}

#[test]
fn track_mute_and_unmute_take_the_track_after_them() {
    let mut e = T::new("trackmute").basic(8);
    let out = e.run("track mute kick");
    assert!(out[0].contains("muted"), "{out:?}");
    assert!(e.song().track("kick").unwrap().mute);
    e.run("track unmute kick");
    assert!(!e.song().track("kick").unwrap().mute);
    // the old forms still work
    e.run("track set kick mute");
    assert!(e.song().track("kick").unwrap().mute);
    e.run("track kick unmute");
    assert!(!e.song().track("kick").unwrap().mute);
    // the error names the right form, not "add it with: track add unmute"
    assert!(e.fails("track mute", "track mute <track>").contains("needs a track name"));
    assert!(e.fails("track unmute nosuch", "no track 'nosuch'").contains("tracks:"));
    // a track called mute keeps the name unless a track follows
    e.run("track add mute");
    e.run("track mute kick");
    assert!(e.song().track("kick").unwrap().mute && !e.song().track("mute").unwrap().mute);
    assert!(e.run("track mute")[0].starts_with("mute:"));
    e.run("track mute vol=-4");
    assert_eq!(e.song().track("mute").unwrap().volume_db.v, -4.0);
}

#[test]
fn a_second_eq_filter_in_one_effect_says_to_add_another_eq() {
    let mut e = T::new("eqtwo").basic(8);
    let err = e.fails("fx bass_a add eq lowcut 200Hz highcut 5kHz", "'highcut' is a second mode");
    assert!(err.contains("Add another eq for it: eq highcut 5kHz"), "{err}");
    e.run("fx bass_a add eq lowcut 200Hz");
    e.run("fx bass_a add eq highcut 5kHz");
    assert_eq!(e.song().track("bass_a").unwrap().fx.len(), 2);
    // a wrong number still reads as before
    e.fails("fx bass_a add eq bell 400Hz loud", "gain: can't read 'loud'");
}

#[test]
fn clip_mute_and_track_color() {
    let mut e = T::new("mutecolor").basic(8);
    e.run("clip pad 1-2 pad");
    e.run("clip pad 3-4 pad mute");
    let cs = e.clips("pad");
    assert_eq!((cs[0].mute, cs[1].mute), (false, true));
    let text = e.text().unwrap();
    assert_eq!(text.matches("mute = true").count(), 1, "only the muted clip writes mute:\n{text}");
    let out = e.run("clip set pad 1 mute");
    assert!(out[0].ends_with("muted"), "{out:?}");
    e.run("clip set pad 3 unmute");
    let cs = e.clips("pad");
    assert_eq!((cs[0].mute, cs[1].mute), (true, false));
    // a split keeps the mute on both halves; a copy keeps it
    e.run("clip split pad 2:1");
    assert!(e.clips("pad").iter().filter(|c| c.bars[0] <= 2).all(|c| c.mute));
    e.run("clip copy pad 1 to 5");
    assert!(e.clips("pad").iter().find(|c| c.bars[0] == 5).unwrap().mute);
    // track color: written after mute, cleared by none, checked
    let out = e.run("track set kick color=#E0703A");
    assert!(out[0].contains("color #e0703a"), "{out:?}");
    assert!(e.text().unwrap().contains("name = \"kick\"\ncolor = \"#e0703a\""));
    e.fails("track set kick color=red", "use #rrggbb");
    e.fails("track set kick color=#12345", "use #rrggbb");
    // the agent sees both in changes
    let mut user = e.other("user");
    u(&mut user, "track set kick color=#336699");
    u(&mut user, "clip set pad 3 mute");
    let out = e.run("changes");
    assert!(out.iter().any(|l| l.contains("kick color #e0703a -> #336699")), "{out:?}");
    assert!(out.iter().any(|l| l.contains("pad clip in bar 3: muted")), "{out:?}");
    e.run("track set kick color=none");
    assert!(!e.text().unwrap().contains("color ="));
    // a song file with them reads back byte for byte
    let s = e.song();
    assert_eq!(s.dumps(), e.text().unwrap());
    // a broken value in the file is an error with its place
    let bad = e.text().unwrap().replacen("mute = true", "mute = 1", 1);
    assert!(Song::loads(&bad, None).unwrap_err().contains("mute"));
}
// roll note tools: each one command, one undo step
#[test]
fn roll_note_tools() {
    let mut e = T::new("rolltools").basic(8);
    e.run("clip pad 1-2 bass notes \"1 . . - | 1 . . .\"");
    let rows = |e: &mut T| -> Vec<String> {
        let out = e.run("roll pad 1");
        out[1..].iter().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect()
    };
    let text = |e: &T| e.clips("pad")[0].notes.clone().unwrap();
    e.run("roll pad 1 remove all");
    // chop: equal parts, and by the grid
    e.run("roll pad 1 add 1:1 C1 len=2");
    e.run("roll pad 1 chop all parts=4");
    assert_eq!(rows(&mut e), ["1 1:1 0.5 beats 1 C1", "2 1:1.5 0.5 beats 1 C1", "3 1:2 0.5 beats 1 C1", "4 1:2.5 0.5 beats 1 C1"]);
    e.run("undo");
    assert_eq!(rows(&mut e), ["1 1:1 2 beats 1 C1"]);
    e.run("roll pad 1 chop all grid=1/4");
    assert_eq!(rows(&mut e).len(), 2);
    e.fails("roll pad 1 chop all grid=1/8 parts=3", "not both");
    e.fails("roll pad 1 chop all parts=1", "outside 2 .. 64");
    e.run("roll pad 1 remove all");
    // chord for arp and strum: C1 D#1 G1 for 2 beats
    e.run("roll pad 1 add 1:1 C1,D#1,G1 len=2");
    e.run("roll pad 1 arp all dir=up rate=1/8");
    let r = rows(&mut e);
    assert_eq!(r.len(), 4);
    assert_eq!(r.iter().map(|l| l.split(' ').last().unwrap().to_string()).collect::<Vec<_>>(), ["C1", "D#1", "G1", "C1"]);
    e.run("undo");
    e.run("roll pad 1 arp all dir=updown rate=1/8");
    let r = rows(&mut e);
    assert_eq!(r.iter().map(|l| l.split(' ').last().unwrap().to_string()).collect::<Vec<_>>(), ["C1", "D#1", "G1", "D#1"]);
    e.run("undo");
    e.run("roll pad 1 arp all dir=down rate=1/4");
    assert_eq!(rows(&mut e).iter().map(|l| l.split(' ').last().unwrap().to_string()).collect::<Vec<_>>(), ["G1", "D#1"]);
    e.run("undo");
    // random: the same seed gives the same notes, another seed can differ
    e.run("roll pad 1 arp all dir=random rate=1/16 seed=5");
    let a = text(&e);
    e.run("undo");
    e.run("roll pad 1 arp all dir=random rate=1/16 seed=5");
    assert_eq!(a, text(&e));
    e.run("undo");
    e.fails("roll pad 1 arp all dir=sideways", "dir 'sideways'");
    // strum: low to high, ends kept
    e.run("roll pad 1 strum all by=0.25");
    assert_eq!(rows(&mut e), ["1 1:1 2 beats 1 C1", "2 1:1.25 1.75 beats 3 D#1", "3 1:1.5 1.5 beats 5 G1"].map(String::from));
    e.run("undo");
    e.run("roll pad 1 strum all by=0.25 dir=down");
    assert_eq!(rows(&mut e), ["1 1:1 2 beats 5 G1", "2 1:1.25 1.75 beats 3 D#1", "3 1:1.5 1.5 beats 1 C1"].map(String::from));
    e.run("undo");
    e.fails("roll pad 1 strum all by=1", "longer than a chord note");
    // legato: each note runs to the next start
    e.run("roll pad 1 remove all");
    e.run("roll pad 1 add 1:1 C1 len=0.5");
    e.run("roll pad 1 add 1:3 D#1 len=0.5");
    e.run("roll pad 1 legato all");
    assert_eq!(rows(&mut e), ["1 1:1 2 beats 1 C1", "2 1:3 0.5 beats 3 D#1"]);
    // humanize: repeatable, stored in the note text, one undo step
    e.run("roll pad 1 humanize all time=0.0625 vel=20 seed=9");
    let h = text(&e);
    assert!(h.contains('v'), "{h}");
    e.run("undo");
    e.run("roll pad 1 humanize all time=0.0625 vel=20 seed=9");
    assert_eq!(h, text(&e));
    e.run("undo");
    e.fails("roll pad 1 humanize all time=0 vel=0", "above 0");
    // transpose
    e.run("roll pad 1 transpose all pitch=2 oct=1");
    assert_eq!(rows(&mut e), ["1 1:1 2 beats 2' D2", "2 1:3 0.5 beats 4' F2"].map(String::from));
    e.fails("roll pad 1 transpose all", "transpose");
    e.fails("roll pad 1 transpose all oct=10", "MIDI range");
    // flip in pitch and time
    e.run("roll pad 1 flip all time");
    let r = rows(&mut e);
    assert_eq!(r, ["1 1:1 0.5 beats 4' F2", "2 1:1.5 2 beats 2' D2"]);
    e.run("roll pad 1 flip all pitch");
    assert_eq!(rows(&mut e), ["1 1:1 0.5 beats 2' D2", "2 1:1.5 2 beats 4' F2"]);
    e.fails("roll pad 1 flip all sideways", "pitch or time");
    e.fails("roll pad 1 flip all", "flip");
}

// ---------------------------------------------------------------- roll: a note clip's notes
#[test]
fn roll_lists_and_edits_notes() {
    let mut e = T::new("roll").basic(8);
    e.run("clip pad 1-2 bass notes \"1 . . - | 3 . 5, .\"");
    let notes = |e: &T| e.clips("pad")[0].notes.clone().unwrap();
    let out = e.run("roll pad 1");
    assert_eq!(out[0], "clip [0] on pad: 3 notes, 2 bars of note text repeated over 8 beats, key C minor, octave 1");
    assert_eq!(out[1].split_whitespace().collect::<Vec<_>>(), ["1", "1:1", "3", "beats", "1", "C1"]);
    assert_eq!(out[3].split_whitespace().collect::<Vec<_>>(), ["3", "2:3", "2", "beats", "5,", "G0"]);
    // add a note in the rest: D#1 is the 3rd of C minor
    let out = e.run("roll pad 1 add 1:4 D#1 len=1");
    assert_eq!(out, ["clip [0] on pad: added D#1 at 1:4 (1 beat); 4 notes"]);
    assert_eq!(notes(&e), "1 . . 3 | 3 5,");
    e.run("roll pad 1 set 2 vel=90");
    assert_eq!(notes(&e), "1 . . 3v90 | 3 5,");
    // C#1 is not in the key: written b2
    e.run("roll pad 1 move 1 pitch=1");
    assert_eq!(notes(&e), "b2 . . 3v90 | 3 5,");
    e.run("roll pad 1 set 4 mute slide");
    assert_eq!(notes(&e), "b2 . . 3v90 | 3 ~5,m");
    e.run("roll pad 1 set 1,2 vel=100,80");
    assert_eq!(notes(&e), "b2v100 . . 3v80 | 3 ~5,m");
    e.run("roll pad 1 set 4 unmute noslide");
    e.run("roll pad 1 remove 3-4");
    assert_eq!(notes(&e), "b2v100 . . 3v80 | -");
    // a chord takes voices
    e.run("roll pad 1 add 2:1 C1,D#1,G1 len=2");
    let r = music_model::roll::parse(&notes(&e)).unwrap();
    assert_eq!(r.notes.len(), 5);
    assert_eq!(notes(&e).matches(';').count(), 2, "{}", notes(&e));
    // slice, quantize, copy
    e.run("roll pad 1 slice 1 1:2");
    assert!(notes(&e).starts_with("b2v100 b2v100 . 3v80 |"), "{}", notes(&e));
    e.run("roll pad 1 remove all");
    e.run("roll pad 1 add 1:1.25 C1 len=2");
    e.run("roll pad 1 quantize all grid=1/4");
    assert_eq!(notes(&e), "1 - | -");
    e.run("roll pad 1 copy 1 by=4 pitch=12");
    assert_eq!(notes(&e), "1 - | 1' -");
    // undo takes one roll edit back
    e.run("undo");
    assert_eq!(notes(&e), "1 - | -");
    // errors leave the song as it was
    e.fails("roll pad 1 add 3:1 C1", "would end after the clip");
    e.fails("roll pad 1 add 1:1.1 C1", "1/48-beat grid");
    e.fails("roll pad 1 add 1:1 H1", "note 'H1'");
    e.fails("roll pad 1 set 9 vel=90", "no note 9");
    e.fails("roll pad 1 set 1 vel=0", "velocity runs 1 to 127");
    e.fails("roll pad 1 move 1 by=-1", "before the clip");
    e.fails("roll pad 1 dance", "unknown roll action");
    e.fails("roll pad 1 add 1:1 C1 by=2", "add takes no by=");
    e.run("pattern kick 1 hit \"x - - -\"");
    e.fails("roll kick 1", "audio clip");
    e.fails("roll pad 5", "no pad clip starts at bar 5");
}

// notes outside the clip's key are written, and the reply says which and where
#[test]
fn replies_list_the_notes_outside_the_key() {
    let mut e = T::new("outside").basic(8);
    // all in C minor: no extra line
    let out = e.run("clip pad 1-2 bass notes \"1 . . - | 3 . 5, .\"");
    assert_eq!(out.len(), 2, "{out:?}");
    // #4 is F#, n3 is E: neither is in C minor
    let out = e.run("clip pad 3-4 bass notes \"1 #4 . - | n3 . 5 .\" octave=2");
    assert_eq!(out.last().unwrap(), "  outside C minor: F#2 at 1:2, E2 at 2:1");
    assert_eq!(e.clips("pad")[1].notes.as_deref(), Some("1 #4 . - | n3 . 5 ."));
    // clip set: new notes, and the same notes read in another key
    let out = e.run("clip set pad 1 notes=\"1 b2 . -\"");
    assert_eq!(out.last().unwrap(), "  outside C minor: C#1 at 1:2");
    let out = e.run("clip set pad 1 notes=\"1 b3 . -\"");
    assert_eq!(out.len(), 1, "{out:?}");
    let out = e.run("clip set pad 1 key=\"C major\"");
    assert_eq!(out.last().unwrap(), "  outside C major: D#1 at 1:2");
    e.run("clip set pad 1 key=none");
    // a change that sets no pitch says nothing
    let out = e.run("clip set pad 3 gain=-3");
    assert_eq!(out.len(), 1, "{out:?}");
    // roll: add, move, set note=, transpose and flip say it; the note still goes in
    let out = e.run("roll pad 1 add 1:4 F#1 len=1");
    assert_eq!(out, ["clip [0] on pad: added F#1 at 1:4 (1 beat); 3 notes", "  outside C minor: F#1 at 1:4"]);
    let out = e.run("roll pad 1 move 3 pitch=1");
    assert_eq!(out.len(), 1, "G1 is in the key: {out:?}");
    let out = e.run("roll pad 1 set 3 note=A1");
    assert_eq!(out[1], "  outside C minor: A1 at 1:4");
    let out = e.run("roll pad 1 set 3 vel=90");
    assert_eq!(out.len(), 1, "no pitch was set: {out:?}");
    let out = e.run("roll pad 1 transpose 3 pitch=-2");
    assert_eq!(out.len(), 1, "G1 is in the key: {out:?}");
    let out = e.run("roll pad 1 transpose all pitch=1");
    assert_eq!(out[1], "  outside C minor: C#1 at 1:1, E1 at 1:2");
    // a muted note does not sound, so it is not listed
    e.run("roll pad 1 set 1 mute");
    let out = e.run("roll pad 1 transpose 3 oct=1");
    assert_eq!(out[1], "  outside C minor: E1 at 1:2");
    // a pattern's notes read against the song key
    e.run("pattern new verse bars=1");
    let out = e.run("pattern notes verse pad sample=bass \"1 . b5 .\" octave=2");
    assert_eq!(out.last().unwrap(), "  outside C minor: F#2 at 1:3");
    let out = e.run("pattern notes verse pad \"1 . 5 .\"");
    assert_eq!(out.len(), 1, "{out:?}");
    let out = e.run("roll pad pattern:verse add 1:2 A2 len=1");
    assert_eq!(out[1], "  outside C minor: A2 at 1:2");
}

#[test]
fn roll_bend_sets_the_clip_pitch_bend_one_change_each() {
    let mut e = T::new("roll_bend").basic(8);
    e.run("clip pad 1-2 bass notes \"1 . . - | 3 . 5, .\"");
    let bend = |e: &T| e.clips("pad")[0].bend.iter().map(|p| (p.beat.v, p.semis.v, p.shape)).collect::<Vec<_>>();
    use music_model::song::{Bend, Num};
    let before = e.text().unwrap();
    assert!(!before.contains("\nbend"), "{before}");
    assert_eq!(e.run("roll pad 1 bend"), ["clip [0] on pad: pitch bend, 0 points, range 2 semitones each way"]);
    assert_eq!(e.run("roll pad 1 bend add 1:1 0"), ["clip [0] on pad: bend point at 1:1 (0 semitones); 1 bend point"]);
    e.run("roll pad 1 bend add 2:1 2 curve=-0.5");
    e.run("roll pad 1 bend add 1:3 -1.5 hold");
    assert_eq!(bend(&e), [(0.0, 0.0, Bend::Line), (2.0, -1.5, Bend::Hold), (4.0, 2.0, Bend::Curve(Num::f(-0.5)))]);
    assert!(e.text().unwrap().contains("bend = [[0.0, 0.0], [2.0, -1.5, \"hold\"], [4.0, 2.0, -0.5]]\n"), "{}", e.text().unwrap());
    let out = e.run("roll pad 1 bend");
    assert_eq!(out[0], "clip [0] on pad: pitch bend, 3 points, range 2 semitones each way");
    assert_eq!(out[2].split_whitespace().collect::<Vec<_>>(), ["2", "1:3", "-1.5", "semitones,", "hold"]);
    // a point at the same place is replaced; set moves and reshapes one
    e.run("roll pad 1 bend add 1:3 -1");
    assert_eq!(bend(&e)[1], (2.0, -1.0, Bend::Line));
    e.run("roll pad 1 bend set 2 at=1:4.5 to=1 curve=0.25");
    assert_eq!(bend(&e)[1], (3.5, 1.0, Bend::Curve(Num::f(0.25))));
    e.run("roll pad 1 bend set 2 line");
    assert_eq!(bend(&e)[1].2, Bend::Line);
    // range: wider lets bigger bends in; narrower than a point is an error
    e.fails("roll pad 1 bend add 2:2 7", "at most each way");
    e.run("roll pad 1 bend range=12");
    e.run("roll pad 1 bend add 2:2 7");
    assert!(e.text().unwrap().contains("bend_range = 12\n"));
    e.fails("roll pad 1 bend range=2", "range=2 is too small");
    e.run("roll pad 1 bend remove 4");
    e.run("roll pad 1 bend range=2");
    // undo takes one bend edit back
    e.run("undo");
    assert_eq!(e.clips("pad")[0].bend_range, 12);
    // points sets the whole curve, in beats from the clip start
    e.run("roll pad 1 bend points 0,0 1.25,2,hold 3,-2,0.5 5,0");
    assert_eq!(bend(&e), [(0.0, 0.0, Bend::Line), (1.25, 2.0, Bend::Hold), (3.0, -2.0, Bend::Curve(Num::f(0.5))), (5.0, 0.0, Bend::Line)]);
    e.run("roll pad 1 bend remove 1,2");
    assert_eq!(bend(&e).len(), 2);
    e.run("roll pad 1 bend clear");
    e.run("roll pad 1 bend range=2");
    assert_eq!(e.text().unwrap(), before, "no bend and the default range write the clip as before");
    // errors leave the song as it was
    e.fails("roll pad 1 bend points 2,0 1,0", "beat order");
    e.fails("roll pad 1 bend points 1", "write <beat>,<semitones>");
    e.fails("roll pad 1 bend add 1:1 0 curve=2", "outside");
    e.fails("roll pad 1 bend add 1:1 0 curve=0.5 hold", "one of curve=, line or hold");
    e.fails("roll pad 1 bend set 1 to=0", "1 to 0");
    e.fails("roll pad 1 bend remove 1", "no bend points");
    e.fails("roll pad 1 bend wiggle", "unknown bend action");
    e.fails("roll pad 1 bend range=0", "outside");
    e.fails("roll pad 1 bend range=2.5", "whole semitones");
    e.fails("roll pad 1 bend clear vel=3", "unknown option 'vel='");
}

#[test]
fn roll_grows_the_note_text_and_splits() {
    let mut e = T::new("roll_grow").basic(8);
    e.run("clip pad 3-6 bass notes \"1 . . .\"");
    let notes = |e: &T| e.clips("pad")[0].notes.clone().unwrap();
    // a note in bar 2 of a 1-bar text: the text repeats to 2 bars first
    e.run("roll pad 3 add 2:1 D#1 len=1");
    assert_eq!(notes(&e), "1 | 1 ; - | 3 - . .");
    e.run("roll pad 3 bars 4");
    assert_eq!(music_model::roll::parse(&notes(&e)).unwrap().bars, 4);
    e.run("roll pad 3 bars 1");
    assert_eq!(notes(&e), "1");
    e.fails("roll pad 3 bars 5", "can't be longer");
    // a split of an edited clip writes out the notes the second part plays
    e.run("roll pad 3 set 1 vel=90");
    e.run("clip split pad 4:3");
    let c = e.clips("pad");
    assert_eq!(c.len(), 2);
    assert_eq!(c[0].notes.as_deref(), Some("1v90"));
    assert_eq!(c[1].notes.as_deref(), Some("1v90 1v90 | . 1v90 | . -"), "{:?}", c[1]);
}

#[test]
fn new_note_marks_round_trip_in_the_song_file() {
    let mut e = T::new("roll_file").basic(8);
    e.run("clip pad 1-2 bass notes \"1v90 . ~5'm - ; n3 . . .\" vel=100");
    let before = e.text().unwrap();
    assert!(before.contains("notes = \"1v90 . ~5'm - ; n3 . . .\""), "{before}");
    let s = e.song();
    std::fs::write(&e.path, s.dumps()).unwrap();
    assert_eq!(e.text().unwrap(), before);
    e.fails("clip pad 3 bass notes \"1 ; 1 | 2\"", "voice 2 has 2 bars; voice 1 has 1");
}

#[test]
fn roll_pan_and_fine_pitch() {
    let mut e = T::new("roll_pan").basic(8);
    e.run("clip pad 1-2 bass notes \"1 . 3 . | 5 . . .\"");
    let notes = |e: &T| e.clips("pad")[0].notes.clone().unwrap();
    // set: one value for all or one per note; 0 writes no mark
    let out = e.run("roll pad 1 set 1,2 pan=-40,25");
    assert_eq!(out, ["clip [0] on pad: set pan on 2 notes; 3 notes"]);
    assert_eq!(notes(&e), "1p-40 3p25 | 5");
    e.run("roll pad 1 set 2,3 fine=15c");
    assert_eq!(notes(&e), "1p-40 3p25c15 | 5c15");
    e.run("roll pad 1 set 1 vel=90 pan=0 fine=-100");
    assert_eq!(notes(&e), "1v90c-100 3p25c15 | 5c15");
    // the list shows them
    let out = e.run("roll pad 1");
    assert!(out[1].ends_with("vel 90 fine -100 cents"), "{out:?}");
    assert!(out[2].ends_with("pan 25 fine +15 cents"), "{out:?}");
    // add takes them; move, copy and slice keep them
    e.run("roll pad 1 add 2:1 C1 len=1 pan=100% fine=+50 mute");
    assert!(notes(&e).contains("1p100c50m"), "{}", notes(&e));
    e.run("roll pad 1 remove 3");
    assert_eq!(notes(&e), "1v90c-100 3p25c15 | 5c15");
    e.run("roll pad 1 slice 1 1:1.5");
    assert_eq!(notes(&e), "1v90c-100 1v90c-100 . . 3p25c15 . . . | 5c15");
    // undo takes one edit back
    e.run("undo");
    assert_eq!(notes(&e), "1v90c-100 3p25c15 | 5c15");
    // errors leave the song as it was
    e.fails("roll pad 1 set 1 pan=101", "pan runs -100 (left) to 100 (right)");
    e.fails("roll pad 1 set 1 fine=-101", "fine pitch runs -100 to 100 cents");
    e.fails("roll pad 1 set 1 pan=left", "pan 'left'");
    e.fails("roll pad 1 set 1,2 pan=1,2,3", "pan= has 3 values for 2 notes");
    e.fails("roll pad 1 quantize all pan=4", "quantize takes no pan=");
    e.fails("clip pad 3 bass notes \"1p200\"", "pan runs -100 to 100");
    assert_eq!(notes(&e), "1v90c-100 3p25c15 | 5c15");
    // the song file reads back byte for byte, and a split writes the marks out
    let s = e.song();
    assert_eq!(s.dumps(), e.text().unwrap());
    e.run("clip split pad 2:1");
    let c = e.clips("pad");
    assert_eq!(c[1].notes.as_deref(), Some("5c15"), "{:?}", c[1]);
}

#[test]
fn clip_stretch_moves_an_edge_and_stretches_the_sample() {
    let mut e = T::new("stretch").basic(8);
    e.run("clip pad 1 pad beats=4 start=0.5");
    // the right edge from 4 beats to 6: the sample plays 1.5 times as long, and so does the
    // part before the clip start
    let out = e.run("clip stretch pad 1 to 2:3");
    let c = e.clips("pad")[0].clone();
    assert_eq!(place(&c), ([1, 2], 1.0, Some(6.0)));
    assert!((c.stretch.v - 1.5).abs() < 1e-9 && (c.start.v - 0.75).abs() < 1e-9, "{c:?}");
    assert!(out[0].contains("stretched 1.5x"), "{out:?}");
    assert!(e.text().unwrap().contains("stretch = 1.5"));
    assert_eq!(c.build_name(), "pad~1500000");
    assert_eq!(music_model::song::stretch_parts("pad~1500000"), ("pad", Some(1.5)));
    assert_eq!(music_model::song::stretch_parts("bass.3~250000"), ("bass.3", Some(0.25)));
    assert_eq!(music_model::song::stretch_parts("bass.3"), ("bass.3", None));
    // one command, one undo step
    e.run("undo");
    let c = e.clips("pad")[0].clone();
    assert!(c.stretch.v == 1.0 && c.start.v == 0.5 && place(&c) == ([1, 1], 1.0, Some(4.0)), "{c:?}");
    e.run("redo");
    // the left edge from 1:1 to 1:3: 6 beats to 4, back to the sample's own length; the end stays
    e.run("clip stretch pad 1 from 1:3");
    let c = e.clips("pad")[0].clone();
    assert_eq!(place(&c), ([1, 2], 3.0, Some(4.0)));
    assert!((c.stretch.v - 1.0).abs() < 1e-9 && (c.start.v - 0.5).abs() < 1e-9, "{c:?}");
    assert!(!e.text().unwrap().contains("stretch ="));
    // a bar-long clip stays bar-long when its end lands on a bar line
    e.run("clip kick 3 hit");
    e.run("clip stretch kick 3 to 5");
    let k = e.clips("kick")[0].clone();
    assert!(place(&k) == ([3, 4], 1.0, None) && (k.stretch.v - 2.0).abs() < 1e-9, "{k:?}");
    e.fails("clip stretch pad 1:3 to 9", "a clip stretches 0.25 to 4 times");
    e.fails("clip stretch pad 1:3 from 2:3", "end before it starts");
    e.fails("clip stretch pad 1:3 to 2:3", "already ends at 2:3");
    e.fails("clip stretch pad 1:3 by 2", "clip stretch <track>");
    e.fails("clip stretch pad 7 to 8", "no pad clip starts at 7");
    e.run("clip bass_a 7 bass notes \"1 . . .\"");
    e.fails("clip stretch bass_a 7 to 8", "stretch is for audio clips");
}

fn warp_marks(c: &Clip) -> Vec<(f64, f64)> {
    c.warp_markers.iter().map(|m| (m.sample.v, m.beat.v)).collect()
}

#[test]
fn clip_warp_turns_on_and_off_and_keeps_what_the_clip_plays() {
    let mut e = T::new("warp_on").basic(8);
    e.run("clip pad 1 pad beats=4 start=0.5");
    let before = e.text().unwrap();
    assert!(!before.contains("warp ="), "{before}");
    let out = e.run("clip warp pad 1 on");
    assert!(out[0].contains("warp on at 120 bpm, 0 markers"), "{out:?}");
    let c = e.clips("pad")[0].clone();
    assert!(c.warp && c.warp_bpm.v == 120.0 && c.start.v == 0.5, "{c:?}");
    assert!(e.text().unwrap().contains("warp = true"));
    // one command, one undo step: the song text is back byte for byte
    e.run("undo");
    assert_eq!(e.text().unwrap(), before);
    e.run("redo");
    e.run("clip warp pad 1 bpm 140");
    assert_eq!(e.clips("pad")[0].warp_bpm.v, 140.0);
    // off keeps the tempo so on brings the warp back
    e.run("clip warp pad 1 off");
    let c = e.clips("pad")[0].clone();
    assert!(!c.warp && c.warp_bpm.v == 140.0, "{c:?}");
    e.fails("clip warp pad 1 bpm 130", "warp is off");
    e.run("clip warp pad 1 on");
    assert_eq!(e.clips("pad")[0].warp_bpm.v, 140.0);
    e.fails("clip warp pad 1 bpm 5", "");
    e.fails("clip warp pad 7 on", "no pad clip starts at 7");
    e.run("clip bass_a 7 bass notes \"1 . . .\"");
    e.fails("clip warp bass_a 7 on", "warp is for audio clips");
}

#[test]
fn clip_warp_on_turns_stretch_and_pitch_into_tempo_and_transpose() {
    let mut e = T::new("warp_conv").basic(8);
    e.run("clip pad 1 pad beats=4 start=0.5 stretch=2");
    let text = e.text().unwrap().replace("stretch = 2", "stretch = 2
pitch = 12");
    std::fs::write(&e.path, text).unwrap();
    e.s = e.other("claude");
    e.run("clip warp pad 1 on");
    let c = e.clips("pad")[0].clone();
    // twice as long, an octave up (so twice as fast): the sample's tempo is 120 * 2 / 2
    assert!(c.warp && c.stretch.v == 1.0 && c.pitch.v == 0.0 && c.transpose.v == 12.0, "{c:?}");
    assert!((c.warp_bpm.v - 120.0).abs() < 1e-9 && (c.start.v - 0.5).abs() < 1e-9, "{c:?}");
}

#[test]
fn clip_warp_adds_moves_and_removes_markers() {
    let mut e = T::new("warp_marks").basic(8);
    e.run("clip pad 1 pad beats=4 start=0.5");
    e.fails("clip warp pad 1 add 1s 2", "never been warped");
    e.run("clip warp pad 1 on");
    let out = e.run("clip warp pad 1 add 1s 2");
    assert!(out[1].contains("1: 1 s on beat 2"), "{out:?}");
    // 2:1 is song beat 4; the clip starts at bar 1 on map beat 1 (0.5 s), so that is map beat 5
    e.run("clip warp pad 1 add 1.5s 2:1");
    assert_eq!(warp_marks(&e.clips("pad")[0]), vec![(1.0, 2.0), (1.5, 5.0)]);
    let text = e.text().unwrap();
    assert!(text.contains("warp_markers ="), "{text}");
    e.run("undo");
    assert_eq!(warp_marks(&e.clips("pad")[0]), vec![(1.0, 2.0)]);
    e.run("redo");
    e.fails("clip warp pad 1 add 1s 7", "already a marker at 1 s");
    e.run("clip warp pad 1 move 2 4");
    assert_eq!(warp_marks(&e.clips("pad")[0]), vec![(1.0, 2.0), (1.5, 4.0)]);
    e.run("clip warp pad 1 move 2 4.5 sample=1.25s");
    assert_eq!(warp_marks(&e.clips("pad")[0]), vec![(1.0, 2.0), (1.25, 4.5)]);
    let list = e.run("clip warp pad 1");
    assert_eq!(list[1..], ["  1: 1 s on beat 2".to_string(), "  2: 1.25 s on beat 4.5".to_string()], "{list:?}");
    // a marker out of order or stretching too far leaves the clip as it was
    e.fails("clip warp pad 1 move 2 1", "rise");
    e.fails("clip warp pad 1 move 2 300", "more than 16 times");
    assert_eq!(warp_marks(&e.clips("pad")[0]), vec![(1.0, 2.0), (1.25, 4.5)]);
    e.fails("clip warp pad 1 remove 3", "the clip has 2");
    e.run("clip warp pad 1 remove 1");
    assert_eq!(warp_marks(&e.clips("pad")[0]), vec![(1.25, 4.5)]);
    e.run("clip warp pad 1 clear");
    assert!(e.clips("pad")[0].warp_markers.is_empty());
    assert!(!e.text().unwrap().contains("warp_markers"));
}

#[test]
fn clip_warp_detect_marks_each_transient() {
    let mut e = T::new("warp_detect").basic(8);
    e.run("clip pad 1 pad beats=6");
    e.run("clip warp pad 1 on");
    // the fake finds a hit every 0.75 s of the 3 s sample: 1.5, 3 and 4.5 beats at 120 bpm
    e.run("clip warp pad 1 detect");
    assert_eq!(warp_marks(&e.clips("pad")[0]), vec![(0.75, 1.5), (1.5, 3.0), (2.25, 4.5)]);
    // detect replaces the markers in one undo step and reads the beats of the map it replaces
    e.run("clip warp pad 1 move 1 1.25");
    e.run("clip warp pad 1 detect snap=1/4");
    assert_eq!(warp_marks(&e.clips("pad")[0]), vec![(0.75, 1.0), (1.5, 3.0), (2.25, 5.0)]);
    e.run("undo");
    assert_eq!(warp_marks(&e.clips("pad")[0])[0], (0.75, 1.25));
    e.fails("clip warp pad 1 detect snap=bad", "snap 'bad'");
}

#[test]
fn clip_set_transpose_keeps_the_length_and_the_pitch_key_apart() {
    let mut e = T::new("transpose").basic(8);
    e.run("clip pad 1 pad beats=4 transpose=-3.5");
    let c = e.clips("pad")[0].clone();
    assert!(c.transpose.v == -3.5 && c.pitch.v == 0.0, "{c:?}");
    assert!(e.text().unwrap().contains("transpose = -3.5"));
    assert_eq!(c.build_name(), "pad%-3500000");
    e.run("clip set pad 1 transpose=0.25");
    assert_eq!(e.clips("pad")[0].build_name(), "pad%250000");
    e.run("clip set pad 1 transpose=0");
    assert!(!e.text().unwrap().contains("transpose ="));
    e.fails("clip set pad 1 transpose=25", "transpose");
    // a warped clip has one way to change its speed
    e.run("clip warp pad 1 on");
    let text = e.text().unwrap().replace("warp = true", "warp = true
pitch = 2");
    assert!(Song::loads(&text, None).is_err_and(|m| m.to_string().contains("can't also have stretch or pitch")));
}

#[test]
fn a_warped_clip_stretches_splits_and_saves() {
    let mut e = T::new("warp_edit").basic(8);
    e.run("clip pad 1 pad beats=4");
    e.run("clip warp pad 1 on");
    e.run("clip warp pad 1 add 1s 2");
    // twice as long: the map's beats double, the sample tempo halves, the seconds stay
    e.run("clip stretch pad 1 to 3");
    let c = e.clips("pad")[0].clone();
    assert!(c.warp && c.stretch.v == 1.0 && (c.warp_bpm.v - 60.0).abs() < 1e-9, "{c:?}");
    assert_eq!(warp_marks(&c), vec![(1.0, 4.0)]);
    // a split keeps the markers on both pieces and moves the right one's start along the map
    e.run("clip split pad 2:1");
    let on = e.clips("pad");
    assert_eq!(on.len(), 2);
    assert_eq!(warp_marks(&on[0]), warp_marks(&on[1]));
    assert!(on[0].start.v == 0.0 && (on[1].start.v - 1.0).abs() < 1e-9, "{:?}", on[1]);
    // the file reads back to the same text
    let text = e.text().unwrap();
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // a new clip can carry all of it
    e.run("clip pad 5 pad beats=4 warp=128 warp_markers=0.5:2,1:4 transpose=2");
    let c = e.clips("pad").last().unwrap().clone();
    assert!(c.warp && c.warp_bpm.v == 128.0 && c.transpose.v == 2.0, "{c:?}");
    assert_eq!(warp_marks(&c), vec![(0.5, 2.0), (1.0, 4.0)]);
}

#[test]
fn clip_stretch_counts_seconds_across_tempo_changes() {
    // 120 BPM, 60 BPM from bar 3: bar 2 lasts 2 s, bar 3 lasts 4 s
    let mut e = T::new("stretch_tempo").basic(8);
    e.run("tempo 3 60");
    e.run("clip pad 2 pad beats=4");
    // to 3:3: 2 s of bar 2 and 2 s of bar 3, twice the clip's 2 s
    e.run("clip stretch pad 2 to 3:3");
    let c = e.clips("pad")[0].clone();
    assert!(place(&c) == ([2, 3], 1.0, Some(6.0)) && (c.stretch.v - 2.0).abs() < 1e-9, "{c:?}");
    // under 3/4 a bar is 3 beats: from bar 5 to bar 7 is two bars, twice one bar
    e.run("signature 5 3/4");
    e.run("clip kick 5 hit beats=3");
    e.run("clip stretch kick 5 to 7");
    let k = e.clips("kick")[0].clone();
    assert!(place(&k) == ([5, 6], 1.0, Some(6.0)) && (k.stretch.v - 2.0).abs() < 1e-9, "{k:?}");
}

#[test]
fn a_new_clip_takes_a_stretch() {
    let mut e = T::new("stretch_add").basic(4);
    let out = e.run("clip pad 1 pad beats=6 start=0.75 stretch=1.5");
    let c = e.clips("pad")[0].clone();
    assert!((c.stretch.v - 1.5).abs() < 1e-9 && (c.start.v - 0.75).abs() < 1e-9 && place(&c) == ([1, 2], 1.0, Some(6.0)), "{c:?}");
    assert!(out[0].contains("stretched 1.5x"), "{out:?}");
    assert!(e.text().unwrap().contains("stretch = 1.5"));
    e.run("clip kick 3 hit stretch=2x");
    assert!((e.clips("kick")[0].stretch.v - 2.0).abs() < 1e-9);
    e.fails("clip kick 4 hit stretch=5", "stretch");
    e.fails("clip bass_a 4 bass notes \"1 . . .\" stretch=2", "stretch is for audio clips");
}

#[test]
fn clip_stretch_reads_and_checks_the_song_file() {
    let mut e = T::new("stretch_file").basic(4);
    e.run("clip pad 1 pad beats=4");
    let text = e.text().unwrap().replace("sample = \"pad\"\n", "sample = \"pad\"\nstretch = 5\n");
    let err = Song::loads(&text, None).unwrap_err();
    assert!(err.contains("stretch"), "{err}");
    let s = Song::loads(&text.replace("stretch = 5\n", "stretch = 0.5\n"), None).unwrap();
    assert!((s.clips[0].stretch.v - 0.5).abs() < 1e-9);
    assert_eq!(Song::loads(&s.dumps(), None).unwrap().clips[0].stretch.v, 0.5);
}

#[test]
fn clip_pan_and_pitch_read_and_check_the_song_file() {
    let mut e = T::new("pan_pitch_file").basic(4);
    e.run("clip pad 1 pad beats=4");
    let plain = e.text().unwrap();
    assert!(!plain.contains("pan =") && !plain.contains("pitch ="));
    let with = |k: &str, v: &str| plain.replace("sample = \"pad\"
", &format!("sample = \"pad\"
{k} = {v}
"));
    assert!(Song::loads(&with("pan", "2"), None).unwrap_err().contains("pan"));
    assert!(Song::loads(&with("pitch", "25"), None).unwrap_err().contains("pitch"));
    let s = Song::loads(&with("pan", "-0.4").replace("pad\"
pan", "pad\"
pitch = 7
pan"), None).unwrap();
    assert_eq!((s.clips[0].pan.v, s.clips[0].pitch.v), (-0.4, 7.0));
    let back = Song::loads(&s.dumps(), None).unwrap();
    assert_eq!((back.clips[0].pan.v, back.clips[0].pitch.v), (-0.4, 7.0));
    assert_eq!(back.clips[0].build_name(), "pad^7000000");
    assert_eq!(music_model::song::pitch_parts("pad~1500000^-3500000"), ("pad~1500000", Some(-3.5)));
    assert_eq!(music_model::song::pitch_parts("pad.3"), ("pad.3", None));
}

// ---------------------------------------------------------------- patterns under time signatures
fn at(c: &Clip) -> (i64, f64) {
    (c.bars[0], c.beat.v)
}

#[test]
fn one_shot_pattern_follows_the_bar_length() {
    let mut e = T::new("pat_sig_one").basic(8);
    e.run("signature 3 3/4");
    // 3 steps in 3/4 are quarter notes; the text repeats bar by bar
    e.run("pattern kick 3-4 hit \"x x x\"");
    let k: Vec<_> = e.clips("kick").iter().map(|c| (at(c), c.beats.unwrap().v)).collect();
    assert_eq!(k, [((3, 1.0), 1.0), ((3, 2.0), 1.0), ((3, 3.0), 1.0), ((4, 1.0), 1.0), ((4, 2.0), 1.0), ((4, 3.0), 1.0)]);
    // 7/8: seven eighths (7 is allowed here, it is not in 4/4)
    e.run("signature 5 7/8");
    e.run("pattern bass_a 5-6 hit \"x x x x x x x\"");
    let b = e.clips("bass_a");
    assert_eq!(b.len(), 14);
    assert!(b.iter().all(|c| c.beats.unwrap().v == 0.5));
    assert_eq!((at(&b[6]), at(&b[7])), ((5, 4.0), (6, 1.0)));
    // 6/8 spreads 6 steps over 3 beats
    e.run("signature 7 6/8");
    e.run("pattern pad 7 hit \"x - x - x -\"");
    let p: Vec<_> = e.clips("pad").iter().map(|c| (at(c), c.beats.unwrap().v)).collect();
    assert_eq!(p, [((7, 1.0), 0.5), ((7, 2.0), 0.5), ((7, 3.0), 0.5)]);
    e.fails("pattern pad 7 hit \"x x x x x\"", "bar 7, which is 6/8");
}

#[test]
fn one_shot_pattern_across_a_signature_change() {
    let mut e = T::new("pat_sig_across").basic(8);
    e.run("signature 3 3/4");
    e.run("signature 5 4/4");
    // the same 4-step bar lands on 3 beats (0.75 a step) and then on 4 beats (1 a step)
    e.run("pattern kick 3-6 hit \"x - - x\"");
    let k: Vec<_> = e.clips("kick").iter().map(|c| (at(c), c.beats.unwrap().v)).collect();
    assert_eq!(k, [((3, 1.0), 0.75), ((3, 3.25), 0.75), ((4, 1.0), 0.75), ((4, 3.25), 0.75), ((5, 1.0), 1.0), ((5, 4.0), 1.0), ((6, 1.0), 1.0), ((6, 4.0), 1.0)]);
    // step= is a fixed length in beats: a hold crosses the bar line
    e.run("pattern pad 3-4 hit \"x . . . . . . . .\" step=1/4");
    let p: Vec<_> = e.clips("pad").iter().map(|c| (c.bars, c.beat.v, c.beats.unwrap().v)).collect();
    assert_eq!(p, [([3, 4], 1.0, 6.0)]);
}

#[test]
fn four_four_one_shot_is_unchanged() {
    let mut e = T::new("pat_sig_44").basic(8);
    let out = e.run("pattern kick 1-4 hit \"x - x - | x x x x\"");
    assert!(out[0].contains("2-bar pattern, 12 clips (3.0 per bar, 75% of beats sounding)"), "{out:?}");
    e.fails("pattern kick 1-4 hit \"x x x x x x x\"", "7 steps, 1 fewer than 8; a bar needs 1, 2, 3, 4, 6, 8, 12, 16, 24, 48 (or set step=1/16 and any length)");
}

#[test]
fn named_pattern_in_three_four() {
    let mut e = rack("pat_sig_named");
    e.run("signature 3 3/4");
    let out = e.run("pattern new waltz sig=3/4");
    assert!(out[0].contains("1 bar in 3/4, step 1/16"), "{out:?}");
    // 12 sixteenths in a 3/4 bar
    let p = e.song().patterns[0].clone();
    assert_eq!(p.sig, [(3, 4)]);
    assert_eq!(music_model::pattern::layout(&p), [12]);
    e.fails(&format!("pattern row waltz kick sample=hit \"{KICK16}\""), "the row has 16 steps; the pattern has 12");
    e.run("pattern row waltz kick sample=hit \"x - - - x - - - x - - -\"");
    // bar 1 is 4/4, bar 3 is 3/4
    let err = e.fails("pattern place waltz 1", "bar 1 is 4/4 but bar 1 of the pattern is 3/4");
    assert!(err.contains("sig=..."), "{err}");
    e.run("pattern place waltz 3 times=2");
    let k: Vec<_> = e.clips("kick").iter().map(|c| (at(c), c.beats.unwrap().v)).collect();
    assert_eq!(k, [((3, 1.0), 1.0), ((3, 2.0), 1.0), ((3, 3.0), 1.0), ((4, 1.0), 1.0), ((4, 2.0), 1.0), ((4, 3.0), 1.0)]);
    // the file keeps the signature and reads back the same
    let text = e.text().unwrap();
    assert!(text.contains("step = \"1/16\"\nsig = [\"3/4\"]\nplaced = [3, 4]"), "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // a signature change under a placement is refused
    e.fails("signature 4 4/4", "pattern waltz placed at bar 4");
    // sig=4/4 gives the 16-step grid back, hits on the same beats
    e.run("pattern unplace waltz 3");
    e.run("pattern unplace waltz 4");
    e.run("pattern set waltz sig=4/4");
    let p = e.song().patterns[0].clone();
    assert!(p.sig.is_empty());
    assert_eq!(p.rows[0].steps, "x - - - x - - - x - - - - - - -");
}

#[test]
fn named_pattern_in_seven_eight_and_six_eight() {
    let mut e = rack("pat_sig_78");
    e.run("signature 2 7/8");
    e.run("signature 4 6/8");
    // 7/8 at 1/8 is 7 steps; 1/4 does not fit, 1/16 is 14
    e.run("pattern new sev step=1/8 sig=7/8");
    assert_eq!(music_model::pattern::layout(&e.song().patterns[0]), [7]);
    e.fails("pattern set sev step=1/4", "does not fit a 7/8 bar");
    e.run("pattern set sev step=1/16");
    assert_eq!(music_model::pattern::layout(&e.song().patterns[0]), [14]);
    e.run("pattern row sev kick sample=hit \"x - - - - - x - - - - - - -\"");
    e.run("pattern place sev 2");
    let k: Vec<_> = e.clips("kick").iter().map(|c| (at(c), c.beats.unwrap().v)).collect();
    // the second hit is step 6 = 1.5 beats in; the last one holds to the end of the 3.5-beat bar
    assert_eq!(k, [((2, 1.0), 1.5), ((2, 2.5), 2.0)]);
    // 6/8: 3 beats, 12 sixteenths, 6 eighths
    e.run("pattern new six step=1/8 sig=6/8");
    assert_eq!(music_model::pattern::layout(&e.song().patterns[1]), [6]);
    e.run("pattern row six kick sample=hit \"x - x - x -\"");
    e.run("pattern place six 4");
    let k: Vec<_> = e.clips("kick").iter().map(|c| at(c)).collect();
    assert_eq!(k[2..], [(4, 1.0), (4, 2.0), (4, 3.0)]);
    e.fails("pattern place six 2", "bar 2 is 7/8 but bar 1 of the pattern is 6/8");
}

#[test]
fn named_pattern_across_a_signature_change() {
    let mut e = rack("pat_sig_across_named");
    e.run("signature 3 3/4");
    e.run("signature 4 4/4");
    // bar 1 of the pattern is 3/4 and bar 2 is 4/4: 12 and 16 sixteenths
    e.run("pattern new mix bars=2 sig=3/4,4/4");
    assert_eq!(music_model::pattern::layout(&e.song().patterns[0]), [12, 16]);
    e.run("pattern row mix kick sample=hit \"x - - - - - - - - - - x | x - - - - - - - - - - - - - - x\"");
    e.fails("pattern place mix 2", "bar 2 is 4/4 but bar 1 of the pattern is 3/4");
    e.fails("pattern set mix sig=3/4,4/4,4/4", "one per bar");
    e.run("pattern place mix 3");
    let k: Vec<_> = e.clips("kick").iter().map(|c| (c.bars, c.beat.v, c.beats.unwrap().v)).collect();
    // hit 1: the whole 3/4 bar up to the next hit at bar 4 beat 1 = 3 beats; hit 2 holds to the last step
    assert_eq!(k, [([3, 3], 1.0, 2.75), ([3, 3], 3.75, 0.25), ([4, 4], 1.0, 3.75), ([4, 4], 4.75, 0.25)].map(|(b, x, l)| (b, x, l)));
}

#[test]
fn splitting_a_loop_that_runs_to_the_last_bar() {
    // 24 bars, no tempo changes. The hit loops with a pass that is not a whole number of beats, so
    // the last piece starts off the grid; its rounded start and length must still end at bar 24.
    for bpm in [102, 108, 116, 153] {
        let mut e = T::new("loop_split_end").basic(24);
        e.run(&format!("song bpm={bpm}"));
        e.run("clip kick 1-24 hit loop");
        e.run("time split 3 to 7");
        let k = e.clips("kick");
        assert!(k.iter().all(|c| c.bars[1] <= 24), "{bpm}: {:?}", k.iter().map(|c| c.bars).collect::<Vec<_>>());
        assert_eq!(k.last().unwrap().bars[1], 24, "{bpm}");
        e.run("undo");
        e.run("time delete 3 to 7");
        assert!(e.clips("kick").iter().all(|c| c.bars[1] <= 20), "{bpm}");
    }
}

#[test]
fn a_split_drops_a_piece_under_a_64th_of_a_beat() {
    // at 91 BPM the first pass of the loop after bar 3 has 0.008 beat left: that piece is dropped
    let mut e = T::new("loop_split_tiny").basic(24);
    e.run("song bpm=91");
    e.run("clip kick 1-24 hit loop");
    e.run("time split 3 to 7");
    let k = e.clips("kick");
    assert!(k.iter().all(|c| c.beats.map_or(true, |b| b.v >= 1.0 / 64.0)), "{:?}", k.iter().map(|c| (c.bars, c.beat.v, c.beats.map(|b| b.v))).collect::<Vec<_>>());
    e.run("undo");
    e.run("time delete 3 to 7");
    assert!(e.clips("kick").iter().all(|c| c.bars[1] <= 20));
}

#[test]
fn clip_crossfade_gives_the_overlap_matching_equal_power_fades() {
    // 120 BPM: a beat is 0.5 s
    let mut e = T::new("crossfade").basic(8);
    e.run("clip pad 1 pad beats=6");
    e.run("clip pad 2 pad beats=4");
    // the first runs to 2:3, so the overlap is beats 1-2 of bar 2 (1 s); either clip names the pair
    let out = e.run("clip crossfade pad 2");
    assert!(out[0].contains("clip [0] into clip [1] over 1000 ms"), "{out:?}");
    let c = e.clips("pad");
    assert!(c[0].fade_out_ms.v == 1000.0 && c[0].fade_curve == "equal_power" && c[0].fade_in_ms.v == 2.0, "{:?}", c[0]);
    assert!(c[1].fade_in_ms.v == 1000.0 && c[1].fade_curve == "equal_power" && c[1].fade_out_ms.v == 2.0, "{:?}", c[1]);
    let text = e.text().unwrap();
    assert_eq!(text.matches("fade_curve = \"equal_power\"").count(), 2, "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // one command, one undo step
    e.run("undo");
    let c = e.clips("pad");
    assert!(c[0].fade_curve == "linear" && c[1].fade_curve == "linear" && c[0].fade_out_ms.v == 2.0 && c[1].fade_in_ms.v == 2.0);
    assert!(!e.text().unwrap().contains("fade_curve"));
    e.run("redo");
    // the first clip of the pair gives the same result
    e.run("undo");
    e.run("clip crossfade pad 1");
    let c = e.clips("pad");
    assert!(c[0].fade_out_ms.v == 1000.0 && c[1].fade_in_ms.v == 1000.0);
    // the curve is a clip option too
    e.run("clip set pad 1 fade_curve=linear");
    assert_eq!(e.clips("pad")[0].fade_curve, "linear");
    e.fails("clip set pad 1 fade_curve=sine", "fade_curve= takes linear or equal_power");
    // errors
    e.run("clip kick 5 hit");
    e.fails("clip crossfade kick 5", "no audio clip on kick overlaps");
    e.fails("clip crossfade pad 6", "no pad clip starts at 6");
    e.run("clip bass_a 3 bass notes \"1 . . .\"");
    e.fails("clip crossfade bass_a 3", "a crossfade is for audio clips");
    e.fails("clip crossfade pad", "clip crossfade <track>");
    // a clip inside another is not a crossfade
    e.run("clip pad 3 pad beats=8");
    e.run("clip pad 3:3 pad beats=1");
    e.fails("clip crossfade pad 3:3", "lies inside the other");
}

#[test]
fn clip_crossfade_follows_the_tempo() {
    // 60 BPM from bar 2: beats are 1 s there
    let mut e = T::new("crossfade_tempo").basic(8);
    e.run("tempo 2 60");
    e.run("clip pad 1 pad beats=8");
    e.run("clip pad 2 pad beats=4");
    // the first clip runs 8 beats from 1:1 to 3:1 (2 s, then 4 s); the second starts at 2:1
    e.run("clip crossfade pad 2");
    let c = e.clips("pad");
    assert!(c[0].fade_out_ms.v == 4000.0 && c[1].fade_in_ms.v == 4000.0, "{:?} {:?}", c[0], c[1]);
}

#[test]
fn a_clips_fade_curve_is_checked_in_the_song_file() {
    let mut e = T::new("fade_curve_file").basic(4);
    e.run("clip pad 1 pad beats=4");
    let text = e.text().unwrap().replace("sample = \"pad\"\n", "sample = \"pad\"\nfade_curve = \"sine\"\n");
    let err = Song::loads(&text, None).unwrap_err();
    assert!(err.contains("fade_curve"), "{err}");
    let s = Song::loads(&text.replace("\"sine\"", "\"equal_power\""), None).unwrap();
    assert_eq!(s.clips[0].fade_curve, "equal_power");
}

#[test]
fn export_midi_writes_a_file_and_leaves_the_song_alone() {
    let mut e = T::new("export_midi").basic(8);
    e.run("clip bass_a 1-2 bass notes \"1 . . . | 5 . . .\"");
    let before = e.text().unwrap();
    let file = e.dir.join("out.mid");
    let out = e.run(&format!("export midi \"{}\"", file.display().to_string().replace('\\', "/")));
    assert!(out[0].starts_with("wrote 2 notes on "), "{out:?}");
    let bytes = std::fs::read(&file).unwrap();
    assert_eq!(&bytes[..4], b"MThd");
    assert_eq!(e.text().unwrap(), before, "the song file is not touched");
    // a range, and a name with no extension
    let part = e.dir.join("part");
    let out = e.run(&format!("export midi \"{}\" 2", part.display().to_string().replace('\\', "/")));
    assert!(out[0].starts_with("wrote 1 note on ") && out[0].contains("bars 2-2"), "{out:?}");
    assert!(e.dir.join("part.mid").exists());
    e.fails("export midi", "export midi <file>");
    e.fails("export mp4 out", "the formats are midi, wav16, wav, wav32f, mp3, flac and ogg");
    e.fails("export flac stems=all", "stems= is none, outputs or tracks");
    e.fails("export flac 1 2", "unexpected '2'");
    e.fails("export flac 12", "bar");
    // options that don't fit are refused before anything is rendered
    e.fails("export wav rate=22050", "Sample rate 22050 Hz is not offered");
    e.fails("export wav rate=abc", "rate= is a number");
    e.fails("export mp3 rate=96", "MP3 can't be 96000 Hz");
    e.fails("export mp3 kbps=96", "96 kbps is not offered");
    e.fails("export mp3 kbps=x", "kbps= is a number");
    e.fails("export flac kbps=192", "Only an MP3 has a bit rate");
    e.fails("export wav dither=tpdf", "Only a 16-bit WAV has dither");
    e.fails("export wav16 dither=high", "dither= is off or tpdf");
    // good options get as far as the missing audio engine
    for ok in ["export wav16 rate=44.1 dither=off", "export wav16 rate=44100hz", "export mp3 rate=44.1k kbps=192", "export flac rate=96000", "export wav32f rate=88200"] {
        e.fails(ok, "no audio engine");
    }
    // this harness has no audio engine: the audio formats say so and write nothing
    e.fails(&format!("export flac folder=\"{}\"", e.dir.join("audio").display().to_string().replace('\\', "/")), "no audio engine");
    assert!(!e.dir.join("audio").exists());
    e.fails(&format!("export midi \"{}\" 12", file.display().to_string().replace('\\', "/")), "bar");
}

#[test]
fn track_freeze_and_unfreeze() {
    let mut e = T::new("freeze").basic(4);
    e.run("clip bass_a 1-2 hit");
    e.run("clip kick 1 hit");
    e.run("fx bass_a add filter lp 3kHz");
    e.run("automate bass_a cutoff 1:250Hz 4.5:1.2kHz 5:3kHz");
    let before = e.text();
    let out = e.run("track freeze bass_a");
    assert!(out[0].starts_with("froze bass_a: bars 1-4 play"), "{out:?}");
    let song = e.song();
    assert_eq!(song.track("bass_a").unwrap().frozen, "bass_a_frozen");
    let from = song.samples["bass_a_frozen"].from.clone();
    assert!(Path::new(&from).is_file(), "the render is on disk: {from}");
    assert!(from.ends_with("t.frozen/bass_a_1.wav"), "{from}");
    assert_eq!(e.clips("bass_a").len(), 1, "the clips stay");
    assert!(e.text().unwrap().contains("frozen = \"bass_a_frozen\""));
    // one undo step, and redo brings the state back
    e.run("undo");
    assert_eq!(e.text(), before);
    e.run("redo");
    assert_eq!(e.song().track("bass_a").unwrap().frozen, "bass_a_frozen");

    // edits to the frozen content are refused, and the song stays as it was
    e.fails("clip bass_a 3 hit", "bass_a is frozen; unfreeze it first");
    e.fails("clip remove bass_a 1", "bass_a is frozen");
    e.fails("fx bass_a add ott 35%", "bass_a is frozen");
    e.fails("automate bass_a cutoff 1:400Hz 5:3kHz", "bass_a is frozen");
    e.fails("tempo 3 140", "bass_a is frozen");
    e.fails("song bpm=130", "bass_a is frozen");
    e.fails("sample hit edits reverse", "bass_a is frozen");
    e.fails("sample remove bass_a_frozen", "frozen sound");
    e.fails("track freeze bass_a", "unfreeze it first");
    e.fails("track bounce bass_a", "unfreeze it first");
    // the mix and other tracks stay editable
    e.run("track set bass_a vol=-3");
    e.run("track set bass_a mute");
    e.run("track set bass_a unmute");
    e.run("clip kick 2 hit");

    // unfreeze: live again, the content is whole
    let out = e.run("track unfreeze bass_a");
    assert_eq!(out, v(&["unfroze bass_a: it plays live again"]));
    let s2 = e.song();
    assert_eq!(s2.track("bass_a").unwrap().frozen, "");
    assert!(!s2.samples.contains_key("bass_a_frozen"));
    assert_eq!(s2.track("bass_a").unwrap().fx.len(), 1);
    assert_eq!(e.clips("bass_a").len(), 1);
    assert!(s2.automation.iter().any(|a| a.track == "bass_a"));
    e.run("clip bass_a 3 hit");
    e.fails("track unfreeze bass_a", "bass_a is not frozen");
    // undo of an unfreeze restores the frozen state with its sample
    e.run("undo");
    e.run("undo");
    assert_eq!(e.song().track("bass_a").unwrap().frozen, "bass_a_frozen");
    e.run("track unfreeze bass_a");
    // renders of different content never share a file
    e.run("clip bass_a 3 hit");
    let (a, b) = {
        e.run("track freeze bass_a");
        let a = e.song().samples["bass_a_frozen"].from.clone();
        e.run("track unfreeze bass_a");
        e.run("track bounce bass_a");
        let b = e.song().samples["bass_a_bounce"].from.clone();
        (a, b)
    };
    assert!(a.ends_with("bass_a_1.wav") || a.ends_with("bass_a_2.wav"), "{a}");
    assert!(Path::new(&b).is_file(), "{b}");
}

#[test]
fn track_freeze_refuses_what_it_cannot_render() {
    let mut e = T::new("freeze_refuse").basic(4);
    e.fails("track freeze pad", "pad: it has no clips to render");
    e.run("group g kick");
    e.fails("track freeze g", "only plain tracks");
    e.fails("track freeze nosuch", "no track 'nosuch'");
    e.fails("track unfreeze pad", "pad is not frozen");
}

#[test]
fn track_bounce_replaces_the_clips() {
    let mut e = T::new("bounce").basic(4);
    e.run("clip bass_a 1 hit");
    e.run("clip bass_a 2 hit");
    e.run("fx bass_a add filter lp 3kHz");
    e.run("automate bass_a cutoff 1:250Hz 4.5:1.2kHz 5:3kHz");
    e.run("automate bass_a volume 1:-3 4.5:-6");
    let before = e.text();
    let out = e.run("track bounce bass_a");
    assert!(out[0].starts_with("bounced bass_a: 2 clips became one audio clip over bars 1-4"), "{out:?}");
    let song = e.song();
    let t = song.track("bass_a").unwrap();
    assert!(t.fx.is_empty() && t.instrument.is_empty() && t.frozen.is_empty());
    let clips = e.clips("bass_a");
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].bars, [1, 4]);
    assert_eq!(clips[0].sample, "bass_a_bounce");
    assert!(!clips[0].is_note());
    assert!(Path::new(&song.samples["bass_a_bounce"].from).is_file());
    // the render holds the effect automation; the fader's stays
    assert_eq!(song.automation.iter().filter(|a| a.track == "bass_a").count(), 1);
    assert_eq!(song.automation.iter().find(|a| a.track == "bass_a").unwrap().param, "volume_db");
    // one undo step
    e.run("undo");
    assert_eq!(e.text(), before);
}

fn take_song(name: &str) -> T {
    // three takes of one 4-bar pass on pad; the last plays, like a recording leaves them
    let mut e = T::new(name).basic(8);
    e.run("clip pad 1 pad beats=16 take=vox_rec1:1 mute");
    e.run("clip pad 1 pad beats=16 take=vox_rec1:2 mute");
    e.run("clip pad 1 pad beats=16 take=vox_rec1:3");
    e
}

#[test]
fn a_clip_takes_a_group_and_a_number_and_the_song_file_checks_them() {
    let e = take_song("take_keys");
    let c = e.clips("pad");
    assert!(c[0].take_group == "vox_rec1" && c[0].take == 1 && c[2].take == 3, "{:?}", c[0]);
    let text = e.text().unwrap();
    assert_eq!(text.matches("take_group = \"vox_rec1\"").count(), 3, "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // a clip that is no take writes neither key
    let mut e = take_song("take_keys2");
    e.run("clip pad 6 pad beats=2");
    assert_eq!(e.text().unwrap().matches("take = ").count(), 3);
    let one = text.replacen("take = 1\n", "", 1);
    assert!(Song::loads(&one, None).unwrap_err().contains("take"), "a group without a number");
    let zero = text.replacen("take = 1\n", "take = -1\n", 1);
    assert!(Song::loads(&zero, None).is_err());
    e.fails("clip pad 7 pad take=vox:0", "take= is <group>:<number>");
    e.fails("clip pad 7 pad take=vox", "take= is <group>:<number>");
}

#[test]
fn clip_take_lists_and_picks_a_take_as_one_undo_step() {
    let mut e = take_song("take_pick");
    let out = e.run("clip take pad");
    assert_eq!(out, ["vox_rec1: 3 takes, 1 to 5"], "{out:?}");
    let out = e.run("clip take pad vox_rec1");
    assert_eq!(out, ["vox_rec1: 3 takes", "  take 1: muted", "  take 2: muted", "  take 3: plays 1 to 5"], "{out:?}");
    e.run("clip take pad vox_rec1 2");
    let m: Vec<bool> = e.clips("pad").iter().map(|c| c.mute).collect();
    assert_eq!(m, [true, false, true]);
    e.run("undo");
    let m: Vec<bool> = e.clips("pad").iter().map(|c| c.mute).collect();
    assert_eq!(m, [true, true, false]);
    e.fails("clip take pad vox_rec1 4", "has takes 1, 2, 3");
    e.fails("clip take pad nope", "no takes named nope on pad");
    e.fails("clip take pad vox_rec1 x", "is not one of them");
    e.fails("clip take pad vox_rec1 2 3", "clip take <track>");
    assert_eq!(e.run("clip take kick"), ["no takes on kick"]);
}

#[test]
fn clip_take_comps_parts_of_different_takes_from_plain_clips_and_mutes() {
    let mut e = take_song("take_comp");
    e.run("clip take pad vox_rec1 1");
    let before = e.text().unwrap();
    // take 2 plays bar 2 to 3:3, take 1 plays the rest
    let out = e.run("clip take pad vox_rec1 2 2 to 3:3");
    assert_eq!(out, ["vox_rec1: take 2 plays 2 to 3:3"], "{out:?}");
    let out = e.run("clip take pad vox_rec1");
    assert_eq!(out, ["vox_rec1: 3 takes", "  take 1: plays 1 to 2, plays 3:3 to 5", "  take 2: plays 2 to 3:3", "  take 3: muted"], "{out:?}");
    let c = e.clips("pad");
    assert_eq!(c.len(), 9, "each take split twice");
    // every piece keeps its group and number; cut edges between takes get a short fade
    assert!(c.iter().all(|x| x.take_group == "vox_rec1" && (1..=3).contains(&x.take)));
    let audible: Vec<_> = c.iter().filter(|x| !x.mute).collect();
    assert_eq!(audible.len(), 3);
    let mid = audible.iter().find(|x| x.take == 2).unwrap();
    assert!(mid.fade_in_ms.v == 5.0 && mid.fade_out_ms.v == 5.0, "{mid:?}");
    let first = audible.iter().find(|x| x.take == 1 && x.bars[0] == 1).unwrap();
    assert_eq!(first.fade_out_ms.v, 5.0);
    // the song file reads back the same
    let text = e.text().unwrap();
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // a second comp over part of that: take 3 for bar 3 only
    e.run("clip take pad vox_rec1 3 3 to 3:3");
    let out = e.run("clip take pad vox_rec1");
    assert_eq!(out[1..], ["  take 1: plays 1 to 2, plays 3:3 to 5", "  take 2: plays 2 to 3", "  take 3: plays 3 to 3:3"], "{out:?}");
    // picking a whole take puts the pieces back to one sound: no fades at the cuts
    e.run("clip take pad vox_rec1 1");
    let out = e.run("clip take pad vox_rec1");
    assert_eq!(out[1], "  take 1: plays 1 to 5", "{out:?}");
    let c = e.clips("pad");
    let on: Vec<_> = c.iter().filter(|x| !x.mute).collect();
    assert!(on.len() == 4 && on.iter().all(|x| x.take == 1), "{on:?}");
    let inner = on.iter().find(|x| x.bars[0] == 2).unwrap();
    assert!(inner.fade_in_ms.v == 0.0 && inner.fade_out_ms.v == 0.0, "{inner:?}");
    // one command, one undo step
    e.run("undo");
    e.run("undo");
    e.run("undo");
    assert_eq!(e.text().unwrap(), before);
    // errors leave the song as it was
    e.fails("clip take pad vox_rec1 2 3 to 2", "must come after");
    e.fails("clip take pad vox_rec1 2 9 to 12", "take 2 has nothing between 9 and 12");
    assert_eq!(e.text().unwrap(), before);
}

#[test]
fn a_comp_of_note_takes_splits_the_notes() {
    let mut e = T::new("take_notes").basic(8);
    e.run("clip bass_a 1-2 bass notes \"1 2 3 4 | 5 4 3 2\" take=keys_rec1:1 mute");
    e.run("clip bass_a 1-2 bass notes \"5 5 5 5 | 1 1 1 1\" take=keys_rec1:2");
    e.run("clip take bass_a keys_rec1 1 2 to 2:3");
    let out = e.run("clip take bass_a keys_rec1");
    assert_eq!(out[1..], ["  take 1: plays 2 to 2:3", "  take 2: plays 1 to 2, plays 2:3 to 3"], "{out:?}");
}

#[test]
fn automate_clip_points_edits_the_points_and_keeps_the_clip() {
    let mut e = T::new("automate_clip_points").basic(8);
    e.run("automate clip new pad volume 3 7 3:-6 7:-12");
    // relative to the clip: bars from its point 0, and they stay when the clip moves
    assert_eq!(e.run("automate clip points pad volume 3"), v(&["points on pad volume_db, playing 0 to 4: 0:-6, 4:-12"]));
    let before = e.text().unwrap();
    assert_eq!(e.run("automate clip points pad volume 3 0:-6 1.5:-20~0.5 3:-3~hold 4:-12"), v(&["points on pad volume_db, playing 0 to 4: 0:-6, 1.5:-20~0.5, 3:-3~hold, 4:-12"]));
    assert!(e.text().unwrap().contains("points = [[0.0, -6.0], [1.5, -20.0, 0.5], [3.0, -3.0, \"hold\"], [4.0, -12.0]]"), "{}", e.text().unwrap());
    // one undo step, and showing the points isn't one
    e.run("automate clip points pad volume 3");
    e.run("undo");
    assert_eq!(e.text().unwrap(), before);
    e.run("redo");
    e.run("automate clip move pad volume 3 to 5");
    assert_eq!(e.song().automation_clips[0].points[1].bar.v, 1.5, "a move leaves the points");
    // a trimmed clip: positions are still from point 0, and points past the edge can stay
    e.run("automate clip trim pad volume 5 from 6");
    assert_eq!(e.run("automate clip points pad volume 6 0:-6 1.5:-30 9:-1"), v(&["points on pad volume_db, playing 1 to 4: 0:-6, 1.5:-30, 9:-1"]));
    {
        let s = e.song();
        let c = &s.automation_clips[0];
        assert_eq!((c.start.v, c.len.v, c.offset.v), (6.0, 3.0, 1.0), "the clip's bars don't change");
        assert_eq!(c.points.iter().map(|p| p.bar.v).collect::<Vec<_>>(), [0.0, 1.5, 9.0]);
    }
    // the value's own units, as `automate` reads them; the song's lanes and length are left alone
    e.run("fx pad add filter lp 3kHz");
    e.run("automate clip new pad cutoff 1 3 1:300Hz 3:2kHz");
    e.run("automate clip points pad cutoff 1 0:400Hz 2:1kHz");
    {
        let s = e.song();
        assert_eq!(s.automation_clips[1].points[0].value.v, 400.0);
        assert_eq!(s.info.bars, 8);
        assert!(s.automation.is_empty());
    }
    // refusals leave the song as it was
    for (line, msg) in [
        ("automate clip points pad volume 6 2:-6 1:-3", "in order"),
        ("automate clip points pad volume 6 -1:-6", "in order"),
        ("automate clip points pad volume 6 nonsense", "position:value"),
        ("automate clip points pad volume 2 0:-6", "no automation clip"),
        ("automate clip points pad volume 6 0:-6 clip=9", "no such automation clip"),
    ] {
        e.fails(line, msg);
    }
}

#[test]
fn automate_clip_commands() {
    let mut e = T::new("automate_clip").basic(8);
    // draw a new clip
    let out = e.run("automate clip new pad volume 3 5 3:-6 5:-12");
    assert_eq!(out, v(&["automation clip on pad volume_db: bars 3 to 5"]));
    let text = e.text().unwrap();
    assert!(text.contains("[[automation_clips]]\ntrack = \"pad\"\nparam = \"volume_db\"\nstart = 3.0\nlen = 2.0\npoints = [[0.0, -6.0], [2.0, -12.0]]\n"), "{text}");
    assert_eq!(e.song().dumps(), text, "read and written back unchanged");
    // each form is one undo step
    e.run("undo");
    assert!(!e.text().unwrap().contains("automation_clips"));
    e.run("redo");
    assert_eq!(e.text().unwrap(), text);
    // move, copy, trim and stretch
    assert_eq!(e.run("automate clip move pad volume 3 to 6"), v(&["moved to pad volume_db: bars 6 to 8"]));
    assert_eq!(e.run("automate clip copy pad volume 6 to 1"), v(&["copied to pad volume_db: bars 1 to 3"]));
    assert_eq!(e.song().automation_clips.len(), 2);
    assert_eq!(e.run("automate clip trim pad volume 1 from 2"), v(&["trimmed pad volume_db bars 2 to 3"]));
    {
        let s = e.song();
        let c = &s.automation_clips[1];
        assert_eq!((c.start.v, c.len.v, c.offset.v), (2.0, 1.0, 1.0));
        assert_eq!(c.points.len(), 2, "trim keeps the points outside");
    }
    assert!(e.text().unwrap().contains("start = 2.0\nlen = 1.0\noffset = 1.0\npoints = [[0.0, -6.0], [2.0, -12.0]]\n"));
    assert_eq!(e.run("automate clip stretch pad volume 6 to 9"), v(&["stretched pad volume_db bars 6 to 9"]));
    assert_eq!(e.song().automation_clips[0].points[1].bar.v, 3.0);
    // copying with another target: a track, then a track and a parameter
    assert_eq!(e.run("automate clip copy pad volume 6 to 1 track=kick"), v(&["copied to kick volume_db: bars 1 to 4"]));
    e.run("fx bass_a add filter lp 3kHz");
    e.fails("automate clip copy kick volume 1 to 4 track=bass_a param=cutoff", "outside");
    e.run("automate clip delete kick volume 1");
    // the list shows indexes, clip= picks one
    assert_eq!(e.run("automate clip list pad")[0], "0: pad volume_db, bars 6 to 9");
    e.run("automate clip move pad volume 6 to 5 clip=0");
    // a lane's range made into a clip: the lane keeps its shape outside
    e.run("automate kick volume 1:0 5:-8 9:-16");
    assert_eq!(e.run("automate clip new kick volume 3 7"), v(&["automation clip on kick volume_db: bars 3 to 7"]));
    let s = e.song();
    let got: Vec<(f64, f64)> = s.automation[0].points.iter().map(|p| (p.bar.v, p.value.v)).collect();
    assert_eq!(got, [(1.0, 0.0), (3.0, -4.0), (7.0, -12.0), (9.0, -16.0)]);
    let c = s.automation_clips.last().unwrap();
    let inside: Vec<(f64, f64)> = c.points.iter().map(|p| (p.bar.v, p.value.v)).collect();
    assert_eq!(inside, [(0.0, -4.0), (2.0, -8.0), (4.0, -12.0)]);
    e.run("undo");
    // the whole lane: the lane goes
    e.run("automate clip new kick volume 1 9");
    assert!(e.song().automation.is_empty());
    // errors leave the song as it was
    e.fails("automate clip new pad volume 5 3 5:-1", "must be after its start");
    e.fails("automate clip new pad volume 7 12 7:-1", "after the song's end");
    e.fails("automate clip new pad volume 3 5 1:-1", "must be between bars 3 and 5");
    e.fails("automate clip new bass_a volume 1 2", "has no lane to make a clip from");
    e.fails("automate clip move pad volume 4 to 3", "no automation clip on pad volume_db at bar 4");
    e.fails("automate clip delete pad volume 5 clip=9", "clip=9: no such automation clip");
    e.fails("automate clip trim pad volume 5 to 4", "a clip's start must stay before its end");
    e.fails("automate clip new pad volume 3 5 3:40", "outside");
    // a track called clip keeps working
    e.run("track add clip");
    e.run("automate clip volume 1:0 2:-3");
}

#[test]
fn automate_clip_follows_the_song() {
    let mut e = T::new("automate_clip_song").basic(8);
    e.run("fx bass_a add filter lp 3kHz");
    e.run("fx bass_a add gain 0dB");
    e.run("automate clip new bass_a cutoff 1 3 1:300Hz 3:2kHz");
    assert_eq!(e.song().automation_clips[0].fx, Some(music_model::song::FxRef::N(1)));
    e.run("fx bass_a move filter to 2");
    assert_eq!(e.song().automation_clips[0].fx, Some(music_model::song::FxRef::N(2)));
    e.run("track rename bass_a bass");
    assert_eq!(e.song().automation_clips[0].track, "bass");
    e.run("fx bass remove filter");
    assert!(e.song().automation_clips.is_empty(), "the clip goes with its effect");
    e.run("automate clip new pad volume 3 7 3:0 7:-8");
    // bars inserted inside it: it holds through them; deleted: it's cut
    e.run("time insert 5 bars=1");
    let c = e.song().automation_clips[0].clone();
    assert_eq!((c.start.v, c.len.v), (3.0, 5.0));
    let vals: Vec<(f64, f64)> = c.points.iter().map(|p| (p.bar.v, p.value.v)).collect();
    assert_eq!(vals, [(0.0, 0.0), (2.0, -4.0), (3.0, -4.0), (5.0, -8.0)]);
    e.run("time delete 6 to 7");
    let c = e.song().automation_clips[0].clone();
    assert_eq!((c.start.v, c.len.v), (3.0, 4.0));
    e.run("time delete 1 to 2");
    assert_eq!(e.song().automation_clips[0].start.v, 2.0);
    e.run("time delete 2 to 6");
    assert!(e.song().automation_clips.is_empty(), "all of it in the bars that go");
}

#[test]
fn roll_release_velocity() {
    let mut e = T::new("roll_release").basic(8);
    e.run("clip pad 1-2 bass notes \"1 . 3 . | 5 . . .\"");
    let notes = |e: &T| e.clips("pad")[0].notes.clone().unwrap();
    let out = e.run("roll pad 1 set 1,2 release=40,127");
    assert_eq!(out, ["clip [0] on pad: set release on 2 notes; 3 notes"]);
    assert_eq!(notes(&e), "1r40 3r127 | 5");
    e.run("roll pad 1 set 1 vel=90 pan=-20 fine=5 release=64 mute");
    assert_eq!(notes(&e), "1v90p-20c5r64m 3r127 | 5");
    // the list shows it; release=0 puts it back to the default and writes no mark
    let out = e.run("roll pad 1");
    assert!(out[1].contains("release 64"), "{out:?}");
    e.run("roll pad 1 set 2 release=0");
    assert_eq!(notes(&e), "1v90p-20c5r64m 3 | 5");
    e.run("roll pad 1 add 2:1 C1 len=1 release=10");
    assert!(notes(&e).contains("r10"), "{}", notes(&e));
    e.run("undo");
    e.fails("roll pad 1 set 1 release=128", "release velocity runs 1 to 127");
    e.fails("roll pad 1 set 1 release=soft", "release 'soft'");
    e.fails("roll pad 1 quantize all release=4", "quantize takes no release=");
    e.fails("clip pad 3 bass notes \"1r0\"", "release velocity runs 1 to 127");
    // reads back byte for byte; a split writes the mark out
    let s = e.song();
    assert_eq!(s.dumps(), e.text().unwrap());
    e.run("roll pad 1 set 3 release=33");
    e.run("clip split pad 2:1");
    assert_eq!(e.clips("pad")[1].notes.as_deref(), Some("5r33"));
}

#[test]
fn export_midi_writes_the_release_velocity_as_the_note_off_velocity() {
    let mut e = T::new("export_midi_rel").basic(8);
    e.run("clip bass_a 1-2 bass notes \"1 . . . | 5r64 . . .\"");
    let file = e.dir.join("rel.mid");
    e.run(&format!("export midi \"{}\"", file.display().to_string().replace('\\', "/")));
    let b =std::fs::read(&file).unwrap();
    let off = |key: u8| b.windows(3).find(|w| w[0] == 0x81 && w[1] == key).map(|w| w[2]);
    // the first note has no mark: velocity 0 as before; the second has r64
    assert_eq!((off(24), off(31)), (Some(0), Some(64)), "{b:?}");
}

/// A library of two samples: `get` and `ids` are all the star and tag commands use.
use music_model::py::PyVal;

struct TwoSamples;

impl music_model::seams::Library for TwoSamples {
    fn parse_query(&mut self, _: &[String]) -> SR<IndexMap<String, PyVal>> {
        Err(SeamError::User("no query".into()))
    }
    fn search(&mut self, _: &IndexMap<String, PyVal>) -> SR<Found> {
        Ok(Found::default())
    }
    fn table(&mut self, _: &[PyVal], _: bool) -> SR<String> {
        Ok(String::new())
    }
    fn get(&mut self, id: &str) -> SR<Option<PyVal>> {
        Ok(self.ids()?.iter().any(|i| i == id).then(|| PyVal::Dict(IndexMap::from([("id".to_string(), PyVal::Str(id.to_string()))]))))
    }
    fn ids(&mut self) -> SR<Vec<String>> {
        Ok(vec!["packa/kick_one".into(), "packa/kick_two".into(), "packb/snare_x".into()])
    }
}

/// A library of 23 claps for the `find` command's own lines. It reads `n=`, `page=` and `key=`,
/// gives the page asked for, fits no sample to the word "glassy", and finds nothing for "nothing"
/// or in the key of C.
struct Claps;

impl music_model::seams::Library for Claps {
    fn parse_query(&mut self, args: &[String]) -> SR<IndexMap<String, PyVal>> {
        let mut q = IndexMap::new();
        let mut words = vec![];
        for a in args {
            if let Some(v) = a.strip_prefix("n=") {
                q.insert("limit".to_string(), PyVal::Int(v.parse().unwrap()));
            } else if let Some(v) = a.strip_prefix("page=") {
                q.insert("page".to_string(), PyVal::Int(v.parse().unwrap()));
            } else if let Some(v) = a.strip_prefix("key=") {
                q.insert("key".to_string(), PyVal::Str(v.to_string()));
            } else {
                words.push(PyVal::Str(a.clone()));
            }
        }
        q.insert("words".to_string(), PyVal::List(words));
        Ok(q)
    }
    fn search(&mut self, q: &IndexMap<String, PyVal>) -> SR<Found> {
        let words: Vec<String> = match q.get("words") {
            Some(PyVal::List(l)) => l.iter().map(PyVal::str).collect(),
            _ => vec![],
        };
        let unused: Vec<String> = words.iter().filter(|w| *w == "glassy").cloned().collect();
        let in_c = matches!(q.get("key"), Some(PyVal::Str(k)) if k.starts_with('C'));
        if in_c || words.iter().any(|w| w == "nothing") {
            return Ok(Found { rows: vec![], total: 0, unused });
        }
        let num = |k: &str, or: usize| q.get(k).and_then(PyVal::as_num).map_or(or, |v| v as usize);
        let (limit, page) = (num("limit", 20), num("page", 1));
        let all: Vec<PyVal> = (0..23).map(|i| PyVal::Dict(IndexMap::from([("id".to_string(), PyVal::Str(format!("pack/clap_{i:02}")))]))).collect();
        let rows = if limit == 0 { all } else { all.into_iter().skip((page - 1) * limit).take(limit).collect() };
        Ok(Found { rows, total: 23, unused })
    }
    fn table(&mut self, rows: &[PyVal], show_tune: bool) -> SR<String> {
        let ids: Vec<String> = rows.iter().map(|r| if let PyVal::Dict(d) = r { d["id"].str() } else { String::new() }).collect();
        Ok(format!("{}{}", if show_tune { "tune\n" } else { "" }, ids.join("\n")))
    }
    fn get(&mut self, _: &str) -> SR<Option<PyVal>> {
        Ok(None)
    }
    fn ids(&mut self) -> SR<Vec<String>> {
        Ok(vec![])
    }
}

#[test]
fn find_says_how_many_samples_fit_the_next_rows_and_the_words_it_left_out() {
    let mut e = T::new("find_lines").basic(4);
    e.s.backends.borrow_mut().library = Box::new(Claps);
    let ids = |from: usize, to: usize| (from..to).map(|i| format!("pack/clap_{i:02}")).collect::<Vec<_>>();
    let with = |first: &str, rows: Vec<String>, last: &[&str]| [vec![first.to_string()], rows, last.iter().map(|s| s.to_string()).collect()].concat();
    // the first line counts every sample that fits, and the last names the command for the next rows
    assert_eq!(e.run("find clap key=any"), with("1-10 of 23 samples that fit:", ids(0, 10), &["Next rows: find clap key=any page=2"]));
    assert_eq!(e.run("find clap key=any page=2"), with("11-20 of 23 samples that fit:", ids(10, 20), &["Next rows: find clap key=any page=3"]));
    assert_eq!(e.run("find clap key=any page=3"), with("21-23 of 23 samples that fit:", ids(20, 23), &[]));
    assert_eq!(e.run("find clap key=any n=5 page=2"), with("6-10 of 23 samples that fit:", ids(5, 10), &["Next rows: find clap key=any n=5 page=3"]));
    // every sample on one page: no range and no next rows
    assert_eq!(e.run("find clap key=any n=30"), with("23 samples that fit:", ids(0, 23), &[]));
    assert_eq!(e.run("find clap key=any n=0"), with("23 samples that fit:", ids(0, 23), &[]));
    // a page after the last one
    assert_eq!(e.run("find clap key=any page=4"), ["no rows on page 4: the last page is 3"]);
    // a word that fits no sample is named under the table
    let left_out = "No name and no measurement matched: glassy. Say it another way.";
    assert_eq!(e.run("find glassy clap key=any"), with("1-10 of 23 samples that fit:", ids(0, 10), &[left_out, "Next rows: find glassy clap key=any page=2"]));
    assert_eq!(e.run("find nothing glassy key=any"), ["no match", left_out]);
    assert_eq!(e.run("find nothing key=any"), ["no match; try fewer words"]);
    // the song's key (C minor) is tried first; with nothing in it, the samples of every key
    // are listed and the first line says so
    let out = e.run("find clap");
    assert_eq!(out[0], "1-10 of 23 samples that fit (none in C minor; these are in other keys: tune or pitch them):");
    assert_eq!(out.last().unwrap(), "Next rows: find clap page=2");
    assert_eq!(e.run("find nothing"), ["no match (none in C minor; these are in other keys: tune or pitch them); try fewer words"]);
}

#[test]
fn favourite_and_tag_commands_keep_the_users_marks_outside_the_song() {
    let mut e = T::new("user_marks").basic(4);
    e.s.backends.borrow_mut().library = Box::new(TwoSamples);
    let song_before = e.text().unwrap();
    let file = e.env.user_lib_file();
    assert_eq!(e.run("favourite"), ["no favourites"]);
    assert_eq!(e.run("favourite snare_x"), ["packb/snare_x is a favourite"]);
    assert_eq!(e.run("favourite snare_x"), ["packb/snare_x is already a favourite"]);
    assert_eq!(e.run("favourites"), ["1 favourite:", "  packb/snare_x"]);
    assert_eq!(e.run("tag add packa/kick_one Punchy \"my own\""), ["packa/kick_one: added punchy my-own"]);
    assert_eq!(e.run("tag add kick_one punchy dark"), ["packa/kick_one: added dark (punchy already there)"]);
    assert_eq!(e.run("tag add snare_x punchy"), ["packb/snare_x: added punchy"]);
    assert_eq!(e.run("tag show snare_x"), ["packb/snare_x: punchy (favourite)"]);
    assert_eq!(e.run("tag show kick_one"), ["packa/kick_one: dark my-own punchy"]);
    assert_eq!(e.run("tag"), ["3 tags:", "  punchy  2 samples", "  dark  1 sample", "  my-own  1 sample"]);
    assert_eq!(e.run("tag samples PUNCHY"), ["2 samples tagged punchy:", "  packa/kick_one", "  packb/snare_x"]);
    assert_eq!(e.run("tag remove kick_one my-own nothing"), ["packa/kick_one: removed my-own (nothing not there)"]);
    // a short end that matches two samples is refused; so is an unknown id
    e.fails("favourite kick", "matches 2 library samples");
    e.fails("tag add nosuch x", "is not a library id");
    e.fails("tag add kick_one", "use: tag add");
    e.fails("tag add kick_one a=b", "can't have =");
    e.fails("favourite snare_x maybe", "use: favourite");
    // the marks are in their own file: the song is as it was, and a new session reads them
    assert_eq!(e.text().unwrap(), song_before);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("packb/snare_x") && text.contains("punchy"), "{text}");
    assert_eq!(e.run("favourite snare_x off"), ["packb/snare_x is not a favourite any more"]);
    assert_eq!(e.run("favourite"), ["no favourites"]);
    let again = music_model::userlib::UserLib::load(&file).unwrap();
    assert_eq!(again.tags_of("packa/kick_one"), ["dark", "punchy"]);
    // undo does not touch them
    e.run("clip pad 1 hit");
    e.run("undo");
    assert_eq!(e.run("tag samples dark"), ["1 sample tagged dark:", "  packa/kick_one"]);
}

#[test]
fn a_clip_takes_a_name_and_a_colour() {
    let mut e = T::new("clip_name").basic(8);
    e.run("clip pad 1 pad beats=4");
    let before = e.text().unwrap();
    assert!(!before.contains("name = \"Verse") && !before.contains("color ="), "a song without them stays as it was");
    let out = e.run("clip set pad 1 name=\"Verse pad\" color=#e0a030");
    assert!(out[0].contains("named \"Verse pad\"") && out[0].contains("color #e0a030"), "{out:?}");
    let text = e.text().unwrap();
    assert!(text.contains("name = \"Verse pad\"") && text.contains("color = \"#e0a030\""), "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // one command, one undo step; an empty value takes it off
    e.run("undo");
    assert_eq!(e.text().unwrap(), before);
    e.run("redo");
    e.run("clip set pad 1 name= color=");
    assert_eq!(e.text().unwrap(), before);
    e.fails("clip set pad 1 color=red", "color= is #rrggbb");
    e.fails("clip set pad 1 name=aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "name= is one line of up to 64");
    e.run("clip bass_a 3 bass notes \"1 . . .\"");
    e.fails("clip set bass_a 3 name=x", "name is for audio clips");
}

#[test]
fn pattern_row_swing_and_step_filters() {
    let mut e = rack("pat_rowmod");
    e.run("track add clap");
    e.run("pattern new beat step=1/8");
    e.run("pattern row beat hat sample=hit \"x x x x x x x x\"");
    e.run("pattern row beat clap sample=hit \"x x x x x x x x\"");
    e.run("pattern place beat 1");
    let first = |e: &T, t: &str| e.clips(t).iter().map(|c| c.beat.v).collect::<Vec<_>>();
    let straight = first(&e, "hat");
    assert_eq!(straight, first(&e, "clap"));
    // a row with a swing moves its own odd steps; the other row stays; one undo step
    e.run("pattern row beat hat swing=66.7");
    let swung = first(&e, "hat");
    // 1/8 steps are 0.5 beat: step 1 is 0.5 + (66.7-50)/100*2*0.5 = 0.667 later
    assert!((swung[1] - (1.0 + 0.5 + 0.167)).abs() < 1e-6, "{swung:?}");
    assert_eq!(first(&e, "clap"), straight);
    assert_eq!(e.song().patterns[0].rows[0].swing.map(|s| s.v), Some(66.7));
    assert!(e.song().patterns[0].rows[1].swing.is_none());
    let l = e.run("pattern");
    assert!(l.iter().any(|x| x.starts_with("  hat (hit, swing 66.7): ")), "{l:?}");
    // the row's steps are kept when only its swing changes, and the swing when only the steps do
    e.run("pattern row beat hat \"x - x - x - x -\"");
    assert_eq!(e.song().patterns[0].rows[0].swing.map(|s| s.v), Some(66.7));
    e.run("pattern row beat hat \"x x x x x x x x\"");
    let text = e.text().unwrap();
    assert!(text.contains("steps = \"x x x x x x x x\", swing = 66.7 }"), "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    // the pattern's own swing no longer moves that row
    e.run("pattern set beat swing=58");
    assert_eq!(first(&e, "hat"), swung);
    assert!((first(&e, "clap")[1] - (1.0 + 0.5 + 0.08)).abs() < 1e-6);
    // swing=none goes back to following the pattern
    e.run("pattern row beat hat swing=none");
    assert_eq!(first(&e, "hat"), first(&e, "clap"));
    assert!(!e.text().unwrap().contains("66.7"));
    // bad values are refused and change nothing
    let before = e.text().unwrap();
    e.fails("pattern row beat hat swing=49", "swing= is a percent from 50");
    e.fails("pattern row beat hat swing=81", "swing= is a percent from 50");
    e.fails("pattern row beat hat swing=fast", "swing= is a percent from 50");
    e.fails("pattern row beat hat \"xf19 x x x x x x x\"", "20 to 20000");
    e.fails("pattern row beat hat \"xq4 x x x x x x x\"", "q needs an f");
    e.fails("pattern row beat hat \"xf800q13 x x x x x x x\"", "0.5 to 12");
    assert_eq!(e.text().unwrap(), before);
    // the undo steps: one per command
    e.run("pattern row beat hat swing=70");
    e.run("pattern row beat hat \"xf800q4 x x x x x x x\"");
    let clips = e.clips("hat");
    assert_eq!((clips[0].filter_hz.v, clips[0].filter_q.v, clips[1].filter_hz.v), (800.0, 4.0, 0.0));
    e.run("undo");
    assert!(e.clips("hat").iter().all(|c| c.filter_hz.v == 0.0));
    assert_eq!(e.song().patterns[0].rows[0].swing.map(|s| s.v), Some(70.0));
    e.run("undo");
    assert!(e.song().patterns[0].rows[0].swing.is_none());
}

#[test]
fn clip_remove_and_copy_every_track() {
    let mut e = T::new("alltracks").basic(16);
    e.run("track add k2");
    e.run("clip kick 1-8 hit");
    e.run("clip bass_a 3-4 bass.1");
    e.run("clip pad 9-12 pad");
    e.run("clip pad 3:2 pad beats=1");
    let before = e.song().clips.len();
    // copy: every track's clips that start in bars 1-4, each stays on its track; k2 has none
    let out = e.run("clip copy * 1-4 to 9");
    assert!(out[0].contains("copied 3 clips on 3 tracks: the copies play"), "{out:?}");
    assert_eq!(e.song().clips.len(), before + 3);
    assert_eq!(e.clips("kick").iter().map(|c| c.bars).collect::<Vec<_>>(), [[1, 8], [9, 16]]);
    assert_eq!(e.clips("bass_a").iter().map(|c| c.bars).collect::<Vec<_>>(), [[3, 4], [11, 12]]);
    assert!(e.clips("k2").is_empty());
    // one undo step
    e.run("undo");
    assert_eq!(e.song().clips.len(), before);
    // remove: every clip that starts in bars 3-4 goes, on every track
    let out = e.run("clip remove * 3-4");
    assert!(out[0].contains("removed 2 clips from 2 tracks in bars 3-4"), "{out:?}");
    assert_eq!(e.song().clips.len(), before - 2);
    e.run("undo");
    assert_eq!(e.song().clips.len(), before);
    assert_eq!(e.run("clip remove * 14-16"), ["no clips on any track in bars 14-16: nothing to remove"]);
    e.fails("clip copy * 1-4 to 9 track=k2", "track= puts the clips on one track");
    e.fails("clip copy * 14-16 to 1", "no clips on any track start in bars 14-16");
}

#[test]
fn beat_settings_take_times_and_beats() {
    // 120 bpm: a beat is 0.5 s
    let mut e = T::new("beattimes").basic(8);
    let fx = |e: &T| e.song().track("kick").unwrap().fx.clone();
    e.run("fx kick add delay time=227ms feedback=30%");
    e.run("fx kick add delay time=0.25s");
    e.run("fx kick add delay time=0.5b");
    e.run("fx kick add delay time=0.75beats");
    e.run("fx kick add delay 1/8");
    e.run("fx kick add delay time=0.5");
    e.run("fx kick add delay 300ms");
    assert_eq!(fx(&e), ["delay time=0.454 feedback=30%", "delay time=0.5", "delay time=0.5", "delay time=0.75", "delay 1/8", "delay time=0.5", "delay 0.6"]);
    // set, and a return
    e.run("fx kick set 2 time=100ms");
    assert_eq!(fx(&e)[1], "delay 0.2");
    e.run("return echo delay time=1s");
    assert_eq!(e.song().track("echo").unwrap().fx, ["delay time=2"]);
    // a tempo other than 120 changes the beats
    e.run("song bpm=60");
    e.run("fx kick add delay time=500ms");
    assert_eq!(fx(&e).last().unwrap(), "delay time=0.5");
    // errors say what works, and an out-of-range time is still refused
    let m = e.fails("fx kick add delay time=soon", "can't read 'soon'");
    assert!(m.contains("time=0.5") && m.contains("227ms"), "{m}");
    e.fails("fx kick add delay time=1ms", "outside");
    let m = e.fails("fx kick add comp ratio=lots", "can't read 'lots'");
    assert!(m.contains("try ratio="), "{m}");
}

#[test]
fn clip_remove_cut_splits_at_the_edges() {
    let mut e = T::new("cut").basic(16);
    e.run("clip kick 1-8 hit");
    e.run("clip pad 4-12 pad");
    e.run("clip bass_a 14 bass.1");
    // without cut only clips that start inside go
    e.fails("clip remove * 5-6", "no clips on any track start in bars 5-6");
    // kick 1-8 and pad 4-12 both cross bars 5-6 on both edges
    let out = e.run("clip remove * 5-6 cut");
    assert!(out[0].contains("removed 2 clips from 2 tracks in bars 5-6 (cut 4 clips at the edges)"), "{out:?}");
    assert_eq!(e.clips("kick").iter().map(|c| c.bars).collect::<Vec<_>>(), [[1, 4], [7, 8]]);
    assert_eq!(e.clips("pad").iter().map(|c| c.bars).collect::<Vec<_>>(), [[4, 4], [7, 12]]);
    // one undo step brings the original clips back
    e.run("undo");
    assert_eq!(e.clips("kick").iter().map(|c| c.bars).collect::<Vec<_>>(), [[1, 8]]);
    assert_eq!(e.clips("pad").iter().map(|c| c.bars).collect::<Vec<_>>(), [[4, 12]]);
    // one track, and a clip that already starts on the edge is not split
    e.run("clip remove kick 1-3 cut");
    assert_eq!(e.clips("kick").iter().map(|c| c.bars).collect::<Vec<_>>(), [[4, 8]]);
    e.fails("clip remove kick 4-5 cut clip=0", "can't go with cut");
}

// ------------------------------------------------------------------ swing and accents on note clips

const EIGHT: &str = "1 3 5 1' 1 3 5 1'";

#[test]
fn clip_swing_and_accent_commands() {
    let mut e = T::new("clip_feel").basic(8);
    e.run(&format!("clip pad 1-2 bass notes \"{EIGHT}\" swing=58 accent=\"1 .6 .8 .6\""));
    let c = e.clips("pad")[0].clone();
    assert_eq!(c.swing.map(|s| s.v), Some(58.0));
    assert_eq!(c.accent.iter().map(|a| a.v).collect::<Vec<_>>(), vec![1.0, 0.6, 0.8, 0.6]);
    let line = e.run("clip pad").join("\n");
    assert!(line.contains("swing 58"), "{line}");
    assert!(line.contains("accent 1 0.6 0.8 0.6"), "{line}");

    e.run("clip set pad 1 swing=66.7 accent=\"1, .5\"");
    let c = e.clips("pad")[0].clone();
    assert_eq!(c.swing.map(|s| s.v), Some(66.7));
    assert_eq!(c.accent.len(), 2);

    e.run("clip set pad 1 swing=none accent=none");
    let c = e.clips("pad")[0].clone();
    assert!(c.swing.is_none() && c.accent.is_empty());
    let line = e.run("clip pad").join("\n");
    assert!(!line.contains("swing") && !line.contains("accent"), "{line}");

    e.fails("clip set pad 1 swing=49", "swing= is a percent from 50");
    e.fails("clip set pad 1 swing=81", "swing= is a percent from 50");
    e.fails("clip set pad 1 accent=\"1 x\"", "accent= is a list");
    e.fails("clip set pad 1 accent=\"1 3\"", "accent= is a list");
    e.fails("clip set pad 1 accent=\"\"", "accent= is a list");
    e.fails("clip kick 3-4 hit swing=60", "swing is for note clips");
    e.fails("clip kick 3-4 hit accent=\"1 .5\"", "accent is for note clips");
    e.fails("clip kick 3-4 hit key=\"E major\"", "key is for note clips");
}

#[test]
fn track_swing_and_accent_commands() {
    let mut e = T::new("track_feel").basic(8);
    e.run("track set pad swing=62 accent=\"1 .7\"");
    let t = e.song().track("pad").unwrap().clone();
    assert_eq!(t.swing.map(|s| s.v), Some(62.0));
    assert_eq!(t.accent.len(), 2);
    let line = e.run("track").join("\n");
    assert!(line.contains("swing 62") && line.contains("accent 1 0.7"), "{line}");
    e.fails("track set pad swing=90", "swing= is a percent from 50");
    e.run("track set pad swing=none accent=none");
    let t = e.song().track("pad").unwrap().clone();
    assert!(t.swing.is_none() && t.accent.is_empty());
    assert!(!e.run("track").join("\n").contains("swing"));
}

#[test]
fn a_clip_beats_its_track() {
    let mut e = T::new("clip_over_track").basic(8);
    e.run("track set pad swing=62 accent=\"1 .5\"");
    e.run(&format!("clip pad 1-2 bass notes \"{EIGHT}\""));
    let s = e.song();
    let feel = s.clip_feel(&s.clips_on("pad")[0].1.clone());
    assert_eq!((feel.swing, feel.accent), (62.0, vec![1.0, 0.5]));

    e.run("clip set pad 1 swing=50 accent=\"1\"");
    let s = e.song();
    let feel = s.clip_feel(&s.clips_on("pad")[0].1.clone());
    assert_eq!((feel.swing, feel.accent.clone()), (50.0, vec![1.0]));
    assert!(feel.is_plain());
}

#[test]
fn feel_and_key_round_trip_through_the_song_file() {
    let mut e = T::new("feel_file").basic(8);
    e.run("track set pad swing=62 accent=\"1 .7\"");
    e.run("section a 1-4 key=\"E major\" b 5-8");
    e.run(&format!("clip pad 1-2 bass notes \"{EIGHT}\" swing=66.7 accent=\"1 .5\" key=\"A minor\""));
    let s = e.song();
    let text = s.dumps();
    let back = Song::loads(&text, None).unwrap();
    assert_eq!(back.dumps(), text);
    let c = back.clips_on("pad")[0].1.clone();
    assert_eq!(c.swing.map(|x| x.v), Some(66.7));
    assert_eq!(c.accent.len(), 2);
    assert_eq!(c.key, "A minor");
    let t = back.track("pad").unwrap();
    assert_eq!(t.swing.map(|x| x.v), Some(62.0));
    assert_eq!(t.accent.len(), 2);
    assert_eq!(back.info.sections[0].key, "E major");
    assert_eq!(back.info.sections[1].key, "");
}

#[test]
fn songs_without_feel_or_keys_stay_as_they_were() {
    let mut e = T::new("feel_old").basic(8);
    e.run("section a 1-4");
    e.run(&format!("clip pad 1-2 bass notes \"{EIGHT}\""));
    let text = e.song().dumps();
    assert!(!text.contains("swing") && !text.contains("accent"), "{text}");
    assert_eq!(text.matches("key = ").count(), 1, "{text}");
    assert_eq!(Song::loads(&text, None).unwrap().dumps(), text);
    let s = e.song();
    assert_eq!(s.clip_note_stamp(&s.clips_on("pad")[0].1.clone()), "");
}

#[test]
fn bad_values_in_a_song_file_are_refused() {
    let mut e = T::new("feel_bad").basic(8);
    e.run(&format!("clip pad 1-2 bass notes \"{EIGHT}\" swing=60"));
    let text = e.song().dumps();
    assert!(Song::loads(&text.replace("swing = 60", "swing = 95"), None).is_err());
    assert!(Song::loads(&text.replace("swing = 60", "swing = 60\nkey = \"H minor\""), None).is_err());
}

#[test]
fn a_roll_edit_keeps_the_steps_swing_counts() {
    let mut e = T::new("feel_roll").basic(8);
    // every note is on an 8th, in a bar of 16 cells: swing counts 16ths here
    e.run("clip pad 1-1 bass notes \"1 . 3 . 5 . 1' . 1 . 3 . 5 . 1' .\" swing=60");
    e.run("roll pad 1 remove 1");
    let text = e.clips("pad")[0].notes.clone().unwrap();
    assert_eq!(text.split_whitespace().count(), 16, "{text}");
    // without swing or accents the text is written as short as it goes, as before
    e.run("clip pad 3-3 bass notes \"1 . 3 . 5 . 1' . 1 . 3 . 5 . 1' .\"");
    e.run("roll pad 3 remove 1");
    let text = e.clips("pad")[1].notes.clone().unwrap();
    assert_eq!(text.split_whitespace().count(), 8, "{text}");
}

#[test]
fn a_split_keeps_the_steps_swing_counts() {
    let mut e = T::new("feel_split").basic(8);
    e.run("clip pad 1-2 bass notes \"1 - 3 - 5 - 1' - 1 - 3 - 5 - 1' - | 1 - 3 - 5 - 1' - 1 - 3 - 5 - 1' -\" swing=60");
    e.run("clip split pad 2");
    let pads = e.clips("pad");
    assert_eq!(pads.len(), 2);
    let text = pads[1].notes.clone().unwrap();
    assert_eq!(text.split_whitespace().count(), 16, "{text}");
    assert_eq!(pads[1].swing.map(|s| s.v), Some(60.0));
}

#[test]
fn one_shot_pattern_takes_swing() {
    let mut e = T::new("pattern_swing").basic(8);
    e.run("pattern kick 1-1 hit \"x x x x\" swing=60");
    let beats: Vec<f64> = e.clips("kick").iter().map(|c| c.beat.v).collect();
    let want = [1.0, 2.2, 3.0, 4.2];
    assert_eq!(beats.len(), 4, "{beats:?}");
    for (b, w) in beats.iter().zip(want) {
        assert!((b - w).abs() < 1e-6, "{beats:?}");
    }
    // sixteen cells swing sixteenths: the same percent moves them half as far
    e.run("pattern kick 2-2 hit \"x x x x x x x x x x x x x x x x\" swing=60");
    let beats: Vec<f64> = e.clips("kick").iter().filter(|c| c.bars[0] == 2).map(|c| c.beat.v).collect();
    assert!((beats[1] - 1.3).abs() < 1e-6 && (beats[2] - 1.5).abs() < 1e-6, "{beats:?}");
    // 50 is what no swing= gives
    e.run("pattern kick 3-3 hit \"x x x x\" swing=50");
    e.run("pattern kick 4-4 hit \"x x x x\"");
    let at = |bar: i64| e.clips("kick").iter().filter(|c| c.bars[0] == bar).map(|c| (c.beat.v, c.beats.map(|b| b.v))).collect::<Vec<_>>();
    assert_eq!(at(3), at(4));
    e.fails("pattern kick 5-5 hit \"x x x x\" swing=49", "swing= is a percent from 50");
}

// ------------------------------------------------------------------ a key on a section or clip

#[test]
fn section_key_commands() {
    let mut e = T::new("section_key").basic(8);
    let out = e.run("section a 1-4 key=\"E major\" b 5-8").join("\n");
    assert!(out.contains("a 1-4 key E major"), "{out}");
    assert_eq!(e.song().info.sections[0].key, "E major");
    assert_eq!(e.song().info.sections[1].key, "");

    e.run("section b key=\"A minor\"");
    assert_eq!(e.song().info.sections[1].key, "A minor");
    // moving a section keeps its key
    e.run("section a 1-3");
    assert_eq!(e.song().info.sections[0].key, "E major");
    e.run("section a key=none");
    assert_eq!(e.song().info.sections[0].key, "");

    e.fails("section nope key=\"E major\"", "no section");
    e.fails("section a key=\"H minor\"", "write a root and a mode");
    // a name alone shows the section; an unknown name says how one is made
    assert_eq!(e.run("section a"), ["section a: bars 1-3"]);
    e.fails("section peak", "no section 'peak'; sections: a 1-3");
    e.fails("section peak", "To name bars: section peak <bars>");
    e.fails("section a 1-3 b", "give pairs of <name> <bars>");
}

#[test]
fn key_precedence_clip_then_section_then_song() {
    let mut e = T::new("key_order").basic(8);
    e.run("section a 1-4 key=\"E major\" b 5-8");
    e.run(&format!("clip pad 1-1 bass notes \"{EIGHT}\""));
    e.run(&format!("clip pad 2-2 bass notes \"{EIGHT}\" key=\"A minor\""));
    e.run(&format!("clip pad 5-5 bass notes \"{EIGHT}\""));
    let s = e.song();
    let keys: Vec<String> = s.clips_on("pad").iter().map(|(_, c)| s.clip_key(c).to_string()).collect();
    assert_eq!(keys, vec!["E major", "A minor", "C minor"]);
    let line = e.run("clip pad").join("\n");
    assert!(line.contains("key A minor"), "{line}");
    let line = e.run("roll pad 1").join("\n");
    assert!(line.contains("E major"), "{line}");

    e.run("clip set pad 2 key=none");
    let s = e.song();
    assert_eq!(s.clip_key(&s.clips_on("pad")[1].1.clone()), "E major");
    e.fails("clip set pad 2 key=\"H minor\"", "write a root and a mode");
}

#[test]
fn changing_a_section_key_reads_its_clips_again() {
    let mut e = T::new("key_again").basic(8);
    e.run("section a 1-4");
    e.run(&format!("clip pad 1-1 bass notes \"{EIGHT}\""));
    let before = e.clips("pad")[0].notes.clone();
    let s = e.song();
    assert_eq!(s.clip_key(&s.clips_on("pad")[0].1.clone()), "C minor");
    e.run("section a key=\"E major\"");
    let s = e.song();
    assert_eq!(s.clip_key(&s.clips_on("pad")[0].1.clone()), "E major");
    assert_ne!(s.clip_note_stamp(&s.clips_on("pad")[0].1.clone()), "");
    assert_eq!(e.clips("pad")[0].notes, before);
    e.run("section a key=none");
    let s = e.song();
    assert_eq!(s.clip_key(&s.clips_on("pad")[0].1.clone()), "C minor");
    assert_eq!(s.clip_note_stamp(&s.clips_on("pad")[0].1.clone()), "");
}

#[test]
fn a_split_across_sections_keeps_the_key_it_played_in() {
    let mut e = T::new("key_split").basic(8);
    e.run("section a 1-2 key=\"E major\" b 3-8");
    e.run("clip pad 1-4 bass notes \"1 . . . | 3 . . . | 5 . . . | 1 . . .\"");
    e.run("clip split pad 3");
    let s = e.song();
    let keys: Vec<String> = s.clips_on("pad").iter().map(|(_, c)| s.clip_key(c).to_string()).collect();
    assert_eq!(keys, vec!["E major", "E major"]);
    // the first part still follows its section: only the part that left it is pinned
    assert_eq!(s.clips_on("pad")[0].1.key, "");
    assert_eq!(s.clips_on("pad")[1].1.key, "E major");
}

#[test]
fn a_frozen_track_refuses_new_swing_and_a_new_section_key() {
    let mut e = T::new("freeze_feel").basic(4);
    e.run("section a 1-4");
    e.run("clip pad 1-1 bass notes \"1 3 5 1'\"");
    e.run("track freeze pad");
    e.fails("track set pad swing=60", "pad is frozen");
    e.fails("track set pad accent=\"1 .5\"", "pad is frozen");
    e.fails("section a key=\"E major\"", "pad is frozen");
    e.run("track unfreeze pad");
    e.run("section a key=\"E major\"");
    e.run("track set pad swing=60");
}

// ---------------------------------------------------------------- repeats
/// Two tracks of notes, a shaker of hits and a pad, with named sections.
fn repeats_song(name: &str) -> T {
    let mut e = T::new(name).basic(40);
    e.run("track add lead");
    e.run("track add shaker");
    e.run("section intro 1-8 trail 9-16 ruins 17-24 chase 25-32 last 33-40");
    e.run("clip lead 1-8 hit notes \"7 7 7 7\" octave=4");
    e.run("clip lead 9-16 hit notes \"1 3 5 3 | 5 3 1 3 | 2 4 6 4 | 7 6 5 3\" octave=4");
    e.run("clip bass_a 9-16 hit notes \"1 . . . | 5 . . .\" octave=2");
    e.run("clip lead 17-24 hit notes \"5 5 3 3\" octave=4");
    e.run("clip bass_a 17-24 hit notes \"3 . . . | 4 . . .\" octave=2");
    e.run("pattern shaker 9-16 hit \"x x x x x x x x\"");
    e.run("pattern shaker 17-24 hit \"x - x - x - x -\"");
    e
}

fn line_of(out: &[String], start: &str) -> String {
    out.iter().find(|l| l.starts_with(start)).cloned().unwrap_or_else(|| panic!("no line '{start}' in {out:?}"))
}

#[test]
fn repeats_finds_a_copied_section() {
    let mut e = repeats_song("rep_copy");
    e.run("clip copy lead 9-16 to 25");
    e.run("clip copy bass_a 9-16 to 25");
    e.run("clip copy shaker 9-16 to 25");
    let out = e.run("repeats all");
    assert_eq!(line_of(&out, "chase (25-32):"), "chase (25-32): 8 of 8 bars repeat trail (9-16) on 3 of 3 tracks: bass_a, lead, shaker");
    assert_eq!(line_of(&out, "ruins (17-24):"), "ruins (17-24): nothing repeats an earlier section");
    assert_eq!(out.last().unwrap(), "8 of 32 bars repeat an earlier section on most tracks");
    // one section, by name or bars
    let one = e.run("repeats chase");
    assert_eq!(one, v(&[
        "chase (25-32): 8 of 8 bars repeat trail (9-16) on 3 of 3 tracks: bass_a, lead, shaker",
        "chase (25-32): every track loops every 4 bars",
        "8 of 8 bars repeat an earlier section on most tracks",
    ]));
    assert!(e.run("repeats 25-32")[0].starts_with("chase (25-32): 8 of 8"));
    // the first section has nothing before it
    assert!(!out.iter().any(|l| l.starts_with("intro") && l.contains(" repeat")), "{out:?}");
    e.fails("repeats nowhere", "is not bars");
    e.fails("repeats 1-8 9-16", "repeats [");
}

#[test]
fn repeats_reads_one_track_repeating_as_one_track() {
    let mut e = repeats_song("rep_shaker");
    e.run("clip lead 25-32 hit notes \"6 6 2 2\" octave=4");
    e.run("clip bass_a 25-32 hit notes \"2 . . . | 6 . . .\" octave=2");
    e.run("clip copy shaker 9-16 to 25");
    let out = e.run("repeats chase");
    assert_eq!(out[0], "chase (25-32): 8 of 8 bars repeat trail (9-16) on 1 of 3 tracks: shaker");
    assert_eq!(out.last().unwrap(), "0 of 8 bars repeat an earlier section on most tracks");
}

#[test]
fn repeats_counts_changed_copies_as_changed() {
    let mut e = repeats_song("rep_changed");
    e.run("clip copy lead 9-16 to 25 steps=2");
    e.run("clip copy bass_a 9-16 to 25 octave=1");
    let out = e.run("repeats chase");
    assert_eq!(out[0], "chase (25-32): nothing repeats an earlier section");
}

#[test]
fn repeats_splits_a_song_without_sections_in_8_bar_blocks() {
    let mut e = T::new("rep_blocks").basic(32);
    e.run("clip kick 1-8 hit notes \"1 2 3 4 | 5 6 7 1\" octave=2");
    e.run("clip kick 9-16 hit notes \"7 6 5 4 | 3 2 1 7\" octave=2");
    e.run("clip copy kick 1-8 to 17");
    let out = e.run("repeats");
    assert_eq!(line_of(&out, "bars 17-24:"), "bars 17-24: 8 of 8 bars repeat bars 1-8 on 1 of 1 tracks: kick");
    assert_eq!(line_of(&out, "bars 9-16:"), "bars 9-16: nothing repeats an earlier section");
}

#[test]
fn repeats_names_only_loops_when_every_track_loops() {
    let mut e = T::new("rep_loop").basic(16);
    e.run("section a 1-8 b 9-16");
    e.run("clip kick 9-16 hit notes \"1 2 3 4\" octave=2");
    e.run("clip bass_a 9-16 hit notes \"1 . 5 . | 3 . 5 .\" octave=2");
    let out = e.run("repeats b");
    assert_eq!(line_of(&out, "b (9-16): every"), "b (9-16): every track loops every 2 bars");
    // a track that doesn't loop takes the line away
    e.run("clip pad 9-16 hit notes \"1 2 3 4 | 2 3 4 5 | 3 4 5 6 | 4 5 6 7 | 5 6 7 1 | 6 7 1 2 | 7 1 2 3 | 1 3 5 7\" octave=3");
    assert!(!e.run("repeats b").iter().any(|l| l.contains("every track loops")));
}

#[test]
fn repeats_ignores_a_bed_and_one_long_clip() {
    let mut e = T::new("rep_bed").basic(40);
    e.run("section a 1-8 b 9-16 c 17-24 d 25-32 e 33-40");
    // one long clip: its bars are the same as each other but nothing was copied
    e.run("clip kick 1-40 hit notes \"1 2 3 4\" octave=2");
    // a bed: one sample in long clips through the whole song
    for bars in ["1-8", "9-24", "25-32", "33-40"] {
        e.run(&format!("clip pad {bars} pad loop"));
    }
    let out = e.run("repeats all");
    assert!(out.iter().all(|l| !l.contains("repeat ") || l.contains("0 of")), "{out:?}");
    assert!(out.iter().all(|l| !l.contains(" pad")), "{out:?}");
}

#[test]
fn repeats_compares_step_hits_by_slice_and_place() {
    let mut e = T::new("rep_hits").basic(16);
    e.run("section a 1-8 b 9-16");
    e.run("pattern kick 1-8 bass \"0 - 3 -\"");
    e.run("pattern kick 9-16 bass \"0 - 3 -\"");
    assert!(e.run("repeats b")[0].starts_with("b (9-16): 8 of 8 bars repeat a (1-8) on 1 of 1 tracks"));
    e.run("clip remove kick 9-16");
    e.run("pattern kick 9-16 bass \"0 - 4 -\"");
    assert!(e.run("repeats b")[0].contains("nothing repeats"));
}

#[test]
fn done_refuses_a_song_that_mostly_repeats_until_it_changes() {
    let mut e = repeats_song("rep_done");
    e.fails("done \"built\"", "no render of the whole song");
    e.run("track set lead vol=-1");
    e.run("done \"built\"");
    e.run("clip remove lead 1-8");
    let quiet = e.run("done \"first pass\"");
    assert_eq!(quiet.len(), 1, "{quiet:?}");
    e.run("clip copy lead 9-24 to 25");
    e.run("clip copy bass_a 9-24 to 25");
    e.run("clip copy shaker 9-24 to 25");
    let text = e.fails("done \"second pass\"", "1. only repeats: 6 of the song's 32 sounding bars are new");
    assert!(text.starts_with("not done: 1 thing to fix first, the worst first; done goes through when it is gone:"), "{text}");
    assert!(text.contains(&format!("fix these too; {}:\n- ", music_model::quality::ONCE_HOW)), "{text}");
    // saying done again changes nothing
    e.fails("done \"second pass\"", "1. only repeats");
    // the copies go: what is left stopped done once already, so it goes through
    e.run("clip remove lead 25-40");
    e.run("clip remove bass_a 25-40");
    e.run("clip remove shaker 25-40");
    let out = e.run("done \"second pass\"");
    assert!(out[0].starts_with("turn done"), "{out:?}");
    assert!(out[1..].iter().all(|l| l.starts_with("still unresolved: ")), "{out:?}");
}

#[test]
fn done_says_when_the_last_render_has_problems_and_never_refuses() {
    let mut e = T::new("done_render").basic(8);
    let quiet = e.run("done \"first pass\"");
    assert_eq!(quiet.len(), 1, "no render yet: {quiet:?}");
    // 12 s of a full-scale square wave as the song's last render, a 16-bit stereo WAV
    let frames = 48000u32 * 12;
    let bytes = frames * 4;
    let mut wav = Vec::with_capacity(44 + bytes as usize);
    for (a, b) in [(b"RIFF", 36 + bytes), (b"WAVE", 0)] {
        wav.extend_from_slice(a);
        if a == b"RIFF" {
            wav.extend_from_slice(&b.to_le_bytes());
        }
    }
    wav.extend_from_slice(b"fmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&48000u32.to_le_bytes());
    wav.extend_from_slice(&192000u32.to_le_bytes());
    wav.extend_from_slice(&4u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&bytes.to_le_bytes());
    for i in 0..frames {
        let v: i16 = if i % 200 < 100 { 29000 } else { -29000 };
        wav.extend_from_slice(&v.to_le_bytes());
        wav.extend_from_slice(&v.to_le_bytes());
    }
    let renders = e.s.layout().renders;
    std::fs::create_dir_all(&renders).unwrap();
    std::fs::write(renders.join("t_all.wav"), &wav).unwrap();
    e.run("track add other");
    let out = e.run("done \"second pass\"");
    assert!(out[0].starts_with("turn done"), "{out:?}");
    let line = out.last().unwrap();
    assert!(line.starts_with("the last render has problems (") && line.contains("low crest") && line.ends_with("; levels lists them"), "{out:?}");
}

// ---------------------------------------------------------------- clip copy that changes the notes
#[test]
fn clip_copy_every_track_changes_the_notes_and_keeps_the_rest() {
    let mut e = copy_song("copy_all", "1 2 3 5");
    e.run("clip pad 1-2 pad");
    e.run("clip copy * 1-2 to 9 steps=2");
    let (kick, pad) = (e.clips("kick"), e.clips("pad"));
    assert_eq!((kick.len(), pad.len()), (2, 2));
    assert_ne!(kick[1].notes, kick[0].notes);
    assert_eq!(pad[1].sample, pad[0].sample);
}

#[test]
fn a_split_piece_keeps_the_key_of_the_clip_it_came_from() {
    let mut e = T::new("split_key").basic(16);
    e.run("section a 1-8");
    e.run("section b 9-16 key=\"E major\"");
    e.run("clip kick 5-12 hit notes \"1 2 3 5\" octave=3");
    e.run("clip remove kick 9-10 cut");
    let clips = e.clips("kick");
    let last = clips.iter().max_by_key(|c| c.bars[0]).unwrap();
    assert_eq!(last.bars[0], 11);
    assert_eq!(e.song().clip_key(last), "C minor");
}

fn copy_song(name: &str, notes: &str) -> T {
    let mut e = T::new(name).basic(16);
    e.run(&format!("clip kick 1-2 hit notes \"{notes}\" octave=3"));
    e
}

fn copied_notes(e: &T) -> String {
    let clips = e.clips("kick");
    clips[1].notes.clone().unwrap()
}

#[test]
fn clip_copy_steps_moves_scale_degrees() {
    let mut e = copy_song("copy_steps", "1 3 5 7");
    let out = e.run("clip copy kick 1-2 to 9 steps=2");
    assert_eq!(out[1], "changed the copies: steps=2");
    assert_eq!(copied_notes(&e), "3 5 7 2'");
    // down, across the octave
    let mut e = copy_song("copy_down", "1 2 3 4");
    e.run("clip copy kick 1-2 to 9 steps=-1");
    assert_eq!(copied_notes(&e), "7, 1 2 3");
}

#[test]
fn clip_copy_steps_keeps_a_note_between_scale_notes_between_scale_notes() {
    // C minor: n3 is E natural, a half step over the Eb of the scale; a step up is F and a half
    // step, F#, which the note text writes #4
    let mut e = copy_song("copy_acc", "n3 . . .");
    e.run("clip copy kick 1-2 to 9 steps=1");
    assert_eq!(copied_notes(&e), "#4");
}

#[test]
fn clip_copy_octave_shifts_the_clip() {
    let mut e = copy_song("copy_oct", "1 3 5 7");
    e.run("clip copy kick 1-2 to 9 octave=-1");
    let clips = e.clips("kick");
    assert_eq!((clips[1].octave, clips[1].notes.clone().unwrap()), (2, "1 3 5 7".to_string()));
    e.fails("clip copy kick 1-2 to 9 octave=7", "octaves run -1 to 8");
}

#[test]
fn clip_copy_thin_removes_weak_off_beat_notes_the_same_way_every_time() {
    let notes = "1v100 2v40 3v100 4v40 5v100 6v40 7v100 1'v40";
    let mut e = copy_song("copy_thin", notes);
    let out = e.run("clip copy kick 1-2 to 9 thin=50");
    assert_eq!(out[1], "changed the copies: thin=50 (removed 4 of 8 notes)");
    let a = copied_notes(&e);
    assert_eq!(a, "1v100 - 3v100 - 5v100 - 7v100 -");
    e.run("undo");
    e.run("clip copy kick 1-2 to 9 thin=50");
    assert_eq!(copied_notes(&e), a);
    // a seed picks among notes that are otherwise alike
    let mut e = copy_song("copy_seed", "1 2 3 4 5 6 7 1' 1 2 3 4 5 6 7 1'");
    e.run("clip copy kick 1-2 to 9 thin=40 seed=1");
    let one = copied_notes(&e);
    e.run("undo");
    e.run("clip copy kick 1-2 to 9 thin=40 seed=2");
    assert_ne!(copied_notes(&e), one);
    e.fails("clip copy kick 1-2 to 9 thin=120", "thin");
    e.fails("clip copy kick 1-2 to 9 seed=3", "seed= goes with thin=");
}

#[test]
fn clip_copy_flip_plays_the_pitches_backwards_on_the_same_rhythm() {
    let mut e = copy_song("copy_flip", "1 . 3 - 5 7 . .");
    e.run("clip copy kick 1-2 to 9 flip");
    assert_eq!(copied_notes(&e), "7 . 5 - 3 1 . .");
    // two clips copied together reverse as one phrase
    let mut e = T::new("copy_flip2").basic(16);
    e.run("clip kick 1 hit notes \"1 2\" octave=3");
    e.run("clip kick 2 hit notes \"3 4\" octave=3");
    e.run("clip copy kick 1-2 to 9 flip");
    let clips = e.clips("kick");
    assert_eq!((clips[2].notes.clone().unwrap(), clips[3].notes.clone().unwrap()), ("4 3".to_string(), "2 1".to_string()));
}

#[test]
fn clip_copy_changes_refuse_audio_and_pattern_clips_and_clip_move() {
    let mut e = T::new("copy_refuse").basic(16);
    e.run("clip kick 1 hit");
    e.fails("clip copy kick 1 to 9 steps=1", "the kick clip at bar 9 is an audio clip");
    e.fails("clip copy kick 1 to 9 flip", "change notes");
    e.run("pattern new beat bars=1 step=1/8");
    e.run("pattern row beat kick \"x - x - x - x -\" sample=hit");
    e.run("pattern clip beat kick 3");
    e.fails("clip copy kick 3 to 9 octave=1", "pattern clip");
    e.run("clip remove kick");
    e.run("clip kick 1-2 hit notes \"1 2 3 4\" octave=3");
    e.fails("clip move kick 1-2 to 9 steps=1", "are for clip copy");
    e.fails("clip copy kick 1-2 to 9 steps=x", "whole number");
}

#[test]
fn clip_copy_changes_save_as_note_clips() {
    let mut e = copy_song("copy_saved", "1v110 - 5v85 3v95");
    e.run("clip copy kick 1-2 to 9 steps=1 octave=1 thin=25 flip");
    let saved = e.song();
    let c = &saved.clips[1];
    assert_eq!(c.octave, 4);
    // the song file reads back byte for byte
    let text = e.text().unwrap();
    assert_eq!(Song::loads(&text, Some(&e.path)).unwrap().dumps(), text);
    // the piano roll's view of the copy
    let listed = e.run("roll kick 9");
    assert!(listed[0].contains("note"), "{listed:?}");
    e.run("undo");
    assert_eq!(e.clips("kick").len(), 1);
}

// ---------------------------------------------------------------- slices in words
#[test]
fn slice_words_show_after_chop_and_in_slice() {
    let mut e = T::new("slice_words").basic(8);
    let b = e.files["bass"].clone();
    let out = e.run(&format!("sample wbass \"{b}\" chop beats 1"));
    assert_eq!(line_of(&out, "wbass: 8 slices"), "wbass: 8 slices");
    assert!(out.iter().any(|l| l == " 0  0.000 s  low hit, loud"), "{out:?}");
    assert!(out.iter().any(|l| l == " 1  0.500 s  high tail, quiet"), "{out:?}");
    let out = e.run("slice wbass");
    assert_eq!(out[0], "wbass: 8 slices");
    assert_eq!(out.len(), 9);
    // a chop the slice command makes says the same; a moved point stays one short line
    assert_eq!(e.run("slice wbass equal 4")[0], "wbass: 4 slices");
    assert!(e.run("slice wbass add 0.25s")[0].starts_with("wbass: 5 slices (0-4)"));
    // no chop: nothing to describe
    let out = e.run(&format!("sample wplain \"{b}\""));
    assert_eq!(out.len(), 2, "{out:?}");
    assert_eq!(e.run("slice wplain"), v(&["wplain: no slices"]));
}

#[test]
fn pitchfix_takes_what_it_is_not_given_from_the_songs_key() {
    let chain = |e: &T| e.song().tracks.iter().find(|t| t.name == "v").unwrap().fx.clone();
    let mut e = T::new("pitchfix_key");
    e.run("new key=\"A minor\" bpm=120 bars=8");
    e.run("track add v");
    e.run("fx v add pitchfix");
    assert_eq!(chain(&e), ["pitchfix root=A scale=minor"]);
    e.run("fx v set 1 pitchfix speed=20ms");
    assert_eq!(chain(&e), ["pitchfix speed=20ms root=A scale=minor"]);
    e.run("fx v remove 1");
    // what is given stays
    e.run("fx v add pitchfix root=D scale=major");
    assert_eq!(chain(&e), ["pitchfix root=D scale=major"]);
    e.run("fx v remove 1");
    e.run("fx v add pitchfix root=D");
    assert_eq!(chain(&e), ["pitchfix root=D scale=minor"]);
    e.run("fx v remove 1");
    e.run("fx v add pitchfix scale=major");
    assert_eq!(chain(&e), ["pitchfix scale=major root=A"]);
    e.run("fx v remove 1");
    e.run("fx v add pitchfix scale=chromatic");
    assert_eq!(chain(&e), ["pitchfix scale=chromatic"]);
    e.run("fx v remove 1");
    // a flat key root reads as the sharp name; a mode becomes its notes
    e.run("song key=\"Bb major\"");
    e.run("fx v add pitchfix");
    assert_eq!(chain(&e), ["pitchfix root=A# scale=major"]);
    e.run("fx v remove 1");
    e.run("song key=\"D dorian\"");
    e.run("fx v add pitchfix");
    assert_eq!(chain(&e), ["pitchfix root=D scale=custom note_cs=0 note_ds=0 note_fs=0 note_gs=0 note_as=0"]);
}

#[test]
fn pitchfix_with_no_key_says_to_set_one() {
    let mut e = T::new("pitchfix_no_key");
    e.run("new bpm=120 bars=8");
    e.run("track add v");
    e.fails("fx v add pitchfix", "song key=");
    e.fails("fx v add pitchfix root=A", "song key=");
    e.run("fx v add pitchfix root=A scale=minor");
    e.run("fx v remove 1");
    e.run("fx v add pitchfix scale=chromatic");
}

#[test]
fn repeats_in_note_text_and_step_lines_are_written_out() {
    let mut e = T::new("repeats").basic(8);
    // a note clip: the song holds the written-out text
    e.run("clip pad 1-2 bass notes \"(#2 -)*8 | 1 . -*2\"");
    assert_eq!(e.clips("pad")[0].notes.as_deref(), Some("#2 - #2 - #2 - #2 - #2 - #2 - #2 - #2 - | 1 . - -"));
    // whole bars repeat as bars
    e.run("clip pad 3-6 bass notes \"(1 . 3 . | 5 . . .)*2\"");
    assert_eq!(e.clips("pad")[1].notes.as_deref(), Some("1 . 3 . | 5 . . . | 1 . 3 . | 5 . . ."));
    // text with no repeat is kept as typed
    e.run("clip pad 7 bass notes \"1 .  3 .\"");
    assert_eq!(e.clips("pad")[2].notes.as_deref(), Some("1 .  3 ."));
    e.fails("clip pad 8 bass notes \"(1 -)*\"", "notes: '(1 -)' needs *<times> after it");
    // a wrong count says how far off it is, and shows the bar
    e.fails("clip pad 8 bass notes \"(1 -)*8 5\"", "bar 1 has 17 steps, 1 more than 16; it lands on bar 8, which is 4/4 and takes 1, 2, 3, 4, 6");
    e.fails("clip pad 8 bass notes \"(1 -)*8 5\"", "or 192 steps. The bar: 1 - 1 - 1 - 1 - 1 - 1 - 1 - 1 - 5");
    // a group with no count is there once; a repeat around every voice repeats each
    e.run("clip pad 7-8 bass notes \"(1 - | 5 -)\"");
    assert_eq!(e.clips("pad").last().unwrap().notes.as_deref(), Some("1 - | 5 -"));
    e.run("undo");
    e.run("clip pad 7-8 bass notes \"(1 - ; 5 -)*2\"");
    assert_eq!(e.clips("pad").last().unwrap().notes.as_deref(), Some("1 - | 1 - ; 5 - | 5 -"));
    e.run("undo");
    e.fails("clip pad 8 bass notes \"1 - | (1 - ; 5 -)*2\"", "has to be the whole text; here, repeat inside each voice: (1 - | 5 -)*4 ; (3 - | 7 -)*4");
    e.fails("clip pad 8 bass notes \"(1 -)*7\"", "bar 1 has 14 steps, 2 fewer than 16");
    // a one-line pattern
    e.run("pattern kick 1-2 hit \"(x - - -)*4\"");
    assert_eq!(e.clips("kick").len(), 8);
    e.fails("pattern kick 3-4 hit \"(x -)*9\"", "bar 1 of the pattern has 18 steps, 2 more than 16; a bar needs");
    // a pattern's row and its notes
    e.run("pattern new beat");
    e.run("pattern row beat kick sample=hit \"(x - - -)*4\"");
    e.run("pattern notes beat pad sample=bass \"(1 . 5 .)*2\"");
    let p = e.song().patterns[0].clone();
    assert_eq!(p.rows[0].steps, "x - - - x - - - x - - - x - - -");
    assert_eq!(p.notes[0].notes, "1 . 5 . 1 . 5 .");
    e.fails("pattern row beat kick \"(x -)*9\"", "the row has 18 steps; the pattern has 16");
}

#[test]
fn track_pan_is_percent_and_takes_the_stored_value_too() {
    let mut e = T::new("track_pan").basic(4);
    let pan = |e: &T, t: &str| e.song().track(t).unwrap().pan.v;
    e.run("track add gtr_l vol=-6 pan=-70");
    assert_eq!(pan(&e, "gtr_l"), -0.7);
    e.run("track set pad pan=100");
    assert_eq!(pan(&e, "pad"), 1.0);
    e.run("track set pad pan=35%");
    assert_eq!(pan(&e, "pad"), 0.35);
    e.run("track set pad pan=1%");
    assert_eq!(pan(&e, "pad"), 0.01);
    // -1 to 1 with no % is the stored value
    e.run("track set pad pan=0.3");
    assert_eq!(pan(&e, "pad"), 0.3);
    e.run("track set pad pan=-1");
    assert_eq!(pan(&e, "pad"), -1.0);
    e.run("track set pad pan=0");
    assert_eq!(pan(&e, "pad"), 0.0);
    e.fails("track set pad pan=150", "pan: 150 is outside -100 .. 100");
    e.fails("track set pad pan=-101%", "pan: -101 is outside -100 .. 100");
    e.fails("track set pad pan=left", "pan: 'left' is not a number");
    // automation takes the same values
    let out = e.run("automate pad pan 1:-70 2:0.5 3:100%");
    assert_eq!(out, ["automated pad pan: 1:-0.7, 2:0.5, 3:1"]);
    let lane = e.song().automation.iter().find(|a| a.track == "pad" && a.param == "pan").unwrap().clone();
    assert_eq!(lane.points.iter().map(|p| p.value.v).collect::<Vec<_>>(), [-0.7, 0.5, 1.0]);
    e.fails("automate pad pan 1:-170", "pan: -170 is outside -100 .. 100");
    e.run("automate kick pan lfo square 0.5hz depth=50");
    let lfo = e.song().automation.iter().find(|a| a.track == "kick").unwrap().lfo.clone().unwrap();
    assert_eq!(lfo.depth.v, 0.5);
}

// ---------------------------------------------------------------- what agents stumbled on
#[test]
fn eq_add_makes_the_eq_when_the_track_has_none_as_one_undo_step() {
    let mut e = T::new("eq_first_band").basic(4);
    let before = e.text();
    let out = e.run("eq pad add lowcut 120Hz");
    assert_eq!(out[0], "pad had no eq: added one as effect 1");
    assert!(out.iter().any(|l| l.contains("lowcut") && l.contains("120")), "{out:?}");
    assert_eq!(e.song().track("pad").unwrap().fx.len(), 1);
    // one undo takes the band and the eq out together
    e.run("undo");
    assert_eq!(e.text(), before);
    // any other eq command on a track with no eq says what makes one
    e.fails("eq pad set 1 freq=200Hz", "pad has no eq yet: eq pad add <mode> <freq> makes one with its first band");
    // a second band goes on the eq that is there, with no word about a new one
    e.run("eq pad add lowcut 120Hz");
    let out = e.run("eq pad add bell 3kHz gain=-2");
    assert!(!out.iter().any(|l| l.contains("had no eq")), "{out:?}");
    assert_eq!(e.song().track("pad").unwrap().fx.len(), 1);
}

#[test]
fn track_add_with_a_new_group_name_makes_the_group() {
    let mut e = T::new("group_made").basic(4);
    let out = e.run("track add snare group=drums");
    assert!(out.iter().any(|l| l == "made group drums (it had no track; snare feeds it)"), "{out:?}");
    let song = e.song();
    assert_eq!((song.track("drums").unwrap().kind.as_str(), song.track("snare").unwrap().group.as_str()), ("group", "drums"));
    // the group is there now: the next track joins it with no word about making it
    let out = e.run("track add hat group=drums");
    assert!(!out.iter().any(|l| l.contains("made group")), "{out:?}");
    // track set makes one too
    let out = e.run("track set pad group=music");
    assert!(out.iter().any(|l| l.contains("made group music")), "{out:?}");
    // a plain track's name is no group: the error says what to do
    let err = e.fails("track add clap group=kick", "group=kick: 'kick' is a plain track, not a group");
    assert!(err.contains("group=<new name> makes it") && err.contains("send clap kick <dB>"), "{err}");
    assert!(e.song().track("clap").is_err());
}

#[test]
fn a_note_clips_velocity_takes_a_number_a_percent_or_a_share() {
    let mut e = T::new("clip_vel").basic(4);
    e.run("clip pad 1-2 bass notes \"1 . 5 .\"");
    let vel = |e: &T| e.clips("pad")[0].velocity;
    for (text, want) in [("0.5", 64), ("50%", 64), ("100%", 127), ("1.0", 127), ("90", 90), ("1", 1), ("1%", 1)] {
        let out = e.run(&format!("clip set pad 1 vel={text}"));
        assert_eq!(vel(&e), want, "vel={text}");
        // the reply shows a velocity that is not full
        assert_eq!(out[0].contains(&format!("vel {want}")), want != 127, "{out:?}");
    }
    for bad in ["0", "0.0", "128", "150%", "0%", "1.5", "loud", "-3"] {
        e.fails(&format!("clip set pad 1 vel={bad}"), "vel is 1 to 127 (127 is full), or a share of full: vel=50% or vel=0.5");
    }
    e.run("clip pad 3-4 bass notes \"1 . 5 .\" vel=25%");
    assert_eq!(e.clips("pad")[1].velocity, 32);
}

#[test]
fn a_note_clips_reply_counts_its_notes_and_the_list_shows_the_text() {
    let mut e = T::new("clip_brief").basic(8);
    let out = e.run("clip pad 1-4 bass notes \"1 . 3 5 | 5, - - -\" swing=56");
    assert_eq!(out[0], "clip [0] on pad: bar 1, to the end of bar 4, bass, 4 notes over 2 bars, G0 to G1, octave 1, swing 56");
    assert!(out[1].starts_with("  bass: "), "{out:?}");
    // a changed clip answers the same way; the warning about its key stays
    let out = e.run("clip set pad 1 notes=\"1 #1 - -\"");
    assert_eq!(out[0], "clip [0] on pad: bar 1, to the end of bar 4, bass, 2 notes over 1 bar, C1 to C#1, octave 1, swing 56");
    assert!(out[1].contains("outside C minor"), "{out:?}");
    let out = e.run("clip set pad 1 notes=\"- - - -\"");
    assert!(out[0].contains("0 notes over 1 bar (all rests: the clip is silent)"), "{out:?}");
    let out = e.run("clip set pad 1 notes=\"1 - 1 -\" octave=3");
    assert!(out[0].contains("2 notes over 1 bar, all C3, octave 3"), "{out:?}");
    // the list of a track's clips keeps the note text
    assert_eq!(e.run("clip pad")[1], "  [0] bar 1, to the end of bar 4, bass, notes \"1 - 1 -\", octave 3, swing 56");
    // an audio clip's reply is as it was
    assert_eq!(e.run("clip kick 1-8 hit loop gain=-3")[0], "clip [1] on kick: bar 1, to the end of bar 8, hit, loop, gain -3 dB");
}

#[test]
fn a_command_that_names_bars_inside_a_long_clip_says_how_to_reach_it() {
    let mut e = T::new("clip_through").basic(16);
    e.run("clip pad 3-10 bass notes \"1 . 5 .\"");
    let err = e.fails("clip remove pad 7-10", "no clips on pad start in bars 7-10. Clip [0] of bars 3-10 plays into them");
    assert!(err.contains("clip remove pad 3 removes it whole; clip remove pad 7-10 cut removes only bars 7-10"), "{err}");
    let err = e.fails("clip set pad 7 vel=50%", "no pad clip starts at bar 7. Clip [0] of bars 3-10 plays through it");
    assert!(err.contains("clip set pad 3 ... changes it whole; clip split pad 7 cuts there first"), "{err}");
    let err = e.fails("clip move pad 7-10 to 11", "no clips on pad start in bars 7-10. Clip [0] of bars 3-10 plays into them");
    assert!(err.contains("clip split pad 7 cuts there first"), "{err}");
    // the commands the errors name work
    e.run("clip remove pad 7-10 cut");
    assert_eq!(e.clips("pad").iter().map(|c| c.bars).collect::<Vec<_>>(), [[3, 6]]);
    e.run("clip split pad 5");
    e.run("clip set pad 5 vel=50%");
    assert_eq!(e.clips("pad").iter().map(|c| (c.bars, c.velocity)).collect::<Vec<_>>(), [([3, 4], 127), ([5, 6], 64)]);
}

#[test]
fn a_note_clip_with_no_sample_and_a_sample_the_song_lacks_say_what_to_run() {
    let mut e = T::new("clip_no_sample").basic(4);
    // a track with no instrument: the note clip needs a sample, or the track an instrument
    let err = e.fails("clip pad 1-2 notes \"1 . 5 .\"", "pad has no instrument, so its note clips play a sample: clip pad 1-2 <sample> notes \"...\"");
    assert!(err.contains("track set pad instrument=\"<name>\" (instruments <words> finds one)"), "{err}");
    // the note text left out is still the error it was
    e.fails("clip pad 1-2 bass notes", "notes needs the note text in quotes");
    // a sample the song doesn't have: how one is added
    let err = e.fails("clip kick 1 kick_main", "no sample 'kick_main'; samples: bass, hit, pad");
    assert!(err.contains("Add it first: sample kick_main <library id or file> (find <words> lists the library ids)"), "{err}");
    let err = e.fails("sample kick_main", "no sample 'kick_main'; samples: bass, hit, pad");
    assert!(err.contains("To add it: sample kick_main <library id or file> (find kick main lists the library ids)"), "{err}");
}

#[test]
fn help_is_short_for_a_long_command_and_whole_by_word_or_all() {
    let mut e = T::new("help_forms");
    e.run("new bars=4");
    let cmd = commands::lookup("clip").unwrap();
    let whole = e.run("help clip all");
    assert!(whole[0].starts_with("clip: Place a clip. An audio clip plays a sample") && whole[0].ends_with(cmd.about), "{}", whole[0]);
    assert_eq!(whole.len(), 2 + cmd.usage.len() + cmd.examples.len());
    // the short form: the first sentence, every usage line, three examples, and where the rest is
    let short = e.run("help clip");
    assert_eq!(short[0], "clip: Place a clip.");
    assert_eq!(short.len(), 3 + cmd.usage.len() + 3);
    for u in cmd.usage {
        assert!(short.contains(&format!("  {u}")), "{u}");
    }
    let last = short.last().unwrap();
    assert!(last.contains("help clip <word>") && last.contains("remove, move, copy, set, split, stretch, crossfade, warp, take") && last.contains("help clip all gives everything"), "{last}");
    assert!(short.join("\n").len() * 2 < whole.join("\n").len(), "{} of {}", short.join("\n").len(), whole.join("\n").len());
    // one word: its usage lines, the sentences that name it, its examples
    let split = e.run("help clip split");
    assert_eq!(split[0], "clip split:");
    assert!(split.contains(&"  clip split <track> <bar:beat> [clip=<index,...>]".to_string()), "{split:?}");
    assert!(split.iter().any(|l| l.contains("split cuts every clip on the track that plays across the point")), "{split:?}");
    assert!(split.contains(&"  clip split pad 13:3".to_string()) && !split.iter().any(|l| l.contains("clip warp")), "{split:?}");
    let vel = e.run("help clip vel=");
    assert!(vel.iter().any(|l| l.contains("vel= is a note clip's velocity: 1 to 127 (127 is full), or a share of full as vel=50% or vel=0.5")), "{vel:?}");
    e.fails("help clip zebra", "help clip says nothing about 'zebra'; its forms: remove, move, copy, set");
    // every sentence of the long helps is under some word of it, so nothing is out of reach
    for name in ["clip", "track", "pattern", "roll", "fx", "automate"] {
        let c = commands::lookup(name).unwrap();
        let whole = e.run(&format!("help {name} all")).join("\n");
        assert!(whole.contains(c.about) && c.usage.iter().chain(c.examples).all(|t| whole.contains(t)), "{name}");
    }
    // a short help is whole as it always was
    let song = e.run("help song");
    assert!(song[0].starts_with("song: Show or change the song's tempo") && song.contains(&"examples:".to_string()) && !song.last().unwrap().contains("short form"), "{song:?}");
}

#[test]
fn a_tool_named_in_a_batch_says_the_tool_call_to_make() {
    use music_model::commands::tool_call;
    let args = |a: &[&str]| a.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(
        tool_call("levels", &args(&["render=all"])),
        "levels is its own tool, not a command for run. Take this line out of the batch and call the levels tool with {\"render\": \"all\"}."
    );
    assert!(tool_call("levels", &args(&["9-16"])).ends_with("call the levels tool with {\"render\": \"9-16\"}."));
    assert!(tool_call("levels", &[]).ends_with("call the levels tool with no arguments."));
    assert!(tool_call("levels", &args(&["source=live"])).ends_with("with {\"source\": \"live\"}."));
    assert!(tool_call("guide", &args(&["tracks"])).ends_with("call the guide tool with {\"topic\": \"tracks\"}."));
    assert!(tool_call("status", &[]).ends_with("call the status tool with no arguments."));
    // with no program behind the session, the batch line fails with that text
    let mut e = T::new("tool_in_batch").basic(4);
    e.fails("guide tracks", "call the guide tool with {\"topic\": \"tracks\"}");
    e.fails("levels", "call the levels tool with no arguments");
}

/// The notes a note clip plays from its start: (tick, length in ticks), 48 ticks a beat.
fn played_ticks(song: &Song, c: &Clip) -> Vec<(i64, i64)> {
    let text = music_model::roll::Text::read(c.notes.as_deref().unwrap()).unwrap();
    let (t0, t1) = song.clip_span(c);
    let t = song.timing();
    let beats = t.time_beat(t1) - t.time_beat(t0);
    let ticks = (beats * 48.0).round() as i64;
    text.played(&song.clip_meter(c), 0, ticks).iter().map(|n| (n.start, n.len)).collect()
}

#[test]
fn note_text_follows_time_signatures() {
    let mut e = T::new("note_sigs").basic(16);
    for t in ["lead", "keys", "mid", "rep"] {
        e.run(&format!("track add {t}"));
    }
    // 4/4 to bar 4, 3/4 in bars 5-8, 5/4 in 9-10, 7/8 in 11-12, 4/4 from 13
    e.run("signature 5 3/4");
    e.run("signature 9 5/4");
    e.run("signature 11 7/8");
    e.run("signature 13 4/4");

    // 3/4: 9 and 3 steps fit; 5 and 32 don't, and the error names the bar's signature and counts
    e.run("clip lead 5-6 bass notes \"1 2 3 4 5 6 7 8 9 | 1 . .\"");
    let c = e.clips("lead")[0].clone();
    let s = e.song();
    assert_eq!(played_ticks(&s, &c)[..3], [(0, 16), (16, 16), (32, 16)]);
    assert_eq!(played_ticks(&s, &c)[9], (144, 144));
    let err = e.fails("clip lead 7 bass notes \"1 2 3 4 5\"", "notes: bar 1 has 5 steps");
    assert!(err.contains("it lands on bar 7, which is 3/4 and takes 1, 2, 3, 4, 6, 8, 9, 12, 16, 18, 24, 36, 48, 72 or 144 steps"), "{err}");
    let t32 = (0..32).map(|i| if i == 0 { "1" } else { "-" }).collect::<Vec<_>>().join(" ");
    e.fails(&format!("clip set lead 5 notes=\"{t32}\""), "notes: bar 1 has 32 steps");

    // 5/4 takes 5 and 10 steps
    e.run("clip lead 9-10 bass notes \"1 2 3 4 5 | 1 - 2 - 3 - 4 - 5 -\"");
    let c = e.clips("lead")[1].clone();
    let starts: Vec<i64> = played_ticks(&e.song(), &c).iter().map(|n| n.0).collect();
    assert_eq!(starts, [0, 48, 96, 144, 192, 240, 288, 336, 384, 432]);

    // 7/8 takes 7
    e.run("clip keys 11 bass notes \"1 2 3 4 5 6 7\"");
    let c = e.clips("keys")[0].clone();
    assert_eq!(played_ticks(&e.song(), &c), [(0, 24), (24, 24), (48, 24), (72, 24), (96, 24), (120, 24), (144, 24)]);

    // a change in the middle of a clip: bars 3-4 are 4/4, bars 5-6 3/4
    e.run("clip mid 3-6 bass notes \"1 . . . | 2 . . . | 3 . . | 4 . .\"");
    let c = e.clips("mid")[0].clone();
    assert_eq!(played_ticks(&e.song(), &c), [(0, 192), (192, 192), (384, 144), (528, 144)]);
    let err = e.fails("clip mid 3-6 bass notes \"1 . . . | 2 . . . | 3 2 1 2 3 | 4 . .\"", "notes: bar 3 has 5 steps");
    assert!(err.contains("it lands on bar 5, which is 3/4"), "{err}");

    // repeats across the change: the first pass lands on bars 3-4 (4/4), the second on bars 5-6
    // (3/4), each note at its share of its bar
    e.run("clip rep 3-6 bass notes \"1 . 2 . | 3 . . 4\"");
    let c = e.clips("rep")[0].clone();
    assert_eq!(
        played_ticks(&e.song(), &c),
        [(0, 96), (96, 96), (192, 144), (336, 48), (384, 72), (456, 72), (528, 108), (636, 36)]
    );
    // a split plays the same: the second part writes out the pass it plays on its own bars
    let before = played_ticks(&e.song(), &c);
    e.run("clip split rep 5:1");
    let parts = e.clips("rep");
    assert_eq!(parts.len(), 2);
    let s = e.song();
    let mut after = played_ticks(&s, &parts[0]);
    after.extend(played_ticks(&s, &parts[1]).into_iter().map(|(a, l)| (a + 384, l)));
    assert_eq!(after, before);
    assert_eq!(parts[1].notes.as_deref(), Some("1 2 | 3 . . 4"));

    // roll places are bar:beat in the clip's own bars
    e.run("clip keys 5 bass notes \"1 - -\"");
    e.run("roll keys 5 add 1:3.5 5 len=0.5");
    let at5 = e.clips("keys").into_iter().find(|c| c.bars[0] == 5).unwrap();
    assert_eq!(at5.notes.as_deref(), Some("1 . - . . 5"));
    e.fails("roll keys 5 add 1:4.5 5", "bar 1 of the clip is 3/4, so its beats run 1 to 3.99");
    e.run("roll mid 3 add 3:2 5 len=1");
    let c = e.clips("mid")[0].clone();
    assert!(played_ticks(&e.song(), &c).contains(&(384 + 48, 48)), "{:?}", c.notes);
    e.fails("roll mid 3 quantize all grid=bar", "the clip's bars change length");

    // a signature change that leaves a note clip's bar with a count that doesn't fit is refused
    let err = e.fails("signature 9 4/4", "lands on bar 9, which is 4/4");
    assert!(err.contains("5 steps"), "{err}");
}

#[test]
fn note_text_saved_in_4_4_bars_still_loads_under_a_signature() {
    let mut e = T::new("note_sigs_old").basic(8);
    e.run("track add lead");
    // written while bar 5 was 4/4: 32 steps, a note on step 16
    let text = (0..32).map(|i| if i == 0 { "1" } else if i == 16 { "5" } else { "-" }).collect::<Vec<_>>().join(" ");
    e.run(&format!("clip lead 5 bass notes \"{text}\""));
    // 32 doesn't divide a 3/4 bar (144 ticks), but a 4/4 count still loads: each step on the
    // nearest tick
    e.run("signature 5 3/4");
    let s = e.song();
    let c = e.clips("lead")[0].clone();
    assert_eq!(c.notes.as_deref(), Some(text.as_str()));
    assert_eq!(played_ticks(&s, &c), [(0, 5), (72, 5)]);
    assert!(Song::loads(&e.text().unwrap(), None).is_ok());
    // typed text needs a count that fits; roll writes the bar again with one
    e.fails(&format!("clip set lead 5 notes=\"{text}\""), "notes: bar 1 has 32 steps");
    e.run("roll lead 5 set 2 vel=100");
    let c = e.clips("lead")[0].clone();
    let t = music_model::roll::Text::read(c.notes.as_deref().unwrap()).unwrap();
    assert!(t.fit(&e.song().clip_meter(&c), 1, music_model::roll::Fit::Exact).is_ok(), "{:?}", c.notes);
    // a change that leaves a bar with a count that is neither is refused: the 144 steps on a
    // 4/4 bar
    e.fails("signature 5 off", "bar 1 has 144 steps, 48 fewer than 192; it lands on bar 5, which is 4/4");
}

// ---------------------------------------------------------------- chords, harmony and the roll's scale tools
fn midis(song: &Song, track: &str) -> Vec<(i64, i64, i64)> {
    use music_model::roll;
    let c = song.clips_on(track).last().unwrap().1.clone();
    let key = roll::Key::parse(song.clip_key(&c)).unwrap();
    let mut v: Vec<(i64, i64, i64)> = roll::parse(c.notes.as_deref().unwrap()).unwrap().notes.iter().map(|n| (n.start, n.len, key.midi(&n.pitch, c.octave))).collect();
    v.sort();
    v
}

#[test]
fn chords_writes_a_part_with_held_notes_and_says_what_it_wrote() {
    let mut t = T::new("chords").basic(16);
    let out = t.run("chords pad 1-4 \"i | bVI | III | bVII\" sample=pad voices=3");
    assert!(out.iter().any(|l| l.starts_with("  bar 1: i (Cm) ")), "{out:?}");
    assert!(out.iter().any(|l| l.starts_with("  bar 2: bVI (Ab) ")), "{out:?}");
    let v = midis(&t.song(), "pad");
    // Cm and Ab share C and Eb: they are held, so bar 2 starts one note
    assert_eq!(v.iter().filter(|n| n.0 == 192).count(), 1, "{v:?}");
    assert!(v.iter().any(|n| n.0 == 0 && n.1 >= 384), "{v:?}");
    assert!(v.iter().all(|n| (48..=74).contains(&n.2)), "{v:?}");
    // the clip is an ordinary note clip, and one undo takes it back
    assert_eq!(t.clips("pad").len(), 1);
    t.run("undo");
    assert!(t.clips("pad").is_empty());
}

#[test]
fn chords_takes_a_rhythm_a_style_and_a_range() {
    let mut t = T::new("chords_rhythm").basic(16);
    t.run("chords pad 1-2 \"Cm7 . . G7\" sample=pad style=shell rhythm=\"- x - xv70\" range=C3-G4 vel=80");
    let v = midis(&t.song(), "pad");
    assert_eq!(v.iter().map(|n| n.0).collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>(), [48, 144, 240, 336]);
    assert_eq!(v.len(), 12, "three voices, four strikes");
    let at = |s: i64| v.iter().filter(|n| n.0 == s).map(|n| n.2.rem_euclid(12)).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(at(48), [0, 3, 10].into());
    assert_eq!(at(144), [7, 11, 5].into());
    assert!(t.clips("pad")[0].notes.as_deref().unwrap().contains("v70"));
}

#[test]
fn chords_reads_numerals_in_the_key_of_each_section() {
    let mut t = T::new("chords_key").basic(8);
    t.run("section a 1-2 b 3-4 key=\"E minor\"");
    let out = t.run("chords pad 1-4 \"i | i | i | i\" sample=pad");
    assert!(out.iter().any(|l| l.contains("bar 1: i (Cm)")) && out.iter().any(|l| l.contains("bar 3: i (E")), "{out:?}");
    let v = midis(&t.song(), "pad");
    assert_eq!(v.iter().filter(|n| n.0 == 384).map(|n| n.2.rem_euclid(12)).collect::<std::collections::BTreeSet<_>>().len(), 2, "G is held, E and B are new: {v:?}");
}

#[test]
fn chords_says_what_is_wrong_and_writes_nothing() {
    let mut t = T::new("chords_bad").basic(8);
    t.fails("chords pad 1-4 \"Cm | Q\" sample=pad", "chord 'Q': it has no root");
    t.fails("chords pad 1-4 \"Cm7x\" sample=pad", "can't read 'x'");
    t.fails("chords pad 1-4 \"Cm\"", "has no instrument");
    t.fails("chords pad 1-4 \"Cm\" sample=pad range=C4-E4", "an octave or more");
    t.fails("chords pad 1-4 \"Cm\" sample=pad style=wide", "close, open, root, shell, power");
    t.fails("chords pad 1-4 \"Cm\" sample=pad voices=9", "from 2 to 6");
    t.fails("chords pad 1:2 \"Cm\" sample=pad", "bar line");
    t.fails("chords pad 1-4 \"- | -\" sample=pad", "no chord");
    t.fails("chords nope 1-4 \"Cm\"", "nope");
}

#[test]
fn harmony_names_the_chords_and_the_clash() {
    let mut t = T::new("harmony").basic(8);
    assert!(t.run("harmony")[0].contains("no track plays pitched notes"));
    t.run("chords pad 1-4 \"i7 | iv7 | bVII | i\" sample=pad");
    let out = t.run("harmony 1-4");
    assert_eq!(out[0], "key C minor");
    assert!(out[1].contains("Cm7 (i7)") && out[2].contains("Fm7 (iv7)") && out[3].contains("Bb (VII)"), "{out:?}");
    assert!(out.iter().any(|l| l == "no clashes between tracks"), "{out:?}");
    // a B held over Cm7's C and Bb
    t.run("clip bass_a 1 bass.1 notes \"n7\" octave=5");
    let out = t.run("harmony 1-4");
    assert!(out.iter().any(|l| l.contains("clash in bar 1")), "{out:?}");
    let before = t.text();
    t.run("harmony");
    assert_eq!(t.text(), before, "harmony changes nothing");
}

#[test]
fn roll_moves_along_the_scale_stretches_and_fits_the_chord() {
    let mut t = T::new("roll_scale").basic(8);
    let line = |t: &T| midis(&t.song(), "bass_a").iter().map(|n| n.2 - 60).collect::<Vec<_>>();
    t.run("clip bass_a 1-2 bass.1 notes \"1 2 3 5 | -\" octave=4");
    t.run("roll bass_a 1 steps all by=1");
    assert_eq!(line(&t), [2, 3, 5, 8], "D Eb F Ab");
    t.run("roll bass_a 1 steps all by=-1");
    assert_eq!(line(&t), [0, 2, 3, 7]);
    t.run("roll bass_a 1 stretch all by=2");
    let v = midis(&t.song(), "bass_a");
    assert_eq!(v.iter().map(|n| (n.0, n.1)).collect::<Vec<_>>(), [(0, 96), (96, 96), (192, 96), (288, 96)]);
    t.fails("roll bass_a 1 stretch all by=2", "end after the clip");
    t.fails("roll bass_a 1 steps all", "scale step");
    t.fails("roll bass_a 1 fit all", "no other track plays a chord");
    // over Cm then Fm, D goes to the nearest chord note and the chord notes stay
    t.run("chords pad 1-2 \"i | iv\" sample=pad");
    let out = t.run("roll bass_a 1 fit all");
    let v = midis(&t.song(), "bass_a");
    let ok = |m: i64, pcs: [i64; 3]| pcs.contains(&m.rem_euclid(12));
    assert!(ok(v[0].2, [0, 3, 7]) && ok(v[1].2, [0, 3, 7]) && ok(v[2].2, [5, 8, 0]) && ok(v[3].2, [5, 8, 0]), "{v:?} {out:?}");
    assert!(t.run("roll bass_a 1 fit all")[0].contains("already in its chord"));
    t.run("clip bass_a 5 bass.1 notes \"1 2 3 4 5 4 3 2 1 2 3 4 5 4 3 2\" octave=4");
    assert!(t.run("roll bass_a 5 fit all")[0].contains("none was moved"));
    // a second row of chords on the same bars says that both play
    assert!(t.run("chords pad 1-2 \"i | iv\" sample=pad").iter().any(|l| l.contains("plays both now")));
}
