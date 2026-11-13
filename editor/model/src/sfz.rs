//! SFZ files (docs/sfz.md): a sample library's text file that maps audio files to keys and
//! velocities. This module reads one into regions; it reads no audio. The player is the sampler in
//! SFZ mode (`instruments::Sampler::sfz`), and `songrender::sfz` gives it the regions' audio.
//!
//! In a song an SFZ file is a built-in instrument with the id `builtin:sfz:<path>`: the file's
//! absolute path with `/`. Its parameters are an instrument file's (`builtin::INSTRUMENT`).
//!
//! What is read: the headers `<control>`, `<global>`, `<master>`, `<group>` and `<region>` (each
//! level's opcodes are the default of the levels under it), `#define`, `#include`, and the opcodes
//! in `Region`. Anything else is left out and named in `Sfz::skipped`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A song's plugin id for the SFZ file at `<path>` is `builtin:sfz:<path>`.
pub const ID_PREFIX: &str = "builtin:sfz:";
/// `#include` files deeper than this are not read (a file that includes itself).
const MAX_DEPTH: usize = 16;
/// Most names `Sfz::skipped_text` lists.
const SHOWN: usize = 8;

/// The SFZ file's path in a song id (`builtin:sfz:D:/libs/piano.sfz` -> `D:/libs/piano.sfz`).
pub fn path_of(id: &str) -> Option<&str> {
    id.strip_prefix(ID_PREFIX).filter(|p| !p.is_empty())
}

/// The song id of the SFZ file at `path`.
pub fn plugin_id(path: &Path) -> String {
    format!("{ID_PREFIX}{}", path.to_string_lossy().replace('\\', "/"))
}

/// The name a track shows for the SFZ file at `path`: its file name without `.sfz`.
pub fn name_of(path: &str) -> String {
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let stem = match file.rsplit_once('.') {
        Some((s, e)) if e.eq_ignore_ascii_case("sfz") && !s.is_empty() => s,
        _ => file,
    };
    stem.replace(['"', ':', '\n'], " ").trim().to_string()
}

/// When a region plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trigger {
    /// On a note's start.
    Attack,
    /// On a note's end, at the velocity the note started with.
    Release,
    /// On a note's start when no other note is held.
    First,
    /// On a note's start when another note is held.
    Legato,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopMode {
    /// Plays once, and stops at the note's end.
    NoLoop,
    /// Plays to its end whatever the note's length.
    OneShot,
    /// Goes round the loop until the sound has faded after the note's end.
    Continuous,
    /// Goes round the loop while the note is held, then plays on to the end.
    Sustain,
}

/// The amplitude envelope. Times in seconds; `sustain` in percent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ampeg {
    pub delay: f64,
    pub attack: f64,
    pub hold: f64,
    pub decay: f64,
    pub sustain: f64,
    pub release: f64,
}

impl Default for Ampeg {
    fn default() -> Ampeg {
        Ampeg { delay: 0.0, attack: 0.0, hold: 0.0, decay: 0.0, sustain: 100.0, release: 0.0 }
    }
}

/// One `<region>` with the opcodes of the headers above it.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    /// The audio file.
    pub sample: PathBuf,
    /// Lowest and highest key, inclusive.
    pub keys: (u8, u8),
    /// `pitch_keycenter`: the key the file sounds at.
    pub root: f64,
    /// Lowest and highest velocity, 0 to 127, inclusive.
    pub vel: (u8, u8),
    /// Cents added to the pitch (`tune`, and `transpose` in semitones).
    pub tune: f64,
    /// Cents of pitch per key away from `root` (`pitch_keytrack`; 0 = every key plays the root).
    pub keytrack: f64,
    /// Level in dB (`volume`, and `amplitude` in percent).
    pub gain_db: f64,
    /// -100 (left) to 100 (right).
    pub pan: f64,
    /// How much the level follows velocity, -100 to 100 percent.
    pub amp_veltrack: f64,
    pub ampeg: Ampeg,
    /// `loop_mode`. None: the file's own loop if it has one, else no loop.
    pub loop_mode: Option<LoopMode>,
    /// `loop_start`, `loop_end` in frames; the end is the first frame after the loop. None: the
    /// file's loop.
    pub loop_frames: Option<(u64, u64)>,
    /// Frames into the file where a note starts.
    pub offset: u64,
    /// The first frame after the part that plays. None: the file's end.
    pub end: Option<u64>,
    pub trigger: Trigger,
    /// dB a release region loses per second the note was held.
    pub rt_decay: f64,
    /// Round robin: `seq_length`, `seq_position` (1 to length).
    pub seq: (u32, u32),
    /// `lorand`, `hirand`: the region plays when the note's random number (0..1) is in this range.
    pub rand: (f64, f64),
    /// `group`: a region with `off_by` equal to this stops when this region starts.
    pub group: i64,
    pub off_by: Option<i64>,
    /// The keyswitch the region needs (`sw_last`).
    pub sw_last: Option<u8>,
    /// Seconds before the region starts (`delay`).
    pub delay: f64,
    /// Plays the file backwards (`direction=reverse`).
    pub reverse: bool,
}

impl Region {
    fn new() -> Region {
        Region {
            sample: PathBuf::new(),
            keys: (0, 127),
            root: 60.0,
            vel: (0, 127),
            tune: 0.0,
            keytrack: 100.0,
            gain_db: 0.0,
            pan: 0.0,
            amp_veltrack: 100.0,
            ampeg: Ampeg::default(),
            loop_mode: None,
            loop_frames: None,
            offset: 0,
            end: None,
            trigger: Trigger::Attack,
            rt_decay: 0.0,
            seq: (1, 1),
            rand: (0.0, 1.0),
            group: 0,
            off_by: None,
            sw_last: None,
            delay: 0.0,
            reverse: false,
        }
    }
}

/// Keys that choose an articulation instead of playing (`sw_lokey`, `sw_hikey`, `sw_default`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Keyswitch {
    pub lo: u8,
    pub hi: u8,
    /// The switch before any is pressed.
    pub default: Option<u8>,
}

/// One SFZ file, read.
#[derive(Clone, Debug, PartialEq)]
pub struct Sfz {
    pub path: PathBuf,
    pub name: String,
    pub regions: Vec<Region>,
    pub keyswitch: Option<Keyswitch>,
    /// Opcodes and headers that were left out, in name order.
    pub skipped: Vec<String>,
    /// Regions left out because their audio file is missing: (count, the first file).
    pub missing: Option<(usize, PathBuf)>,
    /// Changes when the text of the file or a file it includes changes.
    pub stamp: String,
}

impl Sfz {
    /// The keys any region plays.
    pub fn range(&self) -> (u8, u8) {
        let lo = self.regions.iter().map(|r| r.keys.0).min().unwrap_or(0);
        let hi = self.regions.iter().map(|r| r.keys.1).max().unwrap_or(127);
        (lo, hi.max(lo))
    }

    /// What the user is told when the file loads: the opcodes left out and the missing files. None
    /// when everything plays.
    pub fn notes(&self) -> Vec<String> {
        let mut out = vec![];
        if !self.skipped.is_empty() {
            let shown: Vec<&str> = self.skipped.iter().take(SHOWN).map(String::as_str).collect();
            let more = if self.skipped.len() > SHOWN { format!(" and {} more", self.skipped.len() - SHOWN) } else { String::new() };
            out.push(format!("{} uses what isn't supported: {}{more}", self.name, shown.join(", ")));
        }
        if let Some((n, first)) = &self.missing {
            let s = if *n == 1 { "" } else { "s" };
            out.push(format!("{} is missing {n} sample{s}, first {}", self.name, first.display()));
        }
        out
    }
}

/// FNV-1a, 64 bits.
fn fnv(h: &mut u64, bytes: &[u8]) {
    for b in bytes {
        *h ^= *b as u64;
        *h = h.wrapping_mul(0x100000001b3);
    }
}

// ------------------------------------------------------------------------------- reading text

#[derive(Debug)]
enum Item {
    Header(String),
    Op(String, String),
}

/// Remove `//` and `/* */` comments. A `//` right after `:` is kept (a URL in a label).
fn strip_comments(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut from = 0;
    while i + 1 < b.len() {
        if b[i] == b'/' && b[i + 1] == b'/' && (i == 0 || b[i - 1] != b':') {
            out.push_str(&text[from..i]);
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            from = i;
        } else if b[i] == b'/' && b[i + 1] == b'*' {
            out.push_str(&text[from..i]);
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                // keep line breaks, so line directives after the comment stay on their own line
                if b[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(b.len());
            from = i;
            continue;
        } else {
            i += 1;
        }
    }
    if from < b.len() {
        out.push_str(&text[from..]);
    }
    out
}

/// `$NAME` -> its `#define`d value, longest names first so `$A` doesn't take part of `$AB`.
fn substitute(line: &str, defines: &[(String, String)]) -> String {
    if !line.contains('$') {
        return line.to_string();
    }
    let mut out = line.to_string();
    for (k, v) in defines {
        out = out.replace(k.as_str(), v);
    }
    out
}

fn is_name_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

/// Where the value that starts at `from` ends: before the next `<header>` or ` name=`.
fn value_end(b: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < b.len() {
        if b[i] == b'<' {
            return i;
        }
        if b[i].is_ascii_whitespace() {
            let mut j = i;
            while j < b.len() && b[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < b.len() && b[j] == b'<' {
                return i;
            }
            let mut k = j;
            while k < b.len() && is_name_char(b[k]) {
                k += 1;
            }
            if k > j && k < b.len() && b[k] == b'=' {
                return i;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    b.len()
}

/// The headers and opcodes of one line.
fn tokens(line: &str, out: &mut Vec<Item>) {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b[i] == b'<' {
            let Some(close) = line[i..].find('>') else { return };
            out.push(Item::Header(line[i + 1..i + close].trim().to_ascii_lowercase()));
            i += close + 1;
            continue;
        }
        let start = i;
        while i < b.len() && b[i] != b'=' && !b[i].is_ascii_whitespace() && b[i] != b'<' {
            i += 1;
        }
        if i >= b.len() || b[i] != b'=' {
            // a word that is not an opcode: left out
            continue;
        }
        let name = line[start..i].to_ascii_lowercase();
        let end = value_end(b, i + 1);
        out.push(Item::Op(name, line[i + 1..end].trim().to_string()));
        i = end;
    }
}

/// Reads the text of a file `#include` names.
pub type ReadFile<'a> = &'a dyn Fn(&Path) -> Result<String, String>;

struct Reader<'a> {
    read: ReadFile<'a>,
    /// The folder of the file that was opened: `#include` paths start here.
    root: PathBuf,
    defines: Vec<(String, String)>,
    items: Vec<Item>,
    files: Vec<PathBuf>,
    stamp: u64,
    skipped: BTreeSet<String>,
}

impl Reader<'_> {
    fn text(&mut self, text: &str, depth: usize) -> Result<(), String> {
        fnv(&mut self.stamp, text.as_bytes());
        for line in strip_comments(text).lines() {
            let t = line.trim_start();
            if let Some(rest) = t.strip_prefix("#define") {
                let mut w = rest.split_whitespace();
                if let (Some(k), Some(_)) = (w.next(), rest.split_whitespace().nth(1)) {
                    if k.starts_with('$') {
                        let v = rest.trim_start()[k.len()..].trim().to_string();
                        self.defines.retain(|d| d.0 != k);
                        self.defines.push((k.to_string(), v));
                        self.defines.sort_by(|a, b| b.0.len().cmp(&a.0.len()));
                    }
                }
                continue;
            }
            if let Some(rest) = t.strip_prefix("#include") {
                let name = substitute(rest.trim(), &self.defines);
                let name = name.trim().trim_matches('"').replace('\\', "/");
                if name.is_empty() {
                    continue;
                }
                if depth >= MAX_DEPTH {
                    return Err(format!("#include \"{name}\": files include each other too deeply"));
                }
                let path = self.root.join(&name);
                let inner = (self.read)(&path).map_err(|e| format!("#include \"{name}\": {e}"))?;
                self.files.push(path);
                self.text(&inner, depth + 1)?;
                continue;
            }
            if t.starts_with('#') {
                self.skipped.insert(t.split_whitespace().next().unwrap_or("#").to_string());
                continue;
            }
            tokens(&substitute(line, &self.defines), &mut self.items);
        }
        Ok(())
    }
}

// ----------------------------------------------------------------------------- opcode values

/// A key: a MIDI number or a note name (`c4` is 60, `f#3`, `eb-1`). -1 (or below) is None.
fn key_value(v: &str, note_offset: i64) -> Result<Option<u8>, ()> {
    let v = v.trim();
    let k = match v.parse::<i64>() {
        Ok(n) if n < 0 => return Ok(None),
        Ok(n) => n,
        Err(_) => {
            let b = v.as_bytes();
            let base = match b.first().map(|c| c.to_ascii_lowercase()) {
                Some(b'c') => 0,
                Some(b'd') => 2,
                Some(b'e') => 4,
                Some(b'f') => 5,
                Some(b'g') => 7,
                Some(b'a') => 9,
                Some(b'b') => 11,
                _ => return Err(()),
            };
            let (acc, rest) = match b.get(1) {
                Some(b'#') => (1, &v[2..]),
                Some(b'b') if v.len() > 2 => (-1, &v[2..]),
                _ => (0, &v[1..]),
            };
            let oct: i64 = rest.parse().map_err(|_| ())?;
            (oct + 1) * 12 + base + acc
        }
    };
    let k = k + note_offset;
    if (0..=127).contains(&k) {
        Ok(Some(k as u8))
    } else {
        Err(())
    }
}

fn number(v: &str) -> Result<f64, ()> {
    v.trim().parse::<f64>().ok().filter(|x| x.is_finite()).ok_or(())
}

fn frames(v: &str) -> Result<u64, ()> {
    let x = number(v)?;
    if x < 0.0 {
        return Err(());
    }
    Ok(x as u64)
}

fn velocity(v: &str) -> Result<u8, ()> {
    let x = number(v)?;
    Ok(x.clamp(0.0, 127.0).round() as u8)
}

/// The value a controller has before it is moved (sfizz's defaults; `set_ccN` changes them).
fn cc_at_rest(n: u32, set: &HashMap<u32, f64>) -> f64 {
    if let Some(v) = set.get(&n) {
        return *v;
    }
    match n {
        7 => 100.0,
        10 => 64.0,
        11 => 127.0,
        _ => 0.0,
    }
}

/// Opcodes that change nothing in what plays: names and hints for a player's own screen.
fn cosmetic(name: &str) -> bool {
    name.ends_with("_label") || name.starts_with("label_cc") || name.starts_with("hint_") || name == "sample_quality" || name == "md5"
}

/// What `<control>` sets.
#[derive(Clone, Default)]
struct Control {
    default_path: String,
    note_offset: i64,
    octave_offset: i64,
    cc: HashMap<u32, f64>,
}

/// One region's opcodes made into a `Region`. None: the region never plays here (its key is -1,
/// it needs a controller or channel that isn't at rest, it has no sample).
fn region_of(ops: &[(String, String)], c: &Control, root: &Path, skipped: &mut BTreeSet<String>) -> Option<Region> {
    let mut r = Region::new();
    let off = c.note_offset + 12 * c.octave_offset;
    let mut sample = None;
    let (mut volume, mut amplitude, mut transpose, mut tune) = (0.0, 100.0, 0.0, 0.0);
    let (mut lokey, mut hikey, mut keycenter): (Option<Option<u8>>, Option<Option<u8>>, Option<f64>) = (None, None, None);
    let (mut loop_start, mut loop_end): (Option<u64>, Option<u64>) = (None, None);
    let mut plays = true;
    for (name, v) in ops {
        let n = name.as_str();
        // a value that doesn't read leaves the opcode out, as other players do
        let mut bad = false;
        let mut set = |ok: Result<(), ()>| {
            if ok.is_err() {
                bad = true;
            }
        };
        match n {
            "sample" => sample = Some(v.clone()),
            "key" => set(key_value(v, off).map(|k| {
                lokey = Some(k);
                hikey = Some(k);
                if let Some(k) = k {
                    keycenter = Some(k as f64);
                }
            })),
            "lokey" => set(key_value(v, off).map(|k| lokey = Some(k))),
            "hikey" => set(key_value(v, off).map(|k| hikey = Some(k))),
            "pitch_keycenter" => {
                if v.eq_ignore_ascii_case("sample") {
                    skipped.insert("pitch_keycenter=sample".into());
                } else {
                    set(key_value(v, off).map(|k| keycenter = k.map(|k| k as f64)));
                }
            }
            "lovel" => set(velocity(v).map(|x| r.vel.0 = x)),
            "hivel" => set(velocity(v).map(|x| r.vel.1 = x)),
            "tune" | "pitch" => set(number(v).map(|x| tune = x)),
            "transpose" => set(number(v).map(|x| transpose = x)),
            "pitch_keytrack" => set(number(v).map(|x| r.keytrack = x)),
            "volume" | "gain" => set(number(v).map(|x| volume = x)),
            "amplitude" => set(number(v).map(|x| amplitude = x.clamp(0.0, 100.0))),
            "pan" => set(number(v).map(|x| r.pan = x.clamp(-100.0, 100.0))),
            "amp_veltrack" => set(number(v).map(|x| r.amp_veltrack = x.clamp(-100.0, 100.0))),
            "ampeg_delay" => set(number(v).map(|x| r.ampeg.delay = x.max(0.0))),
            "ampeg_attack" => set(number(v).map(|x| r.ampeg.attack = x.max(0.0))),
            "ampeg_hold" => set(number(v).map(|x| r.ampeg.hold = x.max(0.0))),
            "ampeg_decay" => set(number(v).map(|x| r.ampeg.decay = x.max(0.0))),
            "ampeg_sustain" => set(number(v).map(|x| r.ampeg.sustain = x.clamp(0.0, 100.0))),
            "ampeg_release" => set(number(v).map(|x| r.ampeg.release = x.max(0.0))),
            "loop_mode" | "loopmode" => match v.to_ascii_lowercase().as_str() {
                "no_loop" => r.loop_mode = Some(LoopMode::NoLoop),
                "one_shot" => r.loop_mode = Some(LoopMode::OneShot),
                "loop_continuous" => r.loop_mode = Some(LoopMode::Continuous),
                "loop_sustain" => r.loop_mode = Some(LoopMode::Sustain),
                _ => bad = true,
            },
            "loop_start" | "loopstart" => set(frames(v).map(|x| loop_start = Some(x))),
            "loop_end" | "loopend" => set(frames(v).map(|x| loop_end = Some(x))),
            "offset" => set(frames(v).map(|x| r.offset = x)),
            "end" => set(number(v).map(|x| {
                if x <= 0.0 {
                    plays = false;
                } else {
                    r.end = Some(x as u64 + 1);
                }
            })),
            "trigger" => {
                r.trigger = match v.to_ascii_lowercase().as_str() {
                    "attack" => Trigger::Attack,
                    "release" => Trigger::Release,
                    "first" => Trigger::First,
                    "legato" => Trigger::Legato,
                    _ => {
                        skipped.insert(format!("trigger={v}"));
                        plays = false;
                        r.trigger
                    }
                }
            }
            "rt_decay" => set(number(v).map(|x| r.rt_decay = x.max(0.0))),
            "seq_length" => set(number(v).map(|x| r.seq.0 = (x as u32).clamp(1, 100))),
            "seq_position" => set(number(v).map(|x| r.seq.1 = (x as u32).clamp(1, 100))),
            "lorand" => set(number(v).map(|x| r.rand.0 = x.clamp(0.0, 1.0))),
            "hirand" => set(number(v).map(|x| r.rand.1 = x.clamp(0.0, 1.0))),
            "group" => set(number(v).map(|x| r.group = x as i64)),
            "off_by" => set(number(v).map(|x| r.off_by = Some(x as i64))),
            "sw_last" => set(key_value(v, off).map(|k| r.sw_last = k)),
            // the file's keyswitch range is read across all regions (`Sfz::keyswitch`)
            "sw_lokey" | "sw_hikey" | "sw_default" => {}
            "delay" => set(number(v).map(|x| r.delay = x.max(0.0))),
            "direction" => match v.to_ascii_lowercase().as_str() {
                "forward" => r.reverse = false,
                "reverse" => r.reverse = true,
                _ => bad = true,
            },
            "lochan" | "hichan" => {
                // notes come on channel 1
                if let Ok(x) = number(v) {
                    if (n == "lochan" && x > 1.0) || (n == "hichan" && x < 1.0) {
                        plays = false;
                    }
                }
            }
            _ if cosmetic(n) => {}
            _ => {
                // a controller condition: the region plays when the controller at rest is in range
                let cc = n.strip_prefix("locc").map(|k| (k, true)).or_else(|| n.strip_prefix("hicc").map(|k| (k, false)));
                match cc.and_then(|(k, lo)| k.parse::<u32>().ok().map(|k| (k, lo))) {
                    Some((k, lo)) => {
                        skipped.insert(n.to_string());
                        if let Ok(x) = number(v) {
                            let at = cc_at_rest(k, &c.cc);
                            if (lo && at < x) || (!lo && at > x) {
                                plays = false;
                            }
                        }
                    }
                    None => {
                        if n == "lobend" || n == "hibend" {
                            if let Ok(x) = number(v) {
                                if (n == "lobend" && x > 0.0) || (n == "hibend" && x < 0.0) {
                                    plays = false;
                                }
                            }
                        }
                        skipped.insert(n.to_string());
                    }
                }
            }
        }
        if bad {
            skipped.insert(format!("{n}={v}"));
        }
    }
    let lo = lokey.unwrap_or(Some(0));
    let hi = hikey.unwrap_or(Some(127));
    let (Some(lo), Some(hi)) = (lo, hi) else { return None };
    if !plays || lo > hi || r.vel.0 > r.vel.1 || r.rand.0 >= r.rand.1 || r.seq.1 > r.seq.0 {
        return None;
    }
    r.keys = (lo, hi);
    r.root = keycenter.unwrap_or(60.0);
    r.tune = tune + transpose * 100.0;
    r.gain_db = volume + if amplitude < 100.0 { 20.0 * (amplitude.max(1e-6) / 100.0).log10() } else { 0.0 };
    r.loop_frames = match (loop_start, loop_end) {
        (None, None) => None,
        (s, e) => {
            let s = s.unwrap_or(0);
            match e {
                // the loop end is the loop's last frame
                Some(e) if e + 1 > s => Some((s, e + 1)),
                Some(_) => None,
                None => {
                    // a start without an end: the file's loop end, which isn't known yet
                    skipped.insert("loop_start without loop_end".into());
                    None
                }
            }
        }
    };
    if r.loop_mode == Some(LoopMode::OneShot) {
        r.loop_frames = None;
    }
    let s = sample?.replace('\\', "/");
    if let Some(gen) = s.strip_prefix('*') {
        skipped.insert(format!("sample=*{gen}"));
        return None;
    }
    let dp = c.default_path.replace('\\', "/");
    let rel = format!("{dp}{s}");
    let p = Path::new(&rel);
    r.sample = if p.is_absolute() { p.to_path_buf() } else { root.join(rel.trim_start_matches("./")) };
    Some(r)
}

/// Read an SFZ file's text. `path` is the file; `read` reads the files it `#include`s.
pub fn parse(text: &str, path: &Path, read: ReadFile<'_>) -> Result<Sfz, String> {
    let root = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut rd = Reader { read, root: root.clone(), defines: vec![], items: vec![], files: vec![], stamp: 0xcbf29ce484222325, skipped: BTreeSet::new() };
    fnv(&mut rd.stamp, path.to_string_lossy().as_bytes());
    rd.text(text, 0)?;
    let mut skipped = std::mem::take(&mut rd.skipped);
    #[derive(PartialEq, Clone, Copy)]
    enum At {
        None,
        Control,
        Global,
        Master,
        Group,
        Region,
        Other,
    }
    let mut at = At::None;
    let mut control = Control::default();
    let (mut global, mut master, mut group, mut region): (Vec<(String, String)>, Vec<(String, String)>, Vec<(String, String)>, Vec<(String, String)>) = (vec![], vec![], vec![], vec![]);
    let mut regions = vec![];
    let mut sw: (Option<u8>, Option<u8>, Option<u8>) = (None, None, None);
    let mut flush = |at: At, ops: &mut Vec<(String, String)>, ctx: &Control, levels: [&Vec<(String, String)>; 3], skipped: &mut BTreeSet<String>| {
        if at != At::Region {
            return;
        }
        let all: Vec<(String, String)> = levels.iter().flat_map(|l| l.iter().cloned()).chain(ops.drain(..)).collect();
        if let Some(r) = region_of(&all, ctx, &root, skipped) {
            regions.push(r);
        }
    };
    for item in std::mem::take(&mut rd.items) {
        match item {
            Item::Header(h) => {
                flush(at, &mut region, &control, [&global, &master, &group], &mut skipped);
                at = match h.as_str() {
                    "control" => At::Control,
                    "global" => {
                        global.clear();
                        master.clear();
                        group.clear();
                        At::Global
                    }
                    "master" => {
                        master.clear();
                        group.clear();
                        At::Master
                    }
                    "group" => {
                        group.clear();
                        At::Group
                    }
                    "region" => At::Region,
                    _ => {
                        skipped.insert(format!("<{h}>"));
                        At::Other
                    }
                };
            }
            Item::Op(name, v) => {
                // the keyswitch range and default may be at any level
                let off = control.note_offset + 12 * control.octave_offset;
                match name.as_str() {
                    "sw_lokey" => sw.0 = key_value(&v, off).ok().flatten().or(sw.0),
                    "sw_hikey" => sw.1 = key_value(&v, off).ok().flatten().or(sw.1),
                    "sw_default" => sw.2 = sw.2.or(key_value(&v, off).ok().flatten()),
                    _ => {}
                }
                match at {
                    At::Control => match name.as_str() {
                        "default_path" => control.default_path = v,
                        "note_offset" => control.note_offset = number(&v).map(|x| x as i64).unwrap_or(0),
                        "octave_offset" => control.octave_offset = number(&v).map(|x| x as i64).unwrap_or(0),
                        n if n.starts_with("set_cc") => match (n["set_cc".len()..].parse::<u32>(), number(&v)) {
                            (Ok(k), Ok(x)) => {
                                control.cc.insert(k, x);
                            }
                            _ => {
                                skipped.insert(n.to_string());
                            }
                        },
                        n if cosmetic(n) => {}
                        n => {
                            skipped.insert(n.to_string());
                        }
                    },
                    At::Global => global.push((name, v)),
                    At::Master => master.push((name, v)),
                    At::Group => group.push((name, v)),
                    At::Region => region.push((name, v)),
                    At::None | At::Other => {}
                }
            }
        }
    }
    flush(at, &mut region, &control, [&global, &master, &group], &mut skipped);
    let keyswitch = match (sw.0, sw.1) {
        (Some(lo), Some(hi)) if lo <= hi => Some(Keyswitch { lo, hi, default: sw.2 }),
        _ => {
            // regions that need a keyswitch with no range to press it in: each switch is its key
            let keys: Vec<u8> = regions.iter().filter_map(|r: &Region| r.sw_last).collect();
            match (keys.iter().min(), keys.iter().max()) {
                (Some(lo), Some(hi)) => Some(Keyswitch { lo: *lo, hi: *hi, default: sw.2 }),
                _ => None,
            }
        }
    };
    Ok(Sfz {
        path: path.to_path_buf(),
        name: name_of(&path.to_string_lossy()),
        regions,
        keyswitch,
        skipped: skipped.into_iter().collect(),
        missing: None,
        stamp: format!("{:016x}", rd.stamp),
    })
}

/// Read the SFZ file at `path` with the files it includes, and leave out the regions whose audio
/// file is missing (`Sfz::missing`).
pub fn read(path: &Path) -> Result<Sfz, String> {
    let text = read_text(path).map_err(|e| if e.contains("not found") { format!("not found: {}", path.display()) } else { e })?;
    let mut s = parse(&text, path, &|p| read_text(p))?;
    let mut gone = 0;
    let mut first = None;
    let mut seen: HashMap<PathBuf, bool> = HashMap::new();
    s.regions.retain(|r| {
        let ok = *seen.entry(r.sample.clone()).or_insert_with(|| r.sample.is_file());
        if !ok {
            gone += 1;
            first.get_or_insert_with(|| r.sample.clone());
        }
        ok
    });
    if let Some(f) = first {
        s.missing = Some((gone, f));
    }
    Ok(s)
}

/// A text file; an SFZ in another encoding than UTF-8 reads as Latin-1.
fn read_text(path: &Path) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { format!("{}: not found", path.display()) } else { format!("{}: {e}", path.display()) })?;
    Ok(match String::from_utf8(bytes) {
        Ok(s) => s.trim_start_matches('\u{feff}').to_string(),
        Err(e) => e.into_bytes().iter().map(|b| *b as char).collect(),
    })
}

type FileStamp = (Option<std::time::SystemTime>, u64);

fn file_stamp(p: &Path) -> Option<FileStamp> {
    std::fs::metadata(p).ok().map(|m| (m.modified().ok(), m.len()))
}

/// The SFZ file at `path`, read again when it or a file it includes changed.
pub fn load(path: &Path) -> Result<Arc<Sfz>, String> {
    type Kept = (Vec<(PathBuf, Option<FileStamp>)>, Arc<Sfz>);
    static KEPT: Mutex<Vec<(PathBuf, Kept)>> = Mutex::new(Vec::new());
    if let Some(k) = KEPT.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|k| k.0 == path) {
        if k.1 .0.iter().all(|(p, s)| file_stamp(p) == *s) {
            return Ok(k.1 .1.clone());
        }
    }
    let before = file_stamp(path);
    let s = Arc::new(read(path)?);
    // the files it was read from: the file and its includes
    let mut files = vec![(path.to_path_buf(), before)];
    let text = read_text(path).unwrap_or_default();
    let mut rd = Reader { read: &|p| read_text(p), root: path.parent().map(Path::to_path_buf).unwrap_or_default(), defines: vec![], items: vec![], files: vec![], stamp: 0, skipped: BTreeSet::new() };
    let _ = rd.text(&text, 0);
    files.extend(rd.files.iter().map(|f| (f.clone(), file_stamp(f))));
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    kept.retain(|k| k.0 != path);
    if kept.len() >= 64 {
        kept.remove(0);
    }
    kept.push((path.to_path_buf(), (files, s.clone())));
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_files(p: &Path) -> Result<String, String> {
        Err(format!("{}: not found", p.display()))
    }

    fn sfz(text: &str) -> Sfz {
        parse(text, Path::new("/lib/inst.sfz"), &no_files).unwrap()
    }

    #[test]
    fn opcodes_are_read_with_their_defaults() {
        let s = sfz("<region> sample=a.wav\n<region> sample=b.wav lokey=c4 hikey=e4 pitch_keycenter=d4 lovel=10 hivel=90 tune=-12 transpose=2 volume=-6 pan=-50 amp_veltrack=40 offset=100 end=999 pitch_keytrack=0");
        assert_eq!(s.regions.len(), 2);
        let a = &s.regions[0];
        assert_eq!((a.sample.clone(), a.keys, a.root, a.vel, a.tune, a.keytrack, a.gain_db, a.amp_veltrack), (PathBuf::from("/lib/a.wav"), (0, 127), 60.0, (0, 127), 0.0, 100.0, 0.0, 100.0));
        assert_eq!((a.trigger, a.seq, a.rand, a.loop_mode, a.loop_frames, a.offset, a.end), (Trigger::Attack, (1, 1), (0.0, 1.0), None, None, 0, None));
        let b = &s.regions[1];
        assert_eq!((b.keys, b.root, b.vel, b.tune, b.keytrack, b.gain_db, b.pan, b.amp_veltrack, b.offset, b.end), ((60, 64), 62.0, (10, 90), 188.0, 0.0, -6.0, -50.0, 40.0, 100, Some(1000)));
        assert!(s.skipped.is_empty());
        assert_eq!(s.name, "inst");
    }

    #[test]
    fn headers_pass_their_opcodes_down() {
        let s = sfz(
            "<control> default_path=samples\\ \n\
             <global> volume=-3 ampeg_release=0.5\n\
             <master> lovel=64\n\
             <group> key=48 ampeg_attack=0.01\n\
             <region> sample=one.wav\n\
             <region> sample=two.wav volume=-1\n\
             <group> key=50\n\
             <region> sample=three.wav\n\
             <master>\n\
             <region> sample=four.wav\n\
             <global>\n\
             <region> sample=five.wav",
        );
        let r: Vec<(String, (u8, u8), (u8, u8), f64, f64, f64)> = s.regions.iter().map(|r| (r.sample.to_string_lossy().replace('\\', "/"), r.keys, r.vel, r.gain_db, r.ampeg.attack, r.ampeg.release)).collect();
        assert_eq!(
            r,
            [
                ("/lib/samples/one.wav".into(), (48, 48), (64, 127), -3.0, 0.01, 0.5),
                // a region's own opcode wins over its headers'
                ("/lib/samples/two.wav".into(), (48, 48), (64, 127), -1.0, 0.01, 0.5),
                // a new group drops the old group's opcodes and keeps the master's
                ("/lib/samples/three.wav".into(), (50, 50), (64, 127), -3.0, 0.0, 0.5),
                // a new master drops the old master and group
                ("/lib/samples/four.wav".into(), (0, 127), (0, 127), -3.0, 0.0, 0.5),
                // a new global drops everything
                ("/lib/samples/five.wav".into(), (0, 127), (0, 127), 0.0, 0.0, 0.0),
            ]
        );
        assert_eq!(s.regions[0].root, 48.0);
    }

    #[test]
    fn defines_includes_comments_and_note_names() {
        let read = |p: &Path| -> Result<String, String> {
            match p.to_string_lossy().replace('\\', "/").as_str() {
                "/lib/parts/keys.sfz" => Ok("<region> sample=$NAME.wav key=$KEY // the low one\n".into()),
                _ => Err("not found".into()),
            }
        };
        let text = "/* a long\n comment */ #define $KEY c#2\n#define $NAME low note\n#include \"parts/keys.sfz\"\n<region> sample=High note.wav lokey=Eb5 hikey=127 // high\n<control> octave_offset=1\n<region> sample=up.wav key=c4\n";
        let s = parse(text, Path::new("/lib/inst.sfz"), &read).unwrap();
        let r: Vec<(String, (u8, u8))> = s.regions.iter().map(|r| (r.sample.file_name().unwrap().to_string_lossy().to_string(), r.keys)).collect();
        // a sample name may have spaces; c4 is 60, and octave_offset moves the keys after it
        assert_eq!(r, [("low note.wav".to_string(), (37, 37)), ("High note.wav".to_string(), (75, 127)), ("up.wav".to_string(), (72, 72))]);
        // an include that isn't there is an error
        let e = parse("#include \"gone.sfz\"\n", Path::new("/lib/inst.sfz"), &read).unwrap_err();
        assert!(e.contains("#include \"gone.sfz\""), "{e}");
    }

    #[test]
    fn what_is_not_supported_is_named() {
        let s = sfz("<curve> v000=0\n<global> cutoff=500 fil_type=lpf_2p region_label=x\n<region> sample=a.wav xfin_locc1=0 xfin_hicc1=64\n<region> sample=*sine\n<region> sample=b.wav hicc64=63\n<region> sample=c.wav locc64=64\n<region> sample=d.wav loop_mode=bounce");
        assert_eq!(s.skipped, ["<curve>", "cutoff", "fil_type", "hicc64", "locc64", "loop_mode=bounce", "sample=*sine", "xfin_hicc1", "xfin_locc1"]);
        // the pedal is up: the region for a pressed pedal is left out
        let names: Vec<String> = s.regions.iter().map(|r| r.sample.file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, ["a.wav", "b.wav", "d.wav"]);
        assert_eq!(s.notes(), ["inst uses what isn't supported: <curve>, cutoff, fil_type, hicc64, locc64, loop_mode=bounce, sample=*sine, xfin_hicc1 and 1 more"]);
        assert!(sfz("<region> sample=a.wav").notes().is_empty());
    }

    #[test]
    fn round_robin_random_release_and_loops_are_read() {
        let s = sfz(
            "<group> key=60 seq_length=2\n<region> sample=a1.wav seq_position=1\n<region> sample=a2.wav seq_position=2\n\
             <group> key=62 lorand=0 hirand=0.5\n<region> sample=r1.wav\n<region> sample=r2.wav lorand=0.5 hirand=1\n\
             <region> sample=rel.wav key=60 trigger=release rt_decay=6\n\
             <region> sample=loop.wav key=64 loop_mode=loop_continuous loop_start=100 loop_end=899\n\
             <region> sample=sus.wav key=65 loopmode=loop_sustain\n\
             <region> sample=hit.wav key=66 loop_mode=one_shot loop_start=1 loop_end=5 group=1 off_by=2\n\
             <region> sample=env.wav key=67 ampeg_delay=0.1 ampeg_attack=0.2 ampeg_hold=0.3 ampeg_decay=0.4 ampeg_sustain=50 ampeg_release=0.6",
        );
        let r = &s.regions;
        assert_eq!((r[0].seq, r[1].seq), ((2, 1), (2, 2)));
        assert_eq!((r[2].rand, r[3].rand), ((0.0, 0.5), (0.5, 1.0)));
        assert_eq!((r[4].trigger, r[4].rt_decay), (Trigger::Release, 6.0));
        assert_eq!((r[5].loop_mode, r[5].loop_frames), (Some(LoopMode::Continuous), Some((100, 900))));
        assert_eq!((r[6].loop_mode, r[6].loop_frames), (Some(LoopMode::Sustain), None));
        assert_eq!((r[7].loop_mode, r[7].loop_frames, r[7].group, r[7].off_by), (Some(LoopMode::OneShot), None, 1, Some(2)));
        assert_eq!(r[8].ampeg, Ampeg { delay: 0.1, attack: 0.2, hold: 0.3, decay: 0.4, sustain: 50.0, release: 0.6 });
    }

    #[test]
    fn keyswitches_are_read() {
        let s = sfz("<global> sw_lokey=c1 sw_hikey=d1 sw_default=c1\n<group> sw_last=c1\n<region> sample=legato.wav\n<group> sw_last=d1\n<region> sample=staccato.wav");
        assert_eq!(s.keyswitch, Some(Keyswitch { lo: 24, hi: 26, default: Some(24) }));
        assert_eq!((s.regions[0].sw_last, s.regions[1].sw_last), (Some(24), Some(26)));
    }

    #[test]
    fn the_song_id_holds_the_path() {
        let id = plugin_id(Path::new("D:\\libs\\VSCO\\Violin Solo.sfz"));
        assert_eq!(id, "builtin:sfz:D:/libs/VSCO/Violin Solo.sfz");
        assert_eq!(path_of(&id), Some("D:/libs/VSCO/Violin Solo.sfz"));
        assert_eq!(name_of("D:/libs/VSCO/Violin Solo.sfz"), "Violin Solo");
        assert_eq!(path_of("builtin:inst:piano"), None);
    }

    #[test]
    fn a_missing_file_and_missing_samples_are_said() {
        let dir = std::env::temp_dir().join(format!("sfz_missing_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let e = read(&dir.join("gone.sfz")).unwrap_err();
        assert_eq!(e, format!("not found: {}", dir.join("gone.sfz").display()));
        std::fs::write(dir.join("here.wav"), b"RIFF").unwrap();
        std::fs::write(dir.join("kit.sfz"), "<region> sample=here.wav key=36\n<region> sample=gone1.wav key=38\n<region> sample=gone2.wav key=40\n").unwrap();
        let s = read(&dir.join("kit.sfz")).unwrap();
        assert_eq!(s.regions.len(), 1);
        assert_eq!(s.notes(), [format!("kit is missing 2 samples, first {}", dir.join("gone1.wav").display())]);
        // a changed file is read again
        assert_eq!(load(&dir.join("kit.sfz")).unwrap().regions.len(), 1);
        std::fs::write(dir.join("kit.sfz"), "<region> sample=here.wav key=36\n<region> sample=here.wav key=37\n").unwrap();
        assert_eq!(load(&dir.join("kit.sfz")).unwrap().regions.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
