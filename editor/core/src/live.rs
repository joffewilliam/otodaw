//! The live view of changes (docs/editor.md, part 1, part 2 "Swapping in a changed track", part 4
//! and part 8): what a song change touched, the command log and the changes log, and the debounce
//! that turns a burst of file events into one update.
//!
//! No files are written here except the song lock, which the editor holds for a few milliseconds
//! while it reads the song, its history and the logs, so it sees them between two commands.

use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// ------------------------------------------------------------------ commands.log

/// One line of `reports/daw/<song>/commands.log`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LogLine {
    pub time: String,
    pub who: String,
    pub result: String,
    pub command: String,
}

/// Who ran a command written before the log had the `who` column (docs/editor.md, part 1).
pub const OLD_WHO: &str = "agent";

fn is_result(s: &str) -> bool {
    s == "ok" || s.starts_with("error")
}

/// `time <tab> who <tab> result <tab> command`, or the old `time <tab> result <tab> command`,
/// whose commands count as the agent's.
pub fn parse_log_line(line: &str) -> Option<LogLine> {
    let line = line.trim_end_matches(['\r', '\n']);
    let p: Vec<&str> = line.splitn(4, '\t').collect();
    if p.len() < 3 || p[0].is_empty() {
        return None;
    }
    if is_result(p[1]) {
        // old line: the command is everything after the result
        let command = line.splitn(3, '\t').nth(2).unwrap_or("").to_string();
        return Some(LogLine { time: p[0].into(), who: OLD_WHO.into(), result: p[1].into(), command });
    }
    if p.len() == 4 && is_result(p[2]) {
        return Some(LogLine { time: p[0].into(), who: p[1].into(), result: p[2].into(), command: p[3].into() });
    }
    None
}

// ------------------------------------------------------------------ changes.jsonl

/// One line of `reports/daw/<song>/changes.jsonl` (tools/music/daw/changes.py).
#[derive(Clone, Debug, PartialEq)]
pub enum ChangeRow {
    /// A command that changed the song, with what each part touched (`track:hat`, `sample:bass`,
    /// `section:intro`, `song`).
    Change { n: u64, who: String, command: String, touched: Vec<String> },
    /// An agent read the changes, or ended its turn (`done`).
    Mark { n: u64, who: String, mark: String },
}

pub fn parse_change_row(line: &str) -> Option<ChangeRow> {
    let v: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let n = v["n"].as_u64()?;
    let who = v["who"].as_str().unwrap_or(OLD_WHO).to_string();
    if let Some(m) = v["mark"].as_str() {
        return Some(ChangeRow::Mark { n, who, mark: m.into() });
    }
    let command = v["command"].as_str()?.to_string();
    let mut touched = vec![];
    for c in v["changed"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        for t in c["touched"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
            if let Some(t) = t.as_str() {
                if !touched.iter().any(|x| x == t) {
                    touched.push(t.to_string());
                }
            }
        }
    }
    Some(ChangeRow::Change { n, who, command, touched })
}

// ------------------------------------------------------------------ reading new lines

/// Reads the lines added to a file since the last read. Only whole lines: a line still being
/// written waits for the next read. A file that got shorter is read again from the start.
#[derive(Debug, Default)]
pub struct Tail {
    offset: u64,
    rest: Vec<u8>,
}

impl Tail {
    /// Start at the end of the file as it is, keeping the last `keep` lines for the first read.
    pub fn from_end(path: &Path, keep: usize) -> (Tail, Vec<String>) {
        let mut t = Tail::default();
        let lines = t.read(path);
        let skip = lines.len().saturating_sub(keep);
        (t, lines.into_iter().skip(skip).collect())
    }

    pub fn read(&mut self, path: &Path) -> Vec<String> {
        let Ok(mut f) = std::fs::File::open(path) else { return vec![] };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.offset {
            self.offset = 0;
            self.rest.clear();
        }
        if len == self.offset || f.seek(SeekFrom::Start(self.offset)).is_err() {
            return vec![];
        }
        let mut buf = Vec::new();
        if f.read_to_end(&mut buf).is_err() {
            return vec![];
        }
        self.offset += buf.len() as u64;
        self.rest.extend_from_slice(&buf);
        let Some(last_nl) = self.rest.iter().rposition(|&b| b == b'\n') else { return vec![] };
        let whole: Vec<u8> = self.rest.drain(..=last_nl).collect();
        String::from_utf8_lossy(&whole).lines().filter(|l| !l.trim().is_empty()).map(String::from).collect()
    }
}

// ------------------------------------------------------------------ the debounce

/// Turns file events into updates. An update waits until the files have been quiet for `quiet`.
/// While the process that wrote last is still running (a `daw.py` batch between two of its
/// lines), it waits for `batch_quiet` instead, so a batch is one update; a batch line that runs
/// long (a render) still shows what came before it. `max_wait` caps the wait from the first event.
#[derive(Clone, Debug)]
pub struct Debounce {
    pub quiet: Duration,
    pub batch_quiet: Duration,
    pub max_wait: Duration,
    first: Option<Instant>,
    last: Option<Instant>,
}

impl Default for Debounce {
    fn default() -> Self {
        Debounce::new(Duration::from_millis(100), Duration::from_millis(1500), Duration::from_secs(30))
    }
}

impl Debounce {
    pub fn new(quiet: Duration, batch_quiet: Duration, max_wait: Duration) -> Debounce {
        Debounce { quiet, batch_quiet, max_wait, first: None, last: None }
    }

    pub fn poke(&mut self, now: Instant) {
        self.first.get_or_insert(now);
        self.last = Some(now);
    }

    pub fn waiting(&self) -> bool {
        self.first.is_some()
    }

    /// When the update is due. writer_running: the process that wrote last is still running.
    pub fn due_at(&self, writer_running: bool) -> Option<Instant> {
        let (first, last) = (self.first?, self.last?);
        let q = if writer_running { self.batch_quiet } else { self.quiet };
        Some((last + q).min(first + self.max_wait))
    }

    /// True once: the update is due now; the next event starts a new wait.
    pub fn take(&mut self, now: Instant, writer_running: bool) -> bool {
        match self.due_at(writer_running) {
            Some(t) if now >= t => {
                self.first = None;
                self.last = None;
                true
            }
            _ => false,
        }
    }
}

// ------------------------------------------------------------------ the song as TOML values

/// A clip that is gone, for showing where it was.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ClipSpan {
    pub track: String,
    /// Start and end in bars from 1 (1.5 = beat 3 of bar 1).
    pub a: f64,
    pub b: f64,
}

/// The song file read as plain TOML values, so a change to any field shows, also fields the
/// timeline does not draw.
#[derive(Clone, Debug, Default)]
pub struct SongDoc {
    pub info: toml::Table,
    pub tracks: Vec<toml::Table>,
    /// Each clip as a canonical string (same clip, same string) and its table.
    pub clips: Vec<(String, toml::Table)>,
    pub samples: toml::Table,
    pub automation: Vec<toml::Table>,
    pub automation_clips: Vec<toml::Table>,
    /// Top-level keys other than song, tracks, clips, samples and automation.
    pub other: toml::Table,
}

/// A value as text with table keys sorted, so equal values give equal text whatever the key order.
fn canon(v: &toml::Value, out: &mut String) {
    match v {
        toml::Value::Table(t) => {
            let mut keys: Vec<&String> = t.keys().collect();
            keys.sort();
            out.push('{');
            for k in keys {
                out.push_str(&format!("{k:?}="));
                canon(&t[k.as_str()], out);
                out.push(',');
            }
            out.push('}');
        }
        toml::Value::Array(a) => {
            out.push('[');
            for x in a {
                canon(x, out);
                out.push(',');
            }
            out.push(']');
        }
        toml::Value::String(x) => out.push_str(&format!("{x:?}")),
        toml::Value::Integer(i) => out.push_str(&format!("{}", *i as f64)),
        toml::Value::Float(x) => out.push_str(&format!("{x}")),
        other => out.push_str(&other.to_string()),
    }
}

fn canon_table(t: &toml::Table) -> String {
    let mut out = String::new();
    canon(&toml::Value::Table(t.clone()), &mut out);
    out
}

fn tables(v: Option<&toml::Value>) -> Vec<toml::Table> {
    v.and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_table().cloned()).collect()).unwrap_or_default()
}

fn s<'a>(t: &'a toml::Table, k: &str) -> &'a str {
    t.get(k).and_then(|v| v.as_str()).unwrap_or("")
}

fn f(t: &toml::Table, k: &str) -> Option<f64> {
    t.get(k).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
}

impl SongDoc {
    pub fn parse(text: &str) -> Result<SongDoc, String> {
        let mut root: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
        let info = root.remove("song").and_then(|v| v.as_table().cloned()).unwrap_or_default();
        let tracks = tables(root.get("tracks"));
        let clips = tables(root.get("clips")).into_iter().map(|t| (canon_table(&t), t)).collect();
        let samples = root.get("samples").and_then(|v| v.as_table().cloned()).unwrap_or_default();
        let automation = tables(root.get("automation"));
        let automation_clips = tables(root.get("automation_clips"));
        for k in ["tracks", "clips", "samples", "automation", "automation_clips"] {
            root.remove(k);
        }
        Ok(SongDoc { info, tracks, clips, samples, automation, automation_clips, other: root })
    }

    pub fn track(&self, name: &str) -> Option<&toml::Table> {
        self.tracks.iter().find(|t| s(t, "name") == name)
    }

    /// Clip i's place in bars from 1, as the timeline draws it.
    pub fn span(&self, i: usize) -> ClipSpan {
        span_of(&self.clips[i].1)
    }

    /// The tracks below a group, at any depth (not the group itself).
    pub fn below(&self, group: &str) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        let mut todo = vec![group.to_string()];
        while let Some(g) = todo.pop() {
            for t in &self.tracks {
                let n = s(t, "name");
                if s(t, "group") == g && !out.iter().any(|x| x == n) && n != group {
                    out.push(n.to_string());
                    todo.push(n.to_string());
                }
            }
        }
        out
    }

    /// Clip indices by canonical string (one string can stand for several equal clips).
    pub fn index(&self) -> HashMap<&str, Vec<usize>> {
        let mut m: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, (k, _)) in self.clips.iter().enumerate() {
            m.entry(k.as_str()).or_default().push(i);
        }
        m
    }
}

fn span_of(c: &toml::Table) -> ClipSpan {
    let bars = c.get("bars").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let bar = |i: usize| bars.get(i).and_then(|v| v.as_integer()).unwrap_or(1) as f64;
    let beat = f(c, "beat").unwrap_or(1.0);
    let a = bar(0) + (beat - 1.0) / 4.0;
    let b = match f(c, "beats") {
        Some(n) => a + n / 4.0,
        None => bar(1) + 1.0,
    };
    ClipSpan { track: s(c, "track").to_string(), a, b }
}

// ------------------------------------------------------------------ what a change touched

/// What one song change touched.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Touch {
    /// Tracks that changed themselves, or whose clips or automation changed.
    pub tracks: BTreeSet<String>,
    pub sections: BTreeSet<String>,
    /// Clips (indices in the new song) that are new or changed.
    pub clips: Vec<usize>,
    /// Clips that are gone (their place in the old song).
    pub removed: Vec<ClipSpan>,
    /// Clips (indices in the new song) whose sound changes, so they wait for new audio.
    pub audio: Vec<usize>,
}

impl Touch {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.sections.is_empty() && self.clips.is_empty() && self.removed.is_empty() && self.audio.is_empty()
    }
}

/// Keys of the song table that don't change the sound.
const INFO_QUIET: [&str; 5] = ["name", "genre", "key", "sections", "bars"];

/// Whether a track change is only volume, pan or mute on an output the player mixes itself (a
/// track outside any group, a group feeding the master or a return, without volume or pan
/// automation), so the player applies it at once without new audio (mixer::live_gain).
fn live_only(old: &toml::Table, new: &toml::Table, doc: &SongDoc) -> bool {
    let name = s(new, "name");
    let top = s(new, "group").is_empty() || doc.track(s(new, "group")).is_none();
    if !top {
        return false;
    }
    let keys: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    let mut changed = keys.into_iter().filter(|k| old.get(*k) != new.get(*k));
    let only_mix = changed.all(|k| k == "volume_db" || k == "pan" || k == "mute");
    if !only_mix {
        return false;
    }
    let level_changed = old.get("volume_db") != new.get("volume_db") || old.get("pan") != new.get("pan");
    if !level_changed {
        return true; // mute alone is always live
    }
    let automated = doc.automation.iter().chain(doc.automation_clips.iter()).any(|a| s(a, "track") == name && a.get("fx").is_none());
    // a file rendered hard to one side has a silent side: it can't be panned back live
    let hard = f(old, "pan").map(|p| p.abs() >= 1.0).unwrap_or(false) && old.get("pan") != new.get("pan");
    !automated && !hard
}

/// What changed from `old` to `new` (None: there was no song).
pub fn diff(old: Option<&SongDoc>, new: &SongDoc) -> Touch {
    let mut t = Touch::default();
    let Some(old) = old else {
        t.tracks = new.tracks.iter().map(|x| s(x, "name").to_string()).collect();
        t.clips = (0..new.clips.len()).collect();
        t.audio = t.clips.clone();
        return t;
    };
    // clips: the same clip in both songs is unchanged, whatever its place in the list
    let mut left: HashMap<&str, usize> = HashMap::new();
    for (k, _) in &old.clips {
        *left.entry(k.as_str()).or_default() += 1;
    }
    for (i, (k, c)) in new.clips.iter().enumerate() {
        match left.get_mut(k.as_str()) {
            Some(n) if *n > 0 => *n -= 1,
            _ => {
                t.clips.push(i);
                t.tracks.insert(s(c, "track").to_string());
            }
        }
    }
    for (k, c) in &old.clips {
        if let Some(n) = left.get_mut(k.as_str()) {
            if *n > 0 {
                *n -= 1;
                let sp = span_of(c);
                t.tracks.insert(sp.track.clone());
                t.removed.push(sp);
            }
        }
    }
    let mut audio: BTreeSet<usize> = t.clips.iter().copied().collect();
    // tracks whose sound changes: all their clips wait for new audio
    let mut sound: BTreeSet<String> = BTreeSet::new();
    for nt in &new.tracks {
        let name = s(nt, "name");
        match old.track(name) {
            None => {
                t.tracks.insert(name.to_string());
                sound.insert(name.to_string());
            }
            Some(ot) if ot != nt => {
                t.tracks.insert(name.to_string());
                if !live_only(ot, nt, new) {
                    sound.insert(name.to_string());
                }
            }
            _ => {}
        }
    }
    for ot in &old.tracks {
        let name = s(ot, "name");
        if new.track(name).is_none() {
            t.tracks.insert(name.to_string());
        }
    }
    let auto_key = |a: &toml::Table| (s(a, "track").to_string(), s(a, "param").to_string(), a.get("fx").map(|v| {
        let mut o = String::new();
        canon(v, &mut o);
        o
    }));
    let oa: BTreeMap<_, _> = old.automation.iter().map(|a| (auto_key(a), a)).collect();
    let na: BTreeMap<_, _> = new.automation.iter().map(|a| (auto_key(a), a)).collect();
    for k in oa.keys().chain(na.keys()) {
        if oa.get(k) != na.get(k) {
            t.tracks.insert(k.0.clone());
            sound.insert(k.0.clone());
        }
    }
    let clips_by_track = |d: &SongDoc| {
        let mut m: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for c in &d.automation_clips {
            m.entry(s(c, "track").to_string()).or_default().push(canon_table(c));
        }
        m
    };
    let (oc, nc) = (clips_by_track(old), clips_by_track(new));
    for k in oc.keys().chain(nc.keys()) {
        if oc.get(k) != nc.get(k) {
            t.tracks.insert(k.clone());
            sound.insert(k.clone());
        }
    }
    // a group's sound changes its tracks; a return's or a group's sound changes the tracks that send to it
    let mut feeding: BTreeSet<String> = BTreeSet::new();
    for n in &sound {
        feeding.insert(n.clone());
        feeding.extend(new.below(n));
        if new.track(n).map(|x| matches!(s(x, "kind"), "return" | "group")).unwrap_or(false) {
            for x in &new.tracks {
                let sends = x.get("sends").and_then(|v| v.as_table());
                if sends.map(|m| m.contains_key(n.as_str())).unwrap_or(false) {
                    feeding.insert(s(x, "name").to_string());
                    feeding.extend(new.below(s(x, "name")));
                }
            }
        }
    }
    // samples: the clips that play a changed sample
    let mut samples: BTreeSet<&str> = BTreeSet::new();
    for (k, v) in &new.samples {
        if old.samples.get(k) != Some(v) {
            samples.insert(k.as_str());
        }
    }
    // song settings and anything else at the top that changes the sound: every clip
    let all = old.other != new.other
        || old.info.keys().chain(new.info.keys()).any(|k| !INFO_QUIET.contains(&k.as_str()) && old.info.get(k) != new.info.get(k));
    for (i, (_, c)) in new.clips.iter().enumerate() {
        let tr = s(c, "track");
        let rekeyed = (c.contains_key("notes") || c.contains_key("pattern")) && note_key(old, c) != note_key(new, c);
        if all || feeding.contains(tr) || samples.contains(s(c, "sample")) || rekeyed {
            audio.insert(i);
            if !all {
                t.tracks.insert(tr.to_string());
            }
        }
    }
    t.audio = audio.into_iter().collect();
    // sections
    let secs = |d: &SongDoc| -> BTreeMap<String, String> {
        d.info
            .get("sections")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_table()).map(|x| (s(x, "name").to_string(), canon_table(x))).collect())
            .unwrap_or_default()
    };
    let (os, ns) = (secs(old), secs(new));
    for k in os.keys().chain(ns.keys()) {
        if os.get(k) != ns.get(k) {
            t.sections.insert(k.clone());
        }
    }
    t
}

/// The key a note clip's scale degrees read against: its own, else the section it starts in, else the song's.
fn note_key(d: &SongDoc, c: &toml::Table) -> String {
    if !s(c, "key").is_empty() {
        return s(c, "key").to_string();
    }
    let bar = c.get("bars").and_then(|v| v.as_array()).and_then(|a| a.first()).and_then(|v| v.as_integer()).unwrap_or(0);
    let bars = |x: &toml::Table| -> Option<(i64, i64)> {
        let a = x.get("bars")?.as_array()?;
        Some((a.first()?.as_integer()?, a.get(1)?.as_integer()?))
    };
    let sections = d.info.get("sections").and_then(|v| v.as_array());
    let found = sections.into_iter().flatten().filter_map(|x| x.as_table()).find(|x| !s(x, "key").is_empty() && bars(x).is_some_and(|(a, b)| a <= bar && bar <= b));
    found.map_or_else(|| s(&d.info, "key").to_string(), |x| s(x, "key").to_string())
}

// ------------------------------------------------------------------ one command at a time

/// The song before each of the last `k` changes, from the history folder, then the song now:
/// k+1 texts, so change i went from texts[i] to texts[i+1]. None when the history does not line
/// up with `before` (the song as last read): an undo or redo in between, or a missed change.
pub fn chain(before: &str, history: &[Option<String>], now: &str, k: usize) -> Option<Vec<String>> {
    if k == 0 || history.len() < k {
        return None;
    }
    let tail = &history[history.len() - k..];
    if tail[0].as_deref() != Some(before) {
        return None;
    }
    let mut out = vec![];
    for t in tail {
        out.push(t.clone()?);
    }
    out.push(now.to_string());
    Some(out)
}

/// The history snapshots of a song, oldest first (`<folder>/.history/<song>/000123.toml`; a
/// `.none` file stands for no song file). Reads only the last `last` files.
pub fn read_history(dir: &Path, last: usize) -> Vec<Option<String>> {
    let Ok(rd) = std::fs::read_dir(dir) else { return vec![] };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && matches!(p.extension().and_then(|x| x.to_str()), Some("toml") | Some("none")))
        .collect();
    files.sort();
    let skip = files.len().saturating_sub(last);
    files[skip..]
        .iter()
        .map(|p| if p.extension().and_then(|x| x.to_str()) == Some("none") { None } else { std::fs::read_to_string(p).ok() })
        .collect()
}

// ------------------------------------------------------------------ the song lock

/// The song lock (tools/music/daw/songlock.py): `<song>.song.toml.lock`, made with an exclusive
/// create. The editor takes it only to read the song and its files between two commands.
pub struct ReadLock {
    path: PathBuf,
}

impl ReadLock {
    /// Take the lock now, or None when a command holds it.
    pub fn try_take(song: &Path) -> Option<ReadLock> {
        let path = PathBuf::from(format!("{}.lock", song.display()));
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).ok()?;
        let body = serde_json::json!({
            "pid": std::process::id(), "who": "editor", "command": "reading the song", "since": now_text(),
        });
        use std::io::Write;
        let _ = f.write_all(body.to_string().as_bytes());
        Some(ReadLock { path })
    }
}

impl Drop for ReadLock {
    fn drop(&mut self) {
        // A process reading the lock file keeps it from being deleted for that moment: retry.
        for _ in 0..200 {
            match std::fs::remove_file(&self.path) {
                Ok(()) => return,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        }
    }
}

/// The process id in a song lock, if one is there.
pub fn lock_owner(song: &Path) -> Option<u32> {
    let text = std::fs::read_to_string(format!("{}.lock", song.display())).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v["pid"].as_u64().map(|p| p as u32)
}

/// Whether a process is still running.
#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return false;
    }
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code);
        CloseHandle(h);
        ok == 0 || code == 259 // STILL_ACTIVE
    }
}

#[cfg(not(windows))]
pub fn pid_alive(pid: u32) -> bool {
    pid != 0 && Path::new(&format!("/proc/{pid}")).exists()
}

/// Local time as `HH:MM:SS` is what the log holds; the lock only needs something readable.
fn now_text() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("unix {secs}")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SONG: &str = r#"
[song]
name = "t"
bpm = 140.0
bars = 8
sections = [{ name = "a", bars = [1, 4] }, { name = "b", bars = [5, 8] }]

[samples.kick]
from = "kick.wav"

[samples.bass]
from = "bass.wav"
edits = ["gain -3dB"]

[[tracks]]
name = "drums"
kind = "group"

[[tracks]]
name = "kick"
group = "drums"

[[tracks]]
name = "hat"
group = "drums"

[[tracks]]
name = "bass"
volume_db = -3.0
sends = { verb = -12.0 }

[[tracks]]
name = "lead"
pan = 1.0

[[tracks]]
name = "verb"
kind = "return"
fx = ["reverb size=75%"]

[[clips]]
track = "kick"
bars = [1, 4]
sample = "kick"

[[clips]]
track = "hat"
bars = [1, 4]
sample = "kick"
gain_db = -6.0

[[clips]]
track = "bass"
bars = [1, 2]
sample = "bass"

[[clips]]
track = "bass"
bars = [3, 3]
beat = 3.0
beats = 2.0
sample = "bass"

[[clips]]
track = "lead"
bars = [5, 8]
sample = "bass"
"#;

    fn doc(text: &str) -> SongDoc {
        SongDoc::parse(text).unwrap()
    }

    fn edit(from: &str, to: &str) -> String {
        assert!(SONG.contains(from), "{from}");
        SONG.replacen(from, to, 1)
    }

    fn d(new: &str) -> Touch {
        diff(Some(&doc(SONG)), &doc(new))
    }

    fn set<const N: usize>(a: [&str; N]) -> BTreeSet<String> {
        a.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn same_song_touches_nothing() {
        assert!(d(SONG).is_empty());
        // the order of keys and clips doesn't matter
        let moved = SONG.replace("track = \"hat\"\nbars = [1, 4]\nsample = \"kick\"\ngain_db = -6.0", "track = \"hat\"\ngain_db = -6.0\nsample = \"kick\"\nbars = [1, 4]");
        assert!(d(&moved).is_empty());
    }

    #[test]
    fn changed_clip_is_new_and_waits_for_audio() {
        let t = d(&edit("gain_db = -6.0", "gain_db = -9.0"));
        assert_eq!(t.tracks, set(["hat"]));
        assert_eq!(t.clips, vec![1]);
        assert_eq!(t.audio, vec![1]);
        assert_eq!(t.removed, vec![ClipSpan { track: "hat".into(), a: 1.0, b: 5.0 }]);
    }

    #[test]
    fn removed_clip_shows_where_it_was_and_nothing_waits() {
        let new = edit("[[clips]]\ntrack = \"bass\"\nbars = [3, 3]\nbeat = 3.0\nbeats = 2.0\nsample = \"bass\"\n", "");
        let t = d(&new);
        assert_eq!(t.tracks, set(["bass"]));
        assert!(t.clips.is_empty() && t.audio.is_empty());
        assert_eq!(t.removed, vec![ClipSpan { track: "bass".into(), a: 3.5, b: 4.0 }]);
    }

    #[test]
    fn added_clip() {
        let new = format!("{SONG}\n[[clips]]\ntrack = \"hat\"\nbars = [5, 8]\nsample = \"kick\"\n");
        let t = d(&new);
        assert_eq!((t.tracks.clone(), t.clips.clone(), t.audio.clone()), (set(["hat"]), vec![5], vec![5]));
        assert!(t.removed.is_empty());
    }

    #[test]
    fn group_effect_waits_for_all_its_tracks() {
        let new = edit("name = \"drums\"\nkind = \"group\"", "name = \"drums\"\nkind = \"group\"\nfx = [\"comp\"]");
        let t = d(&new);
        assert_eq!(t.tracks, set(["drums", "hat", "kick"]));
        assert!(t.clips.is_empty());
        assert_eq!(t.audio, vec![0, 1]);
    }

    #[test]
    fn return_effect_waits_for_the_tracks_that_send_to_it() {
        let t = d(&edit("reverb size=75%", "reverb size=50%"));
        assert_eq!(t.tracks, set(["bass", "verb"]));
        assert_eq!(t.audio, vec![2, 3]);
    }

    #[test]
    fn volume_on_an_output_the_player_mixes_is_live() {
        let t = d(&edit("volume_db = -3.0", "volume_db = -6.0"));
        assert_eq!(t.tracks, set(["bass"]));
        assert!(t.audio.is_empty(), "the player applies it at once");
        // mute too
        let t = d(&edit("name = \"bass\"\n", "name = \"bass\"\nmute = true\n"));
        assert!(t.audio.is_empty());
    }

    #[test]
    fn volume_inside_a_group_waits() {
        let t = d(&edit("name = \"hat\"\ngroup = \"drums\"", "name = \"hat\"\ngroup = \"drums\"\nvolume_db = -6.0"));
        assert_eq!(t.tracks, set(["hat"]));
        assert_eq!(t.audio, vec![1]);
    }

    #[test]
    fn pan_from_hard_side_or_with_automation_waits() {
        let t = d(&edit("pan = 1.0", "pan = 0.0"));
        assert_eq!(t.audio, vec![4], "rendered hard right: the left side is silent");
        let auto = format!("{SONG}\n[[automation]]\ntrack = \"bass\"\nparam = \"volume_db\"\npoints = [[1.0, -3.0]]\n");
        let both = auto.replacen("volume_db = -3.0", "volume_db = -6.0", 1);
        let t = diff(Some(&doc(&auto)), &doc(&both));
        assert_eq!(t.audio, vec![2, 3], "volume automation is baked into the file");
    }

    #[test]
    fn automation_change_waits_for_the_track() {
        let a = format!("{SONG}\n[[automation]]\ntrack = \"lead\"\nparam = \"cutoff\"\nfx = 1\npoints = [[1.0, 300.0]]\n");
        let b = a.replace("[[1.0, 300.0]]", "[[1.0, 900.0]]");
        let t = diff(Some(&doc(&a)), &doc(&b));
        assert_eq!((t.tracks, t.audio), (set(["lead"]), vec![4]));
    }

    #[test]
    fn sample_edit_waits_for_the_clips_that_play_it() {
        let t = d(&edit("edits = [\"gain -3dB\"]", "edits = [\"gain -6dB\"]"));
        assert_eq!(t.tracks, set(["bass", "lead"]));
        assert_eq!(t.audio, vec![2, 3, 4]);
        assert!(t.clips.is_empty());
    }

    #[test]
    fn tempo_waits_for_every_clip_but_a_section_does_not() {
        let t = d(&edit("bpm = 140.0", "bpm = 150.0"));
        assert_eq!(t.audio, vec![0, 1, 2, 3, 4]);
        let t = d(&edit("{ name = \"b\", bars = [5, 8] }", "{ name = \"b\", bars = [5, 7] }"));
        assert_eq!(t.sections, set(["b"]));
        assert!(t.audio.is_empty() && t.tracks.is_empty());
    }

    #[test]
    fn a_section_key_changes_the_note_clips_that_read_it() {
        let note = "\n[[clips]]\ntrack = \"lead\"\nbars = [5, 5]\nsample = \"\"\nnotes = \"1 3\"\n";
        let with = format!("{SONG}{note}");
        let after = with.replace("{ name = \"b\", bars = [5, 8] }", "{ name = \"b\", bars = [5, 8], key = \"E major\" }");
        assert_ne!(with, after);
        let t = diff(Some(&doc(&with)), &doc(&after));
        assert_eq!(t.audio, vec![5]);
        assert!(t.tracks.contains("lead"));
        assert_eq!(t.sections, set(["b"]));
    }

    #[test]
    fn new_and_removed_tracks() {
        let t = d(&format!("{SONG}\n[[tracks]]\nname = \"pad\"\n"));
        assert_eq!(t.tracks, set(["pad"]));
        assert!(t.audio.is_empty());
        let t = d(&edit("[[tracks]]\nname = \"lead\"\npan = 1.0\n", ""));
        assert!(t.tracks.contains("lead"));
    }

    #[test]
    fn no_song_before_means_everything_is_new() {
        let t = diff(None, &doc(SONG));
        assert_eq!(t.clips.len(), 5);
        assert_eq!(t.audio.len(), 5);
    }

    #[test]
    fn equal_clips_count_one_by_one() {
        let two = format!("{SONG}\n[[clips]]\ntrack = \"kick\"\nbars = [1, 4]\nsample = \"kick\"\n");
        let t = diff(Some(&doc(SONG)), &doc(&two));
        assert_eq!(t.clips, vec![5], "only the second copy is new");
        let t = diff(Some(&doc(&two)), &doc(SONG));
        assert_eq!(t.removed.len(), 1);
        assert!(t.clips.is_empty());
    }

    #[test]
    fn real_song_diff_is_fast_and_exact() {
        let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/music/songs/riddim_01.song.toml");
        let text = std::fs::read_to_string(p).unwrap();
        let a = doc(&text);
        assert_eq!(a.clips.len(), 932);
        let t0 = Instant::now();
        let t = diff(Some(&a), &a);
        assert!(t.is_empty());
        assert!(t0.elapsed() < Duration::from_millis(200), "{:?}", t0.elapsed());
    }

    #[test]
    fn log_lines_new_and_old() {
        assert_eq!(
            parse_log_line("2026-11-05 22:04:11\tuser\tok\ttrack set hat vol=-6dB\n"),
            Some(LogLine { time: "2026-11-05 22:04:11".into(), who: "user".into(), result: "ok".into(), command: "track set hat vol=-6dB".into() })
        );
        assert_eq!(
            parse_log_line("2026-11-05 21:33:54\tok\tnew 'key=D# minor' bpm=140"),
            Some(LogLine { time: "2026-11-05 21:33:54".into(), who: OLD_WHO.into(), result: "ok".into(), command: "new 'key=D# minor' bpm=140".into() })
        );
        let e = parse_log_line("2026-11-05 21:40:00\terror: no track 'hatt'; did you mean hat?\ttrack set hatt vol=-6").unwrap();
        assert_eq!((e.who.as_str(), e.result.as_str(), e.command.as_str()), (OLD_WHO, "error: no track 'hatt'; did you mean hat?", "track set hatt vol=-6"));
        let e = parse_log_line("2026-11-05 21:40:00\tcodex\terror: the song is busy\tclip remove zap 34").unwrap();
        assert_eq!((e.who.as_str(), e.result.as_str()), ("codex", "error: the song is busy"));
        // an old line whose command holds a tab keeps it
        assert_eq!(parse_log_line("t\tok\ta\tb").unwrap().command, "a\tb");
        assert_eq!(parse_log_line(""), None);
        assert_eq!(parse_log_line("just text"), None);
    }

    #[test]
    fn change_rows() {
        let r = parse_change_row(r#"{"n": 12, "time": "2026-11-05 22:04:11", "who": "user", "command": "track set hat vol=-6dB", "changed": [{"subject": "hat volume", "touched": ["track:hat"]}, {"touched": ["track:hat", "sample:x"]}]}"#);
        assert_eq!(r, Some(ChangeRow::Change { n: 12, who: "user".into(), command: "track set hat vol=-6dB".into(), touched: vec!["track:hat".into(), "sample:x".into()] }));
        let m = parse_change_row(r#"{"n": 13, "time": "x", "who": "claude", "mark": "done"}"#);
        assert_eq!(m, Some(ChangeRow::Mark { n: 13, who: "claude".into(), mark: "done".into() }));
        assert_eq!(parse_change_row("{bad"), None);
    }

    #[test]
    fn tail_reads_whole_lines_only() {
        let dir = std::env::temp_dir().join(format!("live_tail_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("commands.log");
        std::fs::write(&p, "a\nb\nc\n").unwrap();
        let (mut t, first) = Tail::from_end(&p, 2);
        assert_eq!(first, vec!["b", "c"]);
        assert!(t.read(&p).is_empty());
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        f.write_all(b"d\ne").unwrap();
        assert_eq!(t.read(&p), vec!["d"]);
        f.write_all(b"e\n").unwrap();
        assert_eq!(t.read(&p), vec!["ee"]);
        drop(f);
        std::fs::write(&p, "x\n").unwrap(); // shorter: read from the start
        assert_eq!(t.read(&p), vec!["x"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn debounce_makes_a_burst_one_update() {
        let ms = Duration::from_millis;
        let mut b = Debounce::new(ms(100), ms(1500), ms(30_000));
        let t0 = Instant::now();
        assert!(!b.take(t0, false));
        // 50 lines 20 ms apart: nothing is due until 100 ms after the last
        for i in 0..50 {
            b.poke(t0 + ms(20 * i));
            assert!(!b.take(t0 + ms(20 * i + 1), false));
        }
        let last = t0 + ms(20 * 49);
        assert!(!b.take(last + ms(99), false));
        assert!(b.take(last + ms(100), false));
        assert!(!b.take(last + ms(200), false), "once");
        assert!(!b.waiting());
    }

    #[test]
    fn debounce_waits_longer_while_a_batch_runs() {
        let ms = Duration::from_millis;
        let mut b = Debounce::new(ms(100), ms(1500), ms(30_000));
        let t0 = Instant::now();
        // a daw.py batch: a line every 260 ms, the process still running
        for i in 0..50 {
            let t = t0 + ms(260 * i);
            b.poke(t);
            assert!(!b.take(t + ms(259), true), "line {i}");
        }
        let last = t0 + ms(260 * 49);
        // the batch ends: due 100 ms after its last write
        assert!(b.take(last + ms(100), false));
        // a long line in a running batch shows what came before it
        b.poke(last + ms(1000));
        assert!(!b.take(last + ms(2499), true));
        assert!(b.take(last + ms(2500), true));
    }

    #[test]
    fn debounce_caps_the_wait() {
        let ms = Duration::from_millis;
        let mut b = Debounce::new(ms(100), ms(1500), ms(1000));
        let t0 = Instant::now();
        for i in 0..20 {
            b.poke(t0 + ms(50 * i));
        }
        assert!(b.take(t0 + ms(1000), true));
    }

    #[test]
    fn chain_lines_up_with_history() {
        let h = vec![Some("v0".to_string()), Some("v1".into()), Some("v2".into())];
        assert_eq!(chain("v1", &h, "v3", 2), Some(vec!["v1".into(), "v2".into(), "v3".into()]));
        assert_eq!(chain("v2", &h, "v3", 1), Some(vec!["v2".into(), "v3".into()]));
        assert_eq!(chain("v0", &h, "v3", 2), None, "a change was missed or undone");
        assert_eq!(chain("v1", &h, "v3", 5), None);
        assert_eq!(chain("v1", &h, "v3", 0), None);
        let none = vec![None, Some("v1".to_string())];
        assert_eq!(chain("v1", &none, "v2", 1), Some(vec!["v1".into(), "v2".into()]));
    }

    #[test]
    fn read_lock_is_exclusive_and_goes_away() {
        let dir = std::env::temp_dir().join(format!("live_lock_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let song = dir.join("t.song.toml");
        let a = ReadLock::try_take(&song).expect("free");
        assert!(ReadLock::try_take(&song).is_none(), "held");
        assert_eq!(lock_owner(&song), Some(std::process::id()));
        assert!(pid_alive(std::process::id()));
        drop(a);
        assert!(!PathBuf::from(format!("{}.lock", song.display())).exists());
        assert!(ReadLock::try_take(&song).is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
