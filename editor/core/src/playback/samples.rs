//! The song's samples for the live engine, built on a thread of their own by the Rust sample
//! editor (`songrender::edits::Editor`), so playback never waits for a build. The mapping takes
//! only samples that are ready (`Ready`); a clip whose sample isn't built yet is left silent, and
//! a sample whose edits changed plays its last build until the new one is ready.
//!
//! Each song version gets one pass: every sample a clip plays is keyed by its edit chain
//! (`Editor::chain_key`), and only a sample whose key changed is built again. A newer version
//! that arrives during a pass starts a new pass at once; what was built stays built.
//!
//! Sound options (`Job::Prebuild`): the options of the open offers build in the idle time after
//! the song's own passes, one sample at a time, into `Ready::pre_kept` under the same chain keys
//! the play path looks up. A song job (an option played, an edit, a pick) always goes first: it
//! takes what is built, and a sample being built finishes first and is taken by that job, never
//! built twice. A new `Job::Prebuild` replaces the wanted options; the ones it leaves out stop.
//!
//! After the first complete pass of a song, the thread renders the whole song offline once
//! (`render_song` with the master) to find the master's gain and ceiling, which the live master
//! then uses (playback/master.rs).

use crossbeam_channel::{Receiver, Sender, TryRecvError};
use music_model::song::Song;
use songrender::edits::{EditConfig, Editor};
use songrender::render::{render_song, RenderConfig, RenderRequest};
use songrender::samples::Built;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// One sample or slice as the mapping uses it.
#[derive(Clone)]
pub struct ReadySample {
    /// The chain key it was built with (with `.<slice>` for a slice).
    pub key: String,
    pub built: Arc<Built>,
    /// The measured root, for note clips (None: not asked, or no clear pitch).
    pub root: Option<Option<f64>>,
}

/// What the builder has, shared with the mapping.
#[derive(Default)]
pub struct Ready {
    /// Which song (opened count) these samples belong to.
    pub song: u64,
    pub samples: HashMap<String, ReadySample>,
    /// The built file of each whole sample (`daw_edits/<name>_<key>.npz`), for the waveforms,
    /// and a count that goes up when it changes.
    pub files: HashMap<String, (PathBuf, usize)>,
    pub files_n: u64,
    /// Samples that failed, with why (the clip stays silent).
    pub failed: HashMap<String, (String, String)>,
    /// The newest song version whose every sample is ready with its current key.
    pub complete: u64,
    /// The newest job (`Job::Open`/`Job::Song` `seq`) whose pass ran to its end: every sample of
    /// that song is built, or failed.
    pub passed: u64,
    /// Samples a later version replaced, by key, newest last (at most `KEPT`): going back to one
    /// (A/B between sound options, undo) takes it from here instead of building it again.
    pub kept: VecDeque<ReadySample>,
    /// Samples built ahead for sound options (at most `PRE_KEPT`), by key. A pass takes from here
    /// like from `kept`.
    pub pre_kept: VecDeque<ReadySample>,
    /// How each wanted option's build stands: (offer, option number, state), in the order wanted.
    pub pre: Vec<(String, i64, PreState)>,
    /// How many `Job::Prebuild`s of this song the builder has taken.
    pub pre_taken: u64,
    /// The pass going on: samples done and the total, and the sample being built.
    pub done: usize,
    pub total: usize,
    pub building: String,
    /// Names of the samples whose source file is missing, as of the last pass.
    pub missing: Vec<String>,
    /// Seconds the last pass took, and how many it built (not from a cache).
    pub last_pass_s: f64,
    pub last_built: usize,
}

impl Ready {
    /// The sample `name` for the mapping. For a note clip the root must be known too.
    pub fn get(&self, name: &str, need_root: bool) -> Option<&ReadySample> {
        self.samples.get(name).filter(|s| !need_root || s.root.is_some())
    }
}

/// The master's settings from an offline render of the whole song.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MasterFound {
    pub song: u64,
    pub version: u64,
    pub gain_db: f64,
    pub ceiling_db: f64,
    pub seconds: f64,
}

/// How many replaced samples `Ready::kept` holds.
pub const KEPT: usize = 48;
/// How many samples built ahead for options `Ready::pre_kept` holds.
pub const PRE_KEPT: usize = 96;

/// How an option's background build stands.
#[derive(Clone, Debug, PartialEq)]
pub enum PreState {
    Waiting,
    Building,
    Ready,
    /// One short line: why.
    Failed(String),
}

/// An option to build ahead: its number and its song (the open song with the option in it), or
/// why it can't be made.
#[derive(Clone)]
pub struct PreOption {
    pub n: i64,
    pub song: Result<Arc<Song>, String>,
}

#[derive(Clone)]
pub struct PreOffer {
    pub name: String,
    pub options: Vec<PreOption>,
}

/// A seam for tests, like the audio seams: called just before each sample build (`ahead`: for a
/// sound option's background build). An error fails that build with the text; the call may wait,
/// so a test holds a build and checks what runs meanwhile.
pub trait BuildHook: Send + Sync {
    fn before(&self, sample: &str, key: &str, ahead: bool) -> Result<(), String>;
}

/// The first line of `why`, cut short, for the one line an option shows.
pub fn short_why(why: &str) -> String {
    let line = why.lines().next().unwrap_or("").trim();
    if line.chars().count() > 90 {
        let cut: String = line.chars().take(89).collect();
        format!("{cut}…")
    } else {
        line.to_string()
    }
}

pub enum Job {
    /// A song opened (a new song count): forget what was built for the last one. `seq` counts the
    /// jobs sent (`Ready::passed`).
    Open { song: u64, version: u64, seq: u64, data: Arc<Song> },
    /// A newer version of the open song, or a sound option played in its place.
    Song { song: u64, version: u64, seq: u64, data: Arc<Song> },
    /// The options of the open offers to build ahead; replaces the ones wanted before. Never
    /// replaces or is replaced by a song job.
    Prebuild { song: u64, want: Vec<PreOffer> },
    Quit,
}

/// What the builder tells the player.
#[derive(Debug, Clone)]
pub enum Note {
    /// New samples are ready (map again).
    Samples,
    Master(MasterFound),
    /// The whole-song render found no master level (song count, why): the live player keeps its
    /// last level and the next edit tries again.
    MasterFailed(u64, String),
    Error(String),
}

pub struct Builder {
    pub tx: Sender<Job>,
    pub ready: Arc<Mutex<Ready>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Builder {
    /// `repo`: the code folder (genre files, recipes); `tools`, `plugins`: as the song model's
    /// settings have them. `render_threads`: engine workers for the master's render.
    pub fn start(repo: PathBuf, tools: PathBuf, plugins: Vec<PathBuf>, render_threads: usize, notes: Sender<Note>) -> Result<Builder, String> {
        Builder::start_with(repo, tools, plugins, render_threads, notes, None)
    }

    /// `start` with a hook called before each sample build (tests).
    pub fn start_with(repo: PathBuf, tools: PathBuf, plugins: Vec<PathBuf>, render_threads: usize, notes: Sender<Note>, hook: Option<Arc<dyn BuildHook>>) -> Result<Builder, String> {
        let (tx, rx) = crossbeam_channel::unbounded::<Job>();
        let ready = Arc::new(Mutex::new(Ready::default()));
        let r = ready.clone();
        let thread = std::thread::Builder::new()
            .name("live-samples".into())
            .spawn(move || {
                lower_priority();
                let cfg = EditConfig::with_tools(&repo, &tools, &plugins);
                let mut w = Work { ed: Editor::new(cfg), ready: r, notes, rx, render: RenderConfig { threads: render_threads, ..RenderConfig::new(&repo) }, song: 0, master_for: 0, master_failed: None, hook, pre: VecDeque::new(), pre_bad: HashMap::new(), pre_gen: 0 };
                w.run();
            })
            .map_err(|e| e.to_string())?;
        Ok(Builder { tx, ready, thread: Some(thread) })
    }
}

impl Drop for Builder {
    fn drop(&mut self) {
        let _ = self.tx.send(Job::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The builds share the machine with the audio thread and the UI.
fn lower_priority() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

/// The name a sample is ready under: the sample (or slice) name, and for a clip that starts at
/// another tempo than the song's, `<name>@<bpm>` (built with the song at that tempo, so its
/// stretch edit stretches to it).
pub fn ready_name(name: &str, at_bpm: Option<f64>) -> String {
    match at_bpm {
        Some(b) => format!("{name}@{b}"),
        None => name.to_string(),
    }
}

/// The name a clip's sample is ready under. A warped clip's build name holds the song's timing
/// and it builds with the song as it is, so it has no tempo.
pub fn clip_ready_name(song: &Song, timing: &music_model::timing::Timing, c: &music_model::song::Clip) -> String {
    let bpm = song.clip_bpm(timing, c);
    ready_name(&song.clip_build_name(timing, c), (!c.warped() && bpm != song.tempo()).then_some(bpm))
}

/// `ready_name` taken apart: (build name, tempo). A build name is a sample or slice, stretched
/// for a stretched clip (`Clip::build_name`).
fn split_ready(name: &str) -> (&str, Option<f64>) {
    match name.split_once('@') {
        Some((n, b)) => (n, b.parse().ok()),
        None => (name, None),
    }
}

/// The samples a song plays: (ready name, needs a root), in song order, each once.
pub fn used_samples(song: &Song) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = vec![];
    let timing = song.timing();
    let frozen = |track: &str| song.tracks.iter().any(|t| t.name == track && !t.frozen.is_empty());
    for t in song.tracks.iter().filter(|t| !t.frozen.is_empty()) {
        if !out.iter().any(|(n, _)| *n == t.frozen) {
            out.push((t.frozen.clone(), false));
        }
    }
    let flat = music_model::pattern::flat(song).unwrap_or(std::borrow::Cow::Borrowed(song));
    for c in flat.clips.iter().filter(|c| !c.mute && !c.sample.is_empty() && !frozen(&c.track)) {
        let note = c.is_note();
        let name = clip_ready_name(song, &timing, c);
        match out.iter_mut().find(|(n, _)| *n == name) {
            Some(e) => e.1 |= note,
            None => out.push((name, note)),
        }
    }
    // the samples of built-in instruments: the sampler's needs its root, drum pads don't
    for t in &song.tracks {
        let Some(p) = song.instrument(&t.name).filter(|p| p.is_builtin() && t.frozen.is_empty()) else { continue };
        let root = p.id == "builtin:sampler";
        for n in p.samples.iter().filter(|n| !n.is_empty()) {
            match out.iter_mut().find(|(x, _)| x == n) {
                Some(e) => e.1 |= root,
                None => out.push((n.clone(), root)),
            }
        }
    }
    out
}

struct Work {
    ed: Editor,
    ready: Arc<Mutex<Ready>>,
    notes: Sender<Note>,
    rx: Receiver<Job>,
    render: RenderConfig,
    song: u64,
    /// The song count the master was looked for.
    master_for: u64,
    /// The song version whose master render failed, so a newer version tries again.
    master_failed: Option<u64>,
    hook: Option<Arc<dyn BuildHook>>,
    /// The options still to build ahead: (offer, number, song), in order.
    pre: VecDeque<(String, i64, Arc<Song>)>,
    /// Chain keys whose build failed, with why: not tried again until the key changes.
    pre_bad: HashMap<String, String>,
    /// Counts the `Job::Prebuild`s taken, so a build going on sees it was replaced.
    pre_gen: u64,
}

enum Step {
    /// No option waits.
    None,
    Done,
    /// A song job came in: it goes first.
    Job(Job),
    Quit,
}

enum Next {
    Job(Job),
    Idle,
    Quit,
}

impl Work {
    fn run(&mut self) {
        let mut job = match self.idle() {
            Some(j) => j,
            None => return,
        };
        loop {
            let (song, version, seq, data) = match job {
                Job::Quit => return,
                // taken before it gets here (`absorb`)
                Job::Prebuild { .. } => unreachable!(),
                Job::Open { song, version, seq, data } => {
                    self.song = song;
                    self.pre.clear();
                    let mut r = self.ready.lock().unwrap();
                    *r = Ready { song, ..Ready::default() };
                    (song, version, seq, data)
                }
                Job::Song { song, version, seq, data } => (song, version, seq, data),
            };
            if song != self.song {
                job = match self.idle() {
                    Some(j) => j,
                    None => return,
                };
                continue;
            }
            match self.pass(version, seq, &data) {
                Next::Job(j) => {
                    job = j;
                    continue;
                }
                Next::Quit => return,
                Next::Idle => {}
            }
            if self.master_for != song || self.master_failed.is_some_and(|v| version > v) {
                self.master_for = song;
                self.master_failed = match self.find_master(song, version, &data) {
                    Ok(()) => None,
                    Err(why) => {
                        let _ = self.notes.send(Note::MasterFailed(song, why));
                        Some(version)
                    }
                };
            }
            job = match self.idle() {
                Some(j) => j,
                None => return,
            };
        }
    }

    /// Take a `Job::Prebuild` into the wanted options (-> None), pass any other job on.
    fn absorb(&mut self, j: Job) -> Option<Job> {
        let Job::Prebuild { song, want } = j else { return Some(j) };
        self.pre_gen += 1;
        if song != self.song {
            return None;
        }
        self.pre.clear();
        let mut states: Vec<(String, i64, PreState)> = vec![];
        for o in want {
            for x in o.options {
                match x.song {
                    Ok(s) => {
                        states.push((o.name.clone(), x.n, PreState::Waiting));
                        self.pre.push_back((o.name.clone(), x.n, s));
                    }
                    Err(e) => states.push((o.name.clone(), x.n, PreState::Failed(short_why(&e)))),
                }
            }
        }
        let mut r = self.ready.lock().unwrap();
        r.pre = states;
        r.pre_taken += 1;
        None
    }

    /// The newest song job waiting, or work on the options still wanted, or wait for a job.
    fn idle(&mut self) -> Option<Job> {
        loop {
            if let Some(j) = self.interrupted() {
                return Some(j);
            }
            match self.prebuild_step() {
                Step::Done => continue,
                Step::Job(j) => return Some(j),
                Step::Quit => return Some(Job::Quit),
                Step::None => {}
            }
            let j = self.rx.recv().ok()?;
            let Some(mut j) = self.absorb(j) else { continue };
            while let Ok(k) = self.rx.try_recv() {
                if let Some(k) = self.absorb(k) {
                    j = newer(j, k);
                }
            }
            return Some(j);
        }
    }

    /// A newer song job, if one came in (keeps the newest; an Open wins over Songs before it).
    fn interrupted(&mut self) -> Option<Job> {
        let mut out: Option<Job> = None;
        loop {
            match self.rx.try_recv() {
                Ok(k) => {
                    if let Some(k) = self.absorb(k) {
                        out = Some(match out.take() {
                            Some(j) => newer(j, k),
                            None => k,
                        });
                    }
                }
                Err(TryRecvError::Empty) => return out,
                Err(TryRecvError::Disconnected) => return Some(Job::Quit),
            }
        }
    }

    fn set_pre(&self, offer: &str, n: i64, st: PreState) {
        let mut r = self.ready.lock().unwrap();
        if let Some(e) = r.pre.iter_mut().find(|e| e.0 == offer && e.1 == n) {
            e.2 = st;
        }
    }

    /// Build the next wanted option's samples that aren't built yet, one sample at a time. Runs
    /// only when no song job waits, and gives way to one between two samples.
    fn prebuild_step(&mut self) -> Step {
        let Some((offer, n, song_in)) = self.pre.pop_front() else { return Step::None };
        let gen = self.pre_gen;
        self.set_pre(&offer, n, PreState::Building);
        for (name, need_root) in used_samples(&song_in) {
            if let Some(j) = self.interrupted() {
                if gen == self.pre_gen {
                    self.set_pre(&offer, n, PreState::Waiting);
                    self.pre.push_front((offer, n, song_in));
                }
                return match j {
                    Job::Quit => Step::Quit,
                    j => Step::Job(j),
                };
            }
            if gen != self.pre_gen {
                // replaced: the new wanted options hold this one again if it is still wanted
                return Step::Done;
            }
            self.ed.new_request();
            let (sname, at_bpm) = split_ready(&name);
            let at_song;
            let song: &Song = match at_bpm {
                Some(b) => {
                    at_song = song_in.at_bpm(b);
                    &at_song
                }
                None => &song_in,
            };
            let key = match self.ed.build_key(song, sname) {
                Ok(k) => k,
                Err(e) => {
                    self.set_pre(&offer, n, PreState::Failed(short_why(e.text())));
                    return Step::Done;
                }
            };
            let have = {
                let r = self.ready.lock().unwrap();
                let ok = |s: &ReadySample| s.key == key && (!need_root || s.root.is_some());
                r.samples.get(&name).is_some_and(ok) || r.kept.iter().any(ok) || r.pre_kept.iter().any(ok)
            };
            if have {
                continue;
            }
            if let Some(why) = self.pre_bad.get(&key) {
                self.set_pre(&offer, n, PreState::Failed(short_why(why)));
                return Step::Done;
            }
            let hooked = self.hook.as_ref().map(|h| h.before(&name, &key, true)).unwrap_or(Ok(()));
            let res = match hooked {
                Err(e) => Err(e),
                Ok(()) => self
                    .ed
                    .sample(song, sname)
                    .and_then(|b| {
                        let root = if need_root { Some(self.ed.root_of(song, sname)?) } else { None };
                        Ok((b, root))
                    })
                    .map_err(|e| e.text().to_string()),
            };
            let _ = self.ed.take_built();
            match res {
                Ok((built, root)) => {
                    let mut r = self.ready.lock().unwrap();
                    r.pre_kept.retain(|k| k.key != key);
                    r.pre_kept.push_back(ReadySample { key, built, root });
                    while r.pre_kept.len() > PRE_KEPT {
                        r.pre_kept.pop_front();
                    }
                }
                Err(why) => {
                    self.pre_bad.insert(key, why.clone());
                    self.set_pre(&offer, n, PreState::Failed(short_why(&why)));
                    return Step::Done;
                }
            }
        }
        self.set_pre(&offer, n, PreState::Ready);
        Step::Done
    }

    fn pass(&mut self, version: u64, seq: u64, song_in: &Song) -> Next {
        let song = song_in;
        let t0 = Instant::now();
        let used = used_samples(song);
        {
            let mut r = self.ready.lock().unwrap();
            r.done = 0;
            r.total = used.len();
        }
        let mut missing: Vec<String> = vec![];
        let mut built = 0;
        let mut changed = false;
        for (k, (name, need_root)) in used.iter().enumerate() {
            if let Some(j) = self.interrupted() {
                return match j {
                    Job::Quit => Next::Quit,
                    j => Next::Job(j),
                };
            }
            self.ed.new_request();
            // a clip at another tempo: its sample builds with the song at that tempo
            let (sname, at_bpm) = split_ready(name);
            let at_song;
            let song: &Song = match at_bpm {
                Some(b) => {
                    at_song = song_in.at_bpm(b);
                    &at_song
                }
                None => song_in,
            };
            // a stretched clip's sample (`Clip::build_name`) is its sample's, stretched
            // and a pitched clip's (`^`) is that, pitched
            // and a warped clip's (`#`) is its sample's, read along the clip's warp map
            // and a filtered clip's (`!`) is that, through its low-pass
            let (unfiltered, _filter) = music_model::song::filter_parts(sname);
            let warped = music_model::warp::warp_parts(unfiltered);
            let (unpitched, pitch) = music_model::song::pitch_parts(warped.unwrap_or(unfiltered));
            let (untransposed, transpose) = music_model::song::transpose_parts(unpitched);
            let (plain, stretch) = music_model::song::stretch_parts(untransposed);
            let base = plain.split_once('.').map(|(b, _)| b).unwrap_or(plain);
            let key = match self.ed.build_key(song, sname) {
                Ok(k) => k,
                Err(e) => {
                    // a failed sample counts as done: the pass goes on and finishes
                    if self.ed.source_missing(song, base) && !missing.iter().any(|m| m == base) {
                        missing.push(base.to_string());
                    }
                    self.fail(name, "", e.text());
                    self.step_done(k);
                    continue;
                }
            };
            let have = {
                let r = self.ready.lock().unwrap();
                r.samples.get(name).map(|s| s.key == key && (!need_root || s.root.is_some())).unwrap_or(false) || r.failed.get(name).map(|f| f.0 == key).unwrap_or(false)
            };
            if !have && self.take_kept(song_in, name, base, &key) {
                let _ = self.notes.send(Note::Samples);
                self.step_done(k);
                continue;
            }
            if !have {
                self.ready.lock().unwrap().building = name.clone();
                let hooked = self.hook.as_ref().map(|h| h.before(name, &key, false)).unwrap_or(Ok(()));
                let res = match hooked {
                    Err(e) => Err(e),
                    Ok(()) => self
                        .ed
                        .sample(song, sname)
                        .and_then(|b| {
                            let root = if *need_root { Some(self.ed.root_of(song, sname)?) } else { None };
                            Ok((b, root))
                        })
                        .map_err(|e| e.text().to_string()),
                };
                built += self.ed.take_built().len();
                match res {
                    Ok((b, root)) => {
                        // the waveform shows the sample at the song tempo
                        let file = if at_bpm.is_none() && stretch.is_none() && pitch.is_none() && transpose.is_none() && warped.is_none() { self.ed.cache_file(song, base).ok() } else { None };
                        let edits = song.samples.get(base).map(|d| d.edits.len()).unwrap_or(0);
                        let mut r = self.ready.lock().unwrap();
                        if let Some(f) = file {
                            if r.files.get(base).map(|x| x.0 != f).unwrap_or(true) {
                                r.files.insert(base.to_string(), (f, edits));
                                r.files_n += 1;
                            }
                        }
                        r.failed.remove(name);
                        if let Some(old) = r.samples.insert(name.clone(), ReadySample { key, built: b, root }) {
                            keep(&mut r, old);
                        }
                        changed = true;
                    }
                    Err(e) => self.fail(name, &key, &e),
                }
                // the mapping can use it now
                if changed {
                    let _ = self.notes.send(Note::Samples);
                    changed = false;
                }
            }
            self.step_done(k);
        }
        let mut r = self.ready.lock().unwrap();
        r.missing = missing;
        let all_ok = used.iter().all(|(n, root)| r.get(n, *root).is_some());
        if all_ok {
            r.complete = r.complete.max(version);
        }
        r.passed = r.passed.max(seq);
        r.last_pass_s = t0.elapsed().as_secs_f64();
        r.last_built = built;
        drop(r);
        let _ = self.notes.send(Note::Samples);
        Next::Idle
    }

    /// Sample `k` of the pass is finished, built or not.
    fn step_done(&self, k: usize) {
        let mut r = self.ready.lock().unwrap();
        r.done = k + 1;
        r.building.clear();
    }

    /// Put the kept sample with `key` back under `name` (the one there goes to the kept ones).
    /// -> whether there was one.
    fn take_kept(&mut self, song: &Song, name: &str, base: &str, key: &str) -> bool {
        let file = self.ed.cache_file(song, base).ok();
        // cache_file keeps the chain keys of `song` (at the song tempo) for the rest of the
        // request; a sample built next at another tempo must not take them, or it builds as at
        // the song tempo (a stretch edit after a tempo change)
        self.ed.new_request();
        let edits = song.samples.get(base).map(|d| d.edits.len()).unwrap_or(0);
        let mut r = self.ready.lock().unwrap();
        let back = if let Some(i) = r.kept.iter().position(|k| k.key == key) {
            r.kept.remove(i).unwrap()
        } else if let Some(i) = r.pre_kept.iter().position(|k| k.key == key) {
            // built ahead for a sound option
            r.pre_kept.remove(i).unwrap()
        } else {
            return false;
        };
        if let Some(old) = r.samples.insert(name.to_string(), back) {
            keep(&mut r, old);
        }
        r.failed.remove(name);
        if let Some(f) = file {
            if r.files.get(base).map(|x| x.0 != f).unwrap_or(true) {
                r.files.insert(base.to_string(), (f, edits));
                r.files_n += 1;
            }
        }
        true
    }

    fn fail(&mut self, name: &str, key: &str, why: &str) {
        let mut r = self.ready.lock().unwrap();
        let again = r.failed.get(name).map(|f| f.0 == key).unwrap_or(false);
        r.failed.insert(name.to_string(), (key.to_string(), why.to_string()));
        drop(r);
        if !again {
            let _ = self.notes.send(Note::Error(format!("sample {name}: {why}")));
        }
    }

    /// Render the whole song with the master to find its gain and ceiling.
    /// -> why when it finds none, so the player never waits for a level that won't come.
    fn find_master(&mut self, song: u64, version: u64, data: &Song) -> Result<(), String> {
        if data.info.bars < 1 {
            return Err("the song has no bars".into());
        }
        data.need_tempo().map_err(|e| e.to_string())?;
        let t0 = Instant::now();
        let req = RenderRequest { first: 1, last: data.info.bars, stems: false, master: true };
        let rendered = render_song(data, &mut self.ed, &self.render, &req);
        // the plugin problems of this render (made on this thread): they say why a render came
        // out silent, and taking them lets this thread forget the plugin devices it freed (the
        // live player reports the problems of its own devices)
        let plugin_notes = songrender::plugins::take_notes();
        match rendered {
            Ok(r) => match r.master_params {
                Some(p) => {
                    let _ = self.notes.send(Note::Master(MasterFound { song, version, gain_db: p.gain_db, ceiling_db: p.ceiling_db, seconds: t0.elapsed().as_secs_f64() }));
                    Ok(())
                }
                // silent: nothing to bring to a loudness, offline or live
                None if plugin_notes.is_empty() => {
                    let _ = self.notes.send(Note::Master(MasterFound { song, version, gain_db: 0.0, ceiling_db: super::player::CEILING_DB, seconds: t0.elapsed().as_secs_f64() }));
                    Ok(())
                }
                None => Err(format!("the render gave no master level ({})", plugin_notes.join("; "))),
            },
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Keep a replaced sample, so going back to its key needs no build.
fn keep(r: &mut Ready, old: ReadySample) {
    r.kept.retain(|k| k.key != old.key);
    r.kept.push_back(old);
    while r.kept.len() > KEPT {
        r.kept.pop_front();
    }
}

fn newer(a: Job, b: Job) -> Job {
    match (&a, &b) {
        (_, Job::Quit) | (Job::Quit, _) => Job::Quit,
        (Job::Open { song: sa, .. }, Job::Song { song: sb, .. }) if sa == sb => match b {
            // a newer version of the song that just opened: still an open
            Job::Song { song, version, seq, data } => Job::Open { song, version, seq, data },
            _ => unreachable!(),
        },
        _ => b,
    }
}
