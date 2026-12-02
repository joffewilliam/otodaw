//! The song commands, in this process (docs/model.md, docs/editor.md parts 4 and 8). Every song
//! change from the window (`edit`, undo, redo, BPM and key) and from the agent's MCP tools (`run`,
//! `changes`, `picks`) runs here through `music_model::commands::Session`, on one thread that
//! keeps the sessions and the audio side warm between calls.
//!
//! - One `Session` per song and who (`user`, `agent:claude`, ...), so an agent's open offer block
//!   never catches a hand edit. Each reads the song again when the file changed, so they all see
//!   one song, and the song lock keeps them one command at a time with `daw.py` runs outside.
//! - Two queues. The window's edits come first: they run between two lines of an agent's batch,
//!   the same as they did between two `daw.py` commands. An agent's batches run one after the
//!   other, in the order they came.
//! - The app uses the Rust sample builder, renderer and library. The Python bridge remains
//!   available for reference tests and legacy callers.

use crate::export::{Ctl, ExportRun};
use crate::settings::Settings;
use crossbeam_channel::{select, unbounded, Receiver, Sender};
use music_model::commands::{waiting_line, Batch, CmdError, Env, HostTools, OptionSong, Session};
use music_model::export::{ExportError, ExportReport, ExportSpec};
use music_model::py::PyVal;
use music_model::pybridge::{self, PyBridge};
use music_model::seams::{Backends, BuiltSample, Found, KeyRead, Library, RenderReport, Renderer, SampleBuilder, SeamError, SR};
use music_model::song::Song;
use indexmap::IndexMap;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The check that runs after an agent's batch that changed the sound of some bars (the MCP
/// server's: it renders those bars and lists their problems). Its lines end the batch's output.
pub type AfterBatch = Arc<dyn Fn(&mut Session, &BTreeSet<i64>) -> Vec<String> + Send + Sync>;

/// Who the window's own edits run as.
pub const USER: &str = music_model::commands::USER;

/// The audio side for the sessions, made on their thread (the seams are not `Send`).
pub struct Audio {
    pub backends: Backends,
    /// Start the audio side now, so the first audio command doesn't wait for it.
    pub warm: Box<dyn FnMut()>,
}

/// Makes the `Audio` on the sessions' thread.
pub type MakeAudio = Box<dyn FnOnce() -> Audio + Send>;

impl Audio {
    /// The Python bridge with the settings' Python, `MUSIC_SETTINGS` set to `settings_file`, and
    /// its stderr in `log`. With no Python there, `no_python`.
    pub fn python(settings: &Settings, settings_file: &Path, log: &Path) -> (MakeAudio, Option<String>) {
        let python = settings.python();
        if !python.exists() {
            let why = no_python_text(&python);
            let w = why.clone();
            return (Box::new(move || Audio::no_python(&w)), Some(why));
        }
        let music = settings.code.join("tools").join("music");
        let (file, log) = (settings_file.to_path_buf(), log.to_path_buf());
        let make = move || {
            let bridge = PyBridge::new(&music).with_python(&python).with_env("MUSIC_SETTINGS", &file).with_log(&log);
            let py = pybridge::Py(Rc::new(RefCell::new(bridge)));
            let w = py.clone();
            Audio {
                backends: pybridge::backends_on(py),
                warm: Box::new(move || {
                    if let Err(e) = w.0.borrow_mut().warm() {
                        eprintln!("song commands: {e:?}");
                    }
                }),
            }
        };
        (Box::new(make), None)
    }

    /// Construct the Rust sample builder, renderer and library on the session thread.
    pub fn rust(settings: &Settings) -> MakeAudio {
        music_model::seams::set_plugins(songrender::plugins::catalog);
        music_model::seams::set_word_bank(songrender::words::catalog);
        let repo = settings.code.clone();
        let tools = settings.tools.clone();
        Box::new(move || {
            let cfg = songrender::edits::EditConfig::with_tools(&repo, &tools);
            let editor = songrender::seam::editor::SharedEditor::new(songrender::edits::Editor::new(cfg));
            let renderer = songrender::seam::RustRenderer::new(&repo, Box::new(editor.clone()));
            let library = Box::new(IndexFile::open(music_library::Library::index_path(&tools)));
            Audio::of(Backends { samples: Box::new(editor), render: Box::new(renderer), library })
        })
    }

    /// No audio side: every audio command fails with `why`.
    pub fn no_python(why: &str) -> Audio {
        let n = || Box::new(NoSound(why.to_string()));
        Audio { backends: Backends { samples: n(), render: n(), library: n() }, warm: Box::new(|| {}) }
    }

    /// Any backends (tests use fakes).
    pub fn of(backends: Backends) -> Audio {
        Audio { backends, warm: Box::new(|| {}) }
    }
}

/// What the window and the commands say when there is no Python for sound.
pub fn no_python_text(python: &Path) -> String {
    format!("sound commands can't run: there is no Python at {} (setup.py installs it)", python.display())
}

/// The audio seams when there is no Python: each audio call fails with a plain message.
struct NoSound(String);

impl NoSound {
    fn no<T>(&self) -> SR<T> {
        Err(SeamError::User(self.0.clone()))
    }
}

impl SampleBuilder for NoSound {
    fn build(&mut self, _: &Song, _: &str) -> SR<BuiltSample> {
        self.no()
    }
    fn root_midi(&mut self, _: &Song, _: &str) -> SR<Option<f64>> {
        self.no()
    }
    fn chroma_key(&mut self, _: &Song, _: &str) -> SR<KeyRead> {
        self.no()
    }
    fn write_wav(&mut self, _: &Song, _: &str, _: &Path) -> SR<()> {
        self.no()
    }
    fn write_wav32(&mut self, _: &Song, _: &str, _: &Path) -> SR<()> {
        self.no()
    }
}

impl Renderer for NoSound {
    fn render(&mut self, _: &Song, _: i64, _: i64, _: &Path, _: bool, _: bool) -> SR<RenderReport> {
        self.no()
    }
    fn sounding(&mut self, _: &Song, _: i64, _: i64, _: f64) -> SR<IndexMap<String, Vec<bool>>> {
        self.no()
    }
    fn measure(&mut self, _: &Song, _: i64, _: i64) -> SR<Vec<String>> {
        self.no()
    }
}

impl Library for NoSound {
    fn parse_query(&mut self, _: &[String]) -> SR<IndexMap<String, PyVal>> {
        self.no()
    }
    fn search(&mut self, _: &IndexMap<String, PyVal>) -> SR<Found> {
        self.no()
    }
    fn table(&mut self, _: &[PyVal], _: bool) -> SR<String> {
        self.no()
    }
    // a sample path is checked against the library first: no library means no match
    fn get(&mut self, _: &str) -> SR<Option<PyVal>> {
        Ok(None)
    }
    fn ids(&mut self) -> SR<Vec<String>> {
        Ok(vec![])
    }
}

/// Retain index errors so library operations report the actual problem without blocking editing.
struct UnavailableLibrary(String);
impl Library for UnavailableLibrary {
    fn parse_query(&mut self, _: &[String]) -> SR<IndexMap<String, PyVal>> { Err(SeamError::User(self.0.clone())) }
    fn search(&mut self, _: &IndexMap<String, PyVal>) -> SR<Found> { Err(SeamError::User(self.0.clone())) }
    fn table(&mut self, _: &[PyVal], _: bool) -> SR<String> { Err(SeamError::User(self.0.clone())) }
    fn get(&mut self, _: &str) -> SR<Option<PyVal>> { Err(SeamError::User(self.0.clone())) }
    fn ids(&mut self) -> SR<Vec<String>> { Err(SeamError::User(self.0.clone())) }
}

/// The library of the index file, read again when the file changes (`library.py` does the same),
/// so `find` in an open song sees what a rescan added, and a first scan replaces "no index".
struct IndexFile {
    path: PathBuf,
    stamp: Option<(std::time::SystemTime, u64)>,
    library: Box<dyn Library>,
}

impl IndexFile {
    fn stamp_of(path: &Path) -> Option<(std::time::SystemTime, u64)> {
        let m = std::fs::metadata(path).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    fn read(path: &Path) -> Box<dyn Library> {
        match music_library::ModelLibrary::load(path) {
            Ok(library) => Box::new(library),
            Err(error) => Box::new(UnavailableLibrary(error)),
        }
    }

    fn open(path: PathBuf) -> IndexFile {
        let (stamp, library) = (Self::stamp_of(&path), Self::read(&path));
        IndexFile { path, stamp, library }
    }

    fn current(&mut self) -> &mut dyn Library {
        let stamp = Self::stamp_of(&self.path);
        if stamp != self.stamp {
            self.library = Self::read(&self.path);
            self.stamp = stamp;
        }
        self.library.as_mut()
    }
}

impl Library for IndexFile {
    fn parse_query(&mut self, args: &[String]) -> SR<IndexMap<String, PyVal>> { self.current().parse_query(args) }
    fn search(&mut self, q: &IndexMap<String, PyVal>) -> SR<Found> { self.current().search(q) }
    fn table(&mut self, rows: &[PyVal], show_tune: bool) -> SR<String> { self.current().table(rows, show_tune) }
    fn get(&mut self, id: &str) -> SR<Option<PyVal>> { self.current().get(id) }
    fn ids(&mut self) -> SR<Vec<String>> { self.current().ids() }
}

/// The model's settings for the app: read from the settings file as `daw.py` reads it, with the
/// folders the window uses, so the window, the agent and `daw.py` agree on where a song lives.
pub fn model_settings(settings: &Settings, settings_file: &Path) -> music_model::settings::Settings {
    let mut m = music_model::settings::load(Some(settings_file)).unwrap_or_else(|_| music_model::settings::Settings {
        tools: PathBuf::new(),
        projects: PathBuf::new(),
        sample_folders: vec![],
        instrument_folders: vec![],
        plugin_folders: vec![],
        song_folders: vec![],
        reports: PathBuf::new(),
        mcp_port: settings.mcp_port as i64,
        file: settings_file.exists().then(|| settings_file.to_path_buf()),
        code: PathBuf::new(),
    });
    m.tools = settings.tools.clone();
    m.projects = settings.projects.clone();
    m.song_folders = settings.song_folders.clone();
    m.reports = settings.reports.clone();
    m.code = settings.code.clone();
    m.instrument_folders = settings.instrument_folders.clone();
    m
}

// ------------------------------------------------------------------ runs

/// One batch: its output as it comes and how it ended. Shared by the thread that runs it and
/// whoever waits for it.
pub struct Run {
    state: Mutex<RunState>,
    stop: AtomicBool,
}

/// What a batch has done so far.
#[derive(Clone, Debug, Default)]
pub struct RunState {
    pub who: String,
    pub song: PathBuf,
    /// Lines in the batch, blank lines and comments included.
    pub lines: usize,
    /// The output so far (the whole output once it ended).
    pub out: Vec<String>,
    /// The line running now (number from 1, text).
    pub running: Option<(usize, String)>,
    pub done: usize,
    /// None while it runs; then whether every line worked.
    pub ok: Option<bool>,
    pub started: Option<Instant>,
    pub took: Option<Duration>,
    /// The output lines the caller has shown (`run` returned them, then `status` the rest).
    pub shown: usize,
    /// The caller stopped waiting: the batch goes on without it.
    pub background: bool,
}

impl Run {
    fn new(who: &str, song: &Path, lines: usize) -> Arc<Run> {
        Arc::new(Run {
            state: Mutex::new(RunState { who: who.into(), song: song.into(), lines, ..Default::default() }),
            stop: AtomicBool::new(false),
        })
    }

    pub fn state(&self) -> RunState {
        self.lock().clone()
    }

    /// Change the shared state (the caller marks what it showed, or that it stopped waiting).
    pub fn with<T>(&self, f: impl FnOnce(&mut RunState) -> T) -> T {
        f(&mut self.lock())
    }

    pub fn over(&self) -> bool {
        self.lock().ok.is_some()
    }

    /// Stop before the next line (the call was cancelled). The lines run so far stay.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, RunState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// What the window's `edit` returns: `{ ok, output }`. `output` is the batch's output, the
/// same lines `daw.py <song> -` prints (`1: ...` per command, then `ok: N commands`, or the
/// failing line, its error and usage, and the `stopped:` line).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Edit {
    pub ok: bool,
    pub output: Vec<String>,
}

impl Edit {
    /// An edit that could not run at all (no song open).
    pub fn refused(why: impl Into<String>) -> Edit {
        Edit { ok: false, output: vec![why.into()] }
    }

    /// The error to show: the first `error:` line without `error:`, or the last line.
    pub fn error_line(&self) -> String {
        crate::daw::error_line(&self.output)
    }
}

/// A batch handed to the sessions: its progress, and a signal when it ends.
pub struct Ticket {
    pub run: Arc<Run>,
    pub done: tokio::sync::oneshot::Receiver<()>,
}

impl Ticket {
    /// Wait for the end (not from inside an async task). -> (output, ok).
    pub fn wait(self) -> (Vec<String>, bool) {
        let _ = self.done.blocking_recv();
        let st = self.run.state();
        (st.out, st.ok.unwrap_or(false))
    }

    /// Wait for the end. -> (output, ok).
    pub async fn finish(self) -> (Vec<String>, bool) {
        let _ = self.done.await;
        let st = self.run.state();
        (st.out, st.ok.unwrap_or(false))
    }
}

enum Job {
    Batch { song: PathBuf, who: String, text: String, run: Arc<Run>, done: tokio::sync::oneshot::Sender<()> },
    /// One command, as `daw.py <song> <command>` runs it.
    One { song: PathBuf, who: String, toks: Vec<String>, reply: tokio::sync::oneshot::Sender<(Vec<String>, bool)> },
    /// A song opened: read it and start the audio side.
    Warm { song: PathBuf },
    /// The song file made `text` as one change (a restored version, versions.rs).
    Replace { song: PathBuf, who: String, text: String, what: Vec<String>, reply: tokio::sync::oneshot::Sender<Result<bool, String>> },
    /// The song with a sound option in it, made on a dry copy of the song as it is now
    /// (`options.rs`). Runs in the window's queue, between two lines of an agent batch.
    OptionSong { song: PathBuf, offer: String, n: i64, reply: tokio::sync::oneshot::Sender<Result<OptionSong, String>> },
    /// Export audio (`export.rs`): runs between two lines of an agent's batch, on the song as it
    /// is then.
    Export { song: PathBuf, spec: ExportSpec, run: Arc<ExportRun>, reply: tokio::sync::oneshot::Sender<Result<ExportReport, ExportError>> },
}

/// The sessions' thread and its two queues. Dropping it stops a running batch before its next
/// line and ends the thread.
pub struct Sessions {
    user: Option<Sender<Job>>,
    agent: Option<Sender<Job>>,
    /// The agent batch that went on after its `run` call returned (the newest one).
    background: Arc<Mutex<Option<Arc<Run>>>>,
    /// The tools that also answer as lines of a batch (`set_host_tools`).
    host_tools: Arc<Mutex<Option<HostTools>>>,
    /// The check after an agent's batch (`set_after_batch`).
    after_batch: Arc<Mutex<Option<AfterBatch>>>,
    no_sound: Option<String>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Sessions {
    /// Start the thread. `no_sound` is why audio commands can't run (shown in the window).
    pub fn start(settings: music_model::settings::Settings, audio: MakeAudio, no_sound: Option<String>) -> Result<Sessions, String> {
        let (utx, urx) = unbounded::<Job>();
        let (atx, arx) = unbounded::<Job>();
        let host_tools: Arc<Mutex<Option<HostTools>>> = Default::default();
        let tools = host_tools.clone();
        let after_batch: Arc<Mutex<Option<AfterBatch>>> = Default::default();
        let after = after_batch.clone();
        let thread = std::thread::Builder::new()
            .name("song-commands".into())
            .spawn(move || {
                let audio = audio();
                let mut w = Worker {
                    env: Rc::new(Env::new(settings)),
                    backends: Rc::new(RefCell::new(audio.backends)),
                    warm: audio.warm,
                    sessions: HashMap::new(),
                    busy: None,
                    host_tools: tools,
                    after_batch: after,
                    unchecked: HashMap::new(),
                };
                w.run(urx, arx);
            })
            .map_err(|e| format!("song commands: {e}"))?;
        Ok(Sessions { user: Some(utx), agent: Some(atx), background: Default::default(), host_tools, after_batch, no_sound, thread: Some(thread) })
    }

    /// The tools a batch line may name (the MCP server's `levels` and `guide`): every batch run
    /// from now on asks `tools` for a line that names one of the agent's tools.
    pub fn set_host_tools(&self, tools: HostTools) {
        *self.host_tools.lock().unwrap_or_else(|e| e.into_inner()) = Some(tools);
    }

    /// The check after every agent batch from now on that changes the sound of some bars.
    pub fn set_after_batch(&self, check: AfterBatch) {
        *self.after_batch.lock().unwrap_or_else(|e| e.into_inner()) = Some(check);
    }

    /// Why audio commands can't run, or None when they can.
    pub fn no_sound(&self) -> Option<&str> {
        self.no_sound.as_deref()
    }

    /// Read the song and start the audio side, so the first command is quick.
    pub fn warm(&self, song: &Path) {
        if let Some(tx) = &self.user {
            let _ = tx.send(Job::Warm { song: song.to_path_buf() });
        }
    }

    /// Run `text` (command lines) as one batch on `song` as `who`. The window's batches
    /// (`who` = `user`) run before the next line of any agent batch.
    pub fn batch(&self, song: &Path, who: &str, text: &str) -> Ticket {
        let n = music_model::py::splitlines(text).len();
        let run = Run::new(who, song, n);
        let (tx, rx) = tokio::sync::oneshot::channel();
        let job = Job::Batch { song: song.to_path_buf(), who: who.to_string(), text: text.to_string(), run: run.clone(), done: tx };
        let q = if who == USER { &self.user } else { &self.agent };
        if let Some(Err(e)) = q.as_ref().map(|q| q.send(job)) {
            // the thread has ended (it only ends when this is dropped): say so as the output
            let Job::Batch { run, done, .. } = e.into_inner() else { unreachable!() };
            run.with(|s| {
                s.out = vec!["the song commands stopped; restart the editor".into()];
                s.ok = Some(false);
            });
            let _ = done.send(());
        }
        Ticket { run, done: rx }
    }

    /// One command, the way `daw.py <song> <command>` runs it: its lines and, for an agent,
    /// what waits for it. -> (lines, ok); a failed command reads `error: ...`.
    pub async fn one(&self, song: &Path, who: &str, toks: &[String]) -> (Vec<String>, bool) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let job = Job::One { song: song.to_path_buf(), who: who.to_string(), toks: toks.to_vec(), reply: tx };
        let q = if who == USER { &self.user } else { &self.agent };
        if q.as_ref().map(|q| q.send(job).is_err()).unwrap_or(true) {
            return (vec!["error: the song commands stopped; restart the editor".into()], false);
        }
        rx.await.unwrap_or_else(|_| (vec!["error: the song commands stopped".into()], false))
    }

    /// The window's `edit`: `lines` as one batch on `song` as the user. Hand edits run before
    /// the next line of an agent's batch.
    pub async fn edit(&self, song: &Path, lines: &[String]) -> Edit {
        let (output, ok) = self.batch(song, USER, &lines.join("\n")).finish().await;
        Edit { ok, output }
    }

    /// Make the song `text` as one change by the user, with an undo step (`Session::replace_text`).
    /// Runs in the window's queue, between two lines of an agent batch. -> whether it changed.
    pub async fn replace(&self, song: &Path, text: &str, what: &[String]) -> Result<bool, String> {
        self.replace_as(song, USER, text, what).await
    }

    /// `replace` by `who` (`agent:claude`): commands.log and the changes log name them.
    pub async fn replace_as(&self, song: &Path, who: &str, text: &str, what: &[String]) -> Result<bool, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let job = Job::Replace { song: song.to_path_buf(), who: who.to_string(), text: text.to_string(), what: what.to_vec(), reply: tx };
        if self.user.as_ref().map(|q| q.send(job).is_err()).unwrap_or(true) {
            return Err("the song commands stopped; restart the editor".into());
        }
        rx.await.unwrap_or_else(|_| Err("the song commands stopped".into()))
    }

    /// Export audio of `song` as `spec` says, on the commands' thread: it waits for the batch
    /// line running and for the window's edits before it, and the song doesn't change while it
    /// runs. `run` carries the progress and the cancel. `spec.name` is filled in from the song.
    pub async fn export(&self, song: &Path, spec: ExportSpec, run: Arc<ExportRun>) -> Result<ExportReport, ExportError> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        let stopped = || ExportError::Failed("The song commands stopped. Restart the editor.".into());
        let job = Job::Export { song: song.to_path_buf(), spec, run, reply };
        if self.user.as_ref().map(|q| q.send(job).is_err()).unwrap_or(true) {
            return Err(stopped());
        }
        rx.await.unwrap_or_else(|_| Err(stopped()))
    }

    /// Sound options (docs/editor.md part 6): the song as option `n` of the open offer `offer`
    /// makes it, without changing the song file. Runs in the window's queue, so it sees the song
    /// between two lines of an agent batch.
    pub async fn option_song(&self, song: &Path, offer: &str, n: i64) -> Result<OptionSong, String> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        let job = Job::OptionSong { song: song.to_path_buf(), offer: offer.to_string(), n, reply };
        if self.user.as_ref().map(|q| q.send(job).is_err()).unwrap_or(true) {
            return Err("the song commands stopped; restart the editor".into());
        }
        rx.await.unwrap_or_else(|_| Err("the song commands stopped".into()))
    }

    /// The agent batch that went on in the background, while it runs and after it ended.
    pub fn background(&self) -> Option<Arc<Run>> {
        self.background.lock().unwrap().clone()
    }

    /// The caller stopped waiting for `run`: it goes on in the background.
    pub fn set_background(&self, run: &Arc<Run>) {
        run.with(|s| s.background = true);
        *self.background.lock().unwrap() = Some(run.clone());
    }

    /// Forget a background batch whose end has been shown (another one may have taken its place).
    pub fn clear_background(&self, run: &Arc<Run>) {
        let mut b = self.background.lock().unwrap();
        if b.as_ref().is_some_and(|x| Arc::ptr_eq(x, run)) {
            *b = None;
        }
    }
}

impl Drop for Sessions {
    fn drop(&mut self) {
        if let Some(r) = self.background() {
            r.stop();
        }
        self.user = None;
        self.agent = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The batch an agent is running, one line at a time.
struct Current {
    key: (PathBuf, String),
    batch: Batch,
    run: Arc<Run>,
    done: tokio::sync::oneshot::Sender<()>,
    /// An agent's batch: the song as it was before it, for the check after it.
    before: Option<Song>,
}

/// The sessions' thread.
struct Worker {
    env: Rc<Env>,
    backends: Rc<RefCell<Backends>>,
    warm: Box<dyn FnMut()>,
    sessions: HashMap<(PathBuf, String), Session>,
    /// The session of the agent batch running now (kept when another song opens).
    busy: Option<(PathBuf, String)>,
    host_tools: Arc<Mutex<Option<HostTools>>>,
    after_batch: Arc<Mutex<Option<AfterBatch>>>,
    /// Bars an agent's batch changed that no check has measured yet: a batch that stopped at a
    /// failing line hands them to the next one.
    unchecked: HashMap<(PathBuf, String), BTreeSet<i64>>,
}

impl Worker {
    fn run(&mut self, user: Receiver<Job>, agent: Receiver<Job>) {
        let mut current: Option<Current> = None;
        let (mut user_open, mut agent_open) = (true, true);
        loop {
            self.busy = current.as_ref().map(|c| c.key.clone());
            // the window's edits first, between two lines of an agent batch
            while user_open {
                match user.try_recv() {
                    Ok(j) => self.whole_caught(j),
                    Err(crossbeam_channel::TryRecvError::Disconnected) => user_open = false,
                    Err(crossbeam_channel::TryRecvError::Empty) => break,
                }
            }
            if let Some(mut c) = current.take() {
                if !user_open {
                    // the Sessions were dropped: the editor is closing
                    c.batch.stop("the editor closed");
                }
                if c.run.stop.load(Ordering::SeqCst) {
                    c.batch.stop("the run was stopped");
                }
                match caught(|| self.step(&mut c)) {
                    Ok(true) => current = Some(c),
                    Ok(false) => self.end(c, None),
                    Err(e) => {
                        c.batch.stop(&format!("internal error: {e}"));
                        self.end(c, None);
                    }
                }
                continue;
            }
            if !user_open && !agent_open {
                return;
            }
            let never = crossbeam_channel::never();
            let (u, a) = (if user_open { &user } else { &never }, if agent_open { &agent } else { &never });
            select! {
                recv(u) -> j => match j {
                    Ok(j) => self.whole_caught(j),
                    Err(_) => user_open = false,
                },
                recv(a) -> j => match j {
                    Ok(Job::Batch { song, who, text, run, done }) => current = self.begin(song, who, &text, run, done),
                    Ok(j) => self.whole_caught(j),
                    Err(_) => agent_open = false,
                },
            }
        }
    }

    /// The session for a song and who, made on first use.
    fn session(&mut self, key: &(PathBuf, String)) -> Result<&mut Session, String> {
        if !self.sessions.contains_key(key) {
            let s = Session::new(&key.0, Some(&key.1), self.env.clone(), self.backends.clone())?;
            self.sessions.insert(key.clone(), s);
        }
        let tools = self.host_tools.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let s = self.sessions.get_mut(key).unwrap();
        s.host_tools = tools;
        Ok(s)
    }

    /// `whole`, where a panic ends only the job: whoever waits for it hears that it failed.
    fn whole_caught(&mut self, j: Job) {
        if let Err(e) = caught(|| self.whole(j)) {
            eprintln!("song commands: a job failed: internal error: {e}");
        }
    }

    /// A job run start to end.
    fn whole(&mut self, j: Job) {
        match j {
            Job::Batch { song, who, text, run, done } => {
                // the window's edits run start to end, so a gesture is one undo step; an agent's
                // batch keeps one step per command (a hand edit may land between its lines)
                let key = (song.clone(), who.clone());
                // undo and redo are no gesture: `redo 3` puts three steps back into the history,
                // and joining them would lose two
                let moves = text.lines().any(|l| matches!(l.split_whitespace().next(), Some("undo" | "redo")));
                let gesture = who == USER && !moves;
                if let Some(mut c) = self.begin(song, who, &text, run, done) {
                    let mark = if gesture { self.sessions.get(&key).map(|s| s.history_mark()) } else { None };
                    while self.step(&mut c) {}
                    self.end(c, mark);
                }
            }
            Job::One { song, who, toks, reply } => {
                let key = (song, who);
                let r = match self.session(&key) {
                    Err(e) => (vec![format!("error: {e}")], false),
                    Ok(s) => {
                        s.new_run();
                        let (mut out, ok) = match s.run(&toks) {
                            Ok(lines) => (lines, true),
                            Err(e) => (vec![format!("error: {e}")], false),
                        };
                        out.extend(waiting_line(s));
                        (out, ok)
                    }
                };
                let _ = reply.send(r);
            }
            Job::Replace { song, who, text, what, reply } => {
                let r = self.session(&(song, who)).and_then(|s| s.replace_text(&text, &what));
                let _ = reply.send(r);
            }
            Job::Export { song, spec, run, reply } => {
                let _ = reply.send(self.export(&song, spec, &run));
            }
            Job::OptionSong { song, offer, n, reply } => {
                let r = self.session(&(song, USER.to_string())).and_then(|s| s.option_song(&offer, n));
                let _ = reply.send(r);
            }
            Job::Warm { song } => {
                // sessions of other songs go; a batch still running keeps its own
                let busy = self.busy.clone();
                self.sessions.retain(|k, _| k.0 == song || Some(k) == busy.as_ref());
                let _ = self.session(&(song, USER.to_string()));
                (self.warm)();
            }
        }
    }

    /// An export, start to end: the song is read again if its file changed, then rendered once.
    fn export(&mut self, song: &Path, mut spec: ExportSpec, run: &ExportRun) -> Result<ExportReport, ExportError> {
        let failed = |e: CmdError| ExportError::Failed(match e {
            CmdError::Bad(m) | CmdError::Internal(m) => m,
        });
        if run.cancelled() {
            return Err(ExportError::Cancelled);
        }
        let s = self.session(&(song.to_path_buf(), USER.to_string())).map_err(ExportError::Failed)?;
        s.refresh().map_err(failed)?;
        spec.name = s.name.clone();
        let (backends, plugins) = (s.backends.clone(), s.plugins.clone());
        spec.options.resolve(spec.format).map_err(ExportError::Failed)?;
        if spec.format == music_model::export::Format::Midi {
            return write_midi(s.need().map_err(failed)?, &spec);
        }
        // a loop renders only what its bars play: the tail after them is what the next pass hears
        let cut = match spec.loop_tail_s {
            Some(_) => Some(music_model::commands::loop_song(s, spec.first, spec.last).map_err(failed)?),
            None => None,
        };
        let song = match &cut {
            Some(c) => c,
            None => s.need().map_err(failed)?,
        };
        // notes from an earlier render are not this export's
        let _ = plugins.borrow_mut().render_notes();
        let mut report = backends.borrow_mut().render.export(song, &spec, &mut Ctl(run))?;
        if !song.plugins.is_empty() {
            report.notes = plugins.borrow_mut().render_notes();
            if let (false, Some(f)) = (report.notes.is_empty(), report.files.last()) {
                // the notes belong in the report file too
                let text = format!("
plugins:
{}
", report.notes.join("
"));
                let _ = std::fs::OpenOptions::new().append(true).open(f).and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()));
            }
        }
        Ok(report)
    }

    fn begin(&mut self, song: PathBuf, who: String, text: &str, run: Arc<Run>, done: tokio::sync::oneshot::Sender<()>) -> Option<Current> {
        let key = (song, who);
        run.with(|s| s.started = Some(Instant::now()));
        if let Err(e) = self.session(&key).map(Session::new_run) {
            run.with(|s| {
                s.out = vec![format!("error: {e}")];
                s.ok = Some(false);
                s.took = s.started.map(|t| t.elapsed());
            });
            let _ = done.send(());
            return None;
        }
        // an agent's batch, when there is a check after it: the song before it, read again if the
        // file changed. Read before the batch shows its first line as running, so a stop then
        // lands on that line, not on this read.
        let checked = self.after_batch.lock().unwrap_or_else(|e| e.into_inner()).is_some();
        let before = if key.1 != USER && checked {
            self.sessions.get_mut(&key).and_then(|s| s.refresh().ok().and_then(|_| s.song.clone()))
        } else {
            None
        };
        let batch = Batch::new(text);
        let next = batch.upcoming().map(|(i, l)| (i, l.to_string()));
        run.with(|s| s.running = next);
        Some(Current { key, batch, run, done, before })
    }

    /// Run the batch's next line and show its output. False when the batch is over.
    fn step(&mut self, c: &mut Current) -> bool {
        let more = match self.sessions.get_mut(&c.key) {
            Some(s) => c.batch.step(s),
            None => false,
        };
        let next = c.batch.upcoming().map(|(i, l)| (i, l.to_string()));
        let (out, done) = (c.batch.out().to_vec(), c.batch.done());
        c.run.with(|s| {
            s.out = out;
            s.done = done;
            s.running = next;
        });
        more
    }

    /// The check after an agent's batch: the bars whose sound it changed, with those a batch
    /// that failed left unchecked. A batch that failed keeps its bars for the next; one that
    /// ended the turn (`done` went through) is not checked.
    fn check_after(&mut self, key: &(PathBuf, String), before: &Song, out: &[String], ok: bool) -> Vec<String> {
        let Some(check) = self.after_batch.lock().unwrap_or_else(|e| e.into_inner()).clone() else { return vec![] };
        let Some(s) = self.sessions.get_mut(key) else { return vec![] };
        let changed = match &s.song {
            Some(after) => music_model::batch_bars::changed_bars(before, after),
            None => BTreeSet::new(),
        };
        let last = s.song.as_ref().map(|x| x.info.bars).unwrap_or(0);
        let mut bars = self.unchecked.remove(key).unwrap_or_default();
        bars.extend(changed);
        bars.retain(|b| *b >= 1 && *b <= last);
        if bars.is_empty() {
            return vec![];
        }
        let turn_ended = out.iter().any(|l| l.split_once(": ").is_some_and(|(n, rest)| n.chars().all(|c| c.is_ascii_digit()) && rest.starts_with("turn done:")));
        if turn_ended {
            return vec![];
        }
        if !ok {
            self.unchecked.insert(key.clone(), bars);
            return vec![];
        }
        let Some(s) = self.sessions.get_mut(key) else { return vec![] };
        check(s, &bars)
    }

    /// `gesture`: the history mark from before the batch, when the batch is one undo step. The
    /// steps are joined before the caller is told the batch ended, so a read of the undo history
    /// right after never sees the unjoined steps.
    fn end(&mut self, c: Current, gesture: Option<u64>) {
        let Current { key, batch, run, done, before } = c;
        let (mut out, ok) = match self.sessions.get_mut(&key) {
            Some(s) => batch.finish(s),
            None => (batch.out().to_vec(), false),
        };
        if let Some(before) = before {
            match caught(|| self.check_after(&key, &before, &out, ok)) {
                Ok(lines) => out.extend(lines),
                Err(e) => out.push(format!("the check after the batch failed: internal error: {e}")),
            }
        }
        if let (Some(mark), Some(s)) = (gesture, self.sessions.get(&key)) {
            let _ = s.merge_history_since(mark);
        }
        run.with(|s| {
            s.out = out;
            s.ok = Some(ok);
            s.running = None;
            s.took = s.started.map(|t| t.elapsed());
        });
        let _ = done.send(());
    }
}

/// Run `f`, a panic coming back as its message. Every song command runs on the sessions' thread,
/// so a panic must not end it: the editor would take no command until it restarts.
fn caught<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|p| music_model::commands::panic_text(p.as_ref()))
}

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod export_tests;

/// The MIDI export: bars `spec.first..=spec.last` as `<name>.mid` in `spec.dir`.
fn write_midi(song: &Song, spec: &ExportSpec) -> Result<ExportReport, ExportError> {
    let t0 = Instant::now();
    let m = music_model::midifile::export(song, spec.first, spec.last).map_err(ExportError::Failed)?;
    std::fs::create_dir_all(&spec.dir).map_err(|e| ExportError::Failed(format!("The folder can't be made: {e}")))?;
    let file = spec.dir.join(format!("{}.mid", spec.name));
    std::fs::write(&file, &m.bytes).map_err(|e| ExportError::Failed(format!("The file can't be written: {e}")))?;
    Ok(ExportReport {
        folder: spec.dir.clone(),
        files: vec![file],
        first: spec.first,
        last: spec.last,
        took_s: t0.elapsed().as_secs_f64(),
        lines: vec![format!("{} notes on {} tracks", m.notes, m.tracks)],
        ..ExportReport::default()
    })
}
