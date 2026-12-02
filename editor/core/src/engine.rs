//! The editor's control thread: opens a song, watches the song file and its logs, and keeps the
//! player on the newest version of the song.
//!
//! Two players (`playback` in the settings):
//!
//! - `rust` (the default): the Rust engine plays the song live (`playback::Player`). Each new
//!   version is mapped onto the engine's graph and plays from the next bar line.
//! - `python` (kept for one release): the render worker renders the song's top-level outputs to
//!   files and the mixer (`mixer.rs`) plays them, switching to new files at the next bar line.
//!   Volume, pan and mute of a top-level output change in the mixer at once.
//!
//! The player runs wherever the sound goes: the device callback in the app, or a paced thread
//! writing a buffer in the offline check. `Engine::start` returns it as a `MixerPort`.

use crate::changelog::{split, ChangeLog, Marks};
use crate::live::{chain, diff, lock_owner, parse_change_row, parse_log_line, pid_alive, read_history, ChangeRow, Debounce, ReadLock, SongDoc, Tail};
use crate::master;
use crate::peaks::{PeakStore, SampleFile};
use crate::mixer::{live_gain, BarGrid, FileSet, Garbage, Gains, Mixer, Msg, Output, Shared};
use crate::playback::{Player, Port};
use crate::settings::{Playback, Settings};
use crate::song::Song;
use crate::wav::WavFile;
use crossbeam_channel::{bounded, select, unbounded, Receiver, Sender};
/// An event for a playing device (a note, pitch bend, controller), as the live engine takes it.
pub use ::engine::device::Event as DeviceEvent;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

pub const SR: u32 = 48000;
const CEILING_DBTP: f32 = -1.0;

/// The player's audio side, for the thread that makes the sound: the live engine's port, or the
/// file mixer and its message queue.
pub struct MixerPort {
    pub mixer: Mixer,
    rx: Receiver<Msg>,
    pub live: Option<Port>,
}

impl MixerPort {
    /// Take waiting messages, then fill `out` (interleaved stereo at 48 kHz).
    pub fn process(&mut self, out: &mut [f32]) {
        if let Some(p) = self.live.as_mut() {
            return p.process(out);
        }
        while let Ok(m) = self.rx.try_recv() {
            self.mixer.handle(m);
        }
        self.mixer.process(out);
    }

    /// The device's time from this callback to the speakers and its buffer in 48 kHz frames,
    /// for the recording latency (the live engine only).
    pub fn note_output(&self, callback_to_playback: Option<Duration>, frames: usize) {
        if let Some(p) = self.live.as_ref() {
            p.note_output(callback_to_playback, frames);
        }
    }
}

/// What the UI shows besides the song: state of the song and the renders.
#[derive(Clone, Debug, Default, Serialize)]
pub struct View {
    pub song_name: String,
    pub song_path: String,
    pub song_version: u64,
    /// Version of the files the player has (0: none yet).
    pub ready_version: u64,
    pub rendering: bool,
    /// The live engine: samples built of the song's total, and the one building now.
    pub samples_done: usize,
    pub samples_total: usize,
    pub building: String,
    /// Samples whose source file is missing.
    pub missing: Vec<String>,
    pub error: String,
    pub master_db: Option<f32>,
    pub target_lufs: f64,
    pub last_render_s: f64,
    /// Seconds from engine start, and what happened (for timing checks).
    pub events: Vec<(f64, String)>,
}

enum Cmd {
    Open(PathBuf),
    Close,
    Quit,
}

pub struct Engine {
    cmd: Sender<Cmd>,
    pub player: Sender<Msg>,
    pub shared: Arc<Shared>,
    pub view: Arc<Mutex<View>>,
    pub song: Arc<Mutex<Option<Song>>>,
    /// The last few sets handed to the mixer, oldest first.
    pub loaded: Arc<Mutex<Vec<Arc<FileSet>>>>,
    /// The change log and the marks on the timeline.
    pub live: Arc<Mutex<Live>>,
    /// Waveform peaks of the song's samples (peaks.rs).
    pub peaks: Arc<PeakStore>,
    /// What the mixer view changes for listening only (not in the song file).
    pub listen: Arc<Mutex<Listen>>,
    /// The live engine (playback = "rust"); None: the render worker and the file mixer play.
    pub player_live: Option<Arc<Player>>,
    /// The song asked for by `open` that the control thread hasn't opened yet. A caller that acts
    /// on the open song waits for it, or it would act on the song before.
    pub opening: Arc<Mutex<Option<PathBuf>>>,
    no_sound: Option<String>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// The change log with the song it was last matched to, for the UI.
pub struct Live {
    pub log: ChangeLog,
    pub doc: SongDoc,
    pub song_version: u64,
}

impl Engine {
    /// Start the worker and the control thread. out_dir: where the worker writes output files
    /// (None: its default, reports/daw/<song>/outputs).
    pub fn start(settings: Settings, out_dir: Option<PathBuf>) -> Result<(Engine, MixerPort), String> {
        music_model::seams::set_plugins(songrender::plugins::catalog);
        music_model::seams::set_word_bank(songrender::words::catalog);
        let (ptx, prx) = bounded::<Msg>(256);
        let (gtx, grx) = bounded::<Garbage>(256);
        let mixer = Mixer::new(SR, CEILING_DBTP, BarGrid::new(120.0, 1, SR), Some(gtx));
        let (player, live_port) = match settings.playback {
            Playback::Rust => {
                let ms = crate::session::model_settings(&settings, &crate::settings::settings_file());
                let threads = std::thread::available_parallelism().map(|t| t.get()).unwrap_or(4).saturating_sub(2).clamp(1, 4);
                let cache = settings.reports.join("editor").join("live");
                let (p, port) = Player::start(&settings.code, &ms.tools, &cache, threads)?;
                (Some(Arc::new(p)), Some(port))
            }
            Playback::Python => (None, None),
        };
        let shared = match &player {
            Some(p) => p.ui.clone(),
            None => mixer.shared.clone(),
        };
        let (ctx, crx) = bounded::<Cmd>(16);
        let view = Arc::new(Mutex::new(View::default()));
        let song = Arc::new(Mutex::new(None));
        let loaded = Arc::new(Mutex::new(Vec::new()));
        let live = Arc::new(Mutex::new(Live { log: ChangeLog::new(), doc: SongDoc::default(), song_version: 0 }));
        let (wtx, wrx) = unbounded::<PathBuf>();
        let peaks = Arc::new(PeakStore::new(crate::peaks::default_cache_dir()));
        let listen = Arc::new(Mutex::new(Listen::default()));
        let log = settings.reports.join("editor").join("worker.log");
        // no Python: no render worker; the song, the change log and the song commands still work.
        // The live engine needs no Python.
        let no_sound = (player.is_none() && !settings.python().exists()).then(|| crate::session::no_python_text(&settings.python()));
        let worker = match (no_sound.is_none(), player.is_none()) {
            (true, true) => Some(crate::worker::Worker::start(&settings.python(), &settings.worker_script(), &settings.code, out_dir.as_deref(), &log)?),
            _ => None,
        };
        let no_sound_c = no_sound.clone();
        let opening = Arc::new(Mutex::new(None));
        let mut ctl = Control {
            opening: opening.clone(),
            settings,
            out_dir,
            worker,
            player: ptx.clone(),
            shared: shared.clone(),
            view: view.clone(),
            song: song.clone(),
            garbage: grx,
            t0: Instant::now(),
            path: None,
            stamps: [None, None, None],
            version: 0,
            text: None,
            doc: None,
            live: live.clone(),
            peaks: peaks.clone(),
            listen: listen.clone(),
            watcher: None,
            wake_tx: wtx,
            wake: wrx,
            debounce: Debounce::default(),
            log_debounce: Debounce::default(),
            held: vec![],
            writer: None,
            busy_since: None,
            retry_at: None,
            last_look: Instant::now(),
            log_tail: Tail::default(),
            changes_tail: Tail::default(),
            switched_to: 0,
            asked: 0,
            sets: VecDeque::new(),
            next_set: 1,
            master_db: None,
            open_waiting: false,
            loaded: loaded.clone(),
            play: player.clone(),
            files_seen: 0,
            play_open: false,
        };
        let thread = std::thread::Builder::new()
            .name("editor-control".into())
            .spawn(move || ctl.run(crx))
            .map_err(|e| e.to_string())?;
        Ok((Engine { cmd: ctx, player: ptx, shared, view, song, loaded, live, peaks, listen, player_live: player, opening, no_sound: no_sound_c, thread: Some(thread) }, MixerPort { mixer, rx: prx, live: live_port }))
    }

    /// Why the song can't play (no Python for the render worker), or None.
    pub fn no_sound(&self) -> Option<&str> {
        self.no_sound.as_deref()
    }

    pub fn open(&self, path: &Path) {
        *self.opening.lock().unwrap() = Some(path.to_path_buf());
        let _ = self.cmd.send(Cmd::Open(path.to_path_buf()));
    }

    /// Stop playing and let go of the song (Close project). Waits until the song is closed, so
    /// its folder can be renamed afterwards.
    pub fn close(&self) {
        let _ = self.cmd.send(Cmd::Close);
        for _ in 0..200 {
            if self.view.lock().unwrap().song_path.is_empty() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// A transport message. The live engine takes play, stop, toggle, seek and loop.
    pub fn send(&self, m: Msg) {
        if let Some(p) = &self.player_live {
            match m {
                Msg::Play => p.play(),
                Msg::Stop => p.stop(),
                Msg::Toggle => p.toggle(),
                Msg::Seek(f) => p.seek(f),
                Msg::Loop(a, b) => p.set_loop(a, b),
                _ => {}
            }
            return;
        }
        let _ = self.player.send(m);
    }

    /// Sound options (docs/editor.md part 6): play `song` (the open song with an option in it)
    /// in place of the song, looping bars first..=last. It starts once its samples are built and
    /// switches at a bar line, so moving between options has no gap.
    pub fn audition(&self, song: music_model::song::Song, first: i64, last: i64) -> Result<(), String> {
        let Some(p) = &self.player_live else {
            return Err("Sound options play with the live engine only.".into());
        };
        if song.need_tempo().is_err() {
            return Err("Set the BPM first.".into());
        }
        let sr = SR as f64;
        let a = (song.bar_time(first as f64) * sr).round() as i64;
        let b = (song.bar_time((last + 1) as f64) * sr).round() as i64;
        p.audition(song, a, b);
        Ok(())
    }

    /// Build the options of the open offers in the background (see `Player::prebuild`). The
    /// live engine only; the other engine has nothing to build ahead.
    pub fn prebuild(&self, want: Vec<crate::playback::samples::PreOffer>) {
        if let Some(p) = &self.player_live {
            p.prebuild(want);
        }
    }

    pub fn prebuild_states(&self) -> Vec<(String, i64, crate::playback::samples::PreState)> {
        self.player_live.as_ref().map(|p| p.prebuild_states()).unwrap_or_default()
    }

    /// Stop the sound option and go back to the song as it is.
    pub fn audition_stop(&self) {
        if let Some(p) = &self.player_live {
            p.audition_stop();
        }
    }

    /// None (the song plays), "waiting" (the option's samples build) or "playing".
    pub fn audition_state(&self) -> Option<&'static str> {
        self.player_live.as_ref().and_then(|p| p.audition_state())
    }

    /// Play or let go of a key on a track's instrument (the piano roll's keyboard). False when
    /// the track has no instrument playing in the live engine.
    pub fn play_key(&self, track: &str, key: u8, velocity: f32, on: bool) -> bool {
        self.player_live.as_ref().map(|p| p.play_key(track, key, velocity, on)).unwrap_or(false)
    }

    /// Play a pitch bend, controller or pressure event on a track's instrument (the synth
    /// window's bend and mod wheels). False when the track has no instrument playing in the live
    /// engine.
    pub fn play_control(&self, track: &str, event: DeviceEvent) -> bool {
        self.player_live.as_ref().map(|p| p.play_control(track, event)).unwrap_or(false)
    }

    /// Set a value of the track's built-in instrument in the live engine at once, without the
    /// song (a knob being dragged); the song's value comes back when the song changes. False
    /// when the track has no built-in instrument playing in the live engine.
    pub fn preview_param(&self, track: &str, id: u32, value: f64) -> bool {
        self.player_live.as_ref().map(|p| p.preview_param(track, id, value)).unwrap_or(false)
    }

    /// "rust" when the live engine plays the song, "python" when the render worker's files do.
    pub fn playback(&self) -> &'static str {
        if self.player_live.is_some() {
            "rust"
        } else {
            "python"
        }
    }

    pub fn view(&self) -> View {
        self.view.lock().unwrap().clone()
    }

    /// Solo these outputs (empty: no solo). The sets the player has get their new gains at once.
    /// Names that are not outputs of the set (a track inside a group) solo nothing.
    pub fn set_solo(&self, names: Vec<String>) {
        if let Some(p) = &self.player_live {
            return p.set_solo(names);
        }
        self.listen.lock().unwrap().solo = names;
        self.regain();
    }

    /// Hear a fader or pan move before it is in the song: these values replace the song's for the
    /// outputs named, until `clear_preview`. `(name, volume_db, pan)`.
    pub fn set_preview(&self, name: &str, volume_db: Option<f64>, pan: Option<f64>) {
        if let Some(p) = &self.player_live {
            return p.set_preview(name, volume_db, pan);
        }
        self.listen.lock().unwrap().over.insert(name.to_string(), (volume_db, pan));
        self.regain();
    }

    pub fn clear_preview(&self) {
        if let Some(p) = &self.player_live {
            return p.clear_preview();
        }
        self.listen.lock().unwrap().over.clear();
        self.regain();
    }

    fn regain(&self) {
        let Some(song) = self.song.lock().unwrap().clone() else { return };
        let listen = self.listen.lock().unwrap().clone();
        for s in self.loaded.lock().unwrap().iter() {
            self.send(Msg::Gains { set: s.id, gains: gains_for(s, &song, &listen) });
        }
    }

    /// Output levels since the last call: the peak of each output of the playing set after its
    /// fader, the master's peak after the limiter, and the master's momentary loudness (null when
    /// silent). `outputs` holds only the outputs the player mixes: groups, returns and tracks
    /// outside a group.
    pub fn levels(&self) -> Value {
        if let Some(p) = &self.player_live {
            return p.levels();
        }
        let m = self.shared.meters.take();
        let outs = self.loaded.lock().unwrap().iter().find(|s| s.id == m.set).map(|s| {
            s.outputs
                .iter()
                .zip(m.outs.iter())
                .map(|(o, p)| (o.name.clone(), json!(p)))
                .collect::<serde_json::Map<String, Value>>()
        });
        json!({ "set": m.set, "outputs": outs.unwrap_or_default(), "master": m.master, "lufs": m.lufs })
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.cmd.send(Cmd::Quit);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

struct Control {
    /// Engine::opening: cleared once the song it names is opened or failed to open.
    opening: Arc<Mutex<Option<PathBuf>>>,
    settings: Settings,
    out_dir: Option<PathBuf>,
    /// The render worker; None when there is no Python (no sound).
    worker: Option<crate::worker::Worker>,
    player: Sender<Msg>,
    shared: Arc<Shared>,
    view: Arc<Mutex<View>>,
    song: Arc<Mutex<Option<Song>>>,
    garbage: Receiver<Garbage>,
    t0: Instant,
    path: Option<PathBuf>,
    /// Size and time of the song file, commands.log and changes.jsonl as last read.
    stamps: [Option<(SystemTime, u64)>; 3],
    /// Version of the song file as last read, and the newest version a render was asked for.
    version: u64,
    /// The song file as last read.
    text: Option<String>,
    doc: Option<SongDoc>,
    live: Arc<Mutex<Live>>,
    peaks: Arc<PeakStore>,
    watcher: Option<notify::RecommendedWatcher>,
    wake_tx: Sender<PathBuf>,
    /// Files that changed, from the watcher.
    wake: Receiver<PathBuf>,
    debounce: Debounce,
    /// The log lines follow on their own, without waiting for a batch to end.
    log_debounce: Debounce,
    /// Changes-log rows shown before the song update that holds them.
    held: Vec<ChangeRow>,
    /// The process that held the song lock last (a daw.py run).
    writer: Option<u32>,
    busy_since: Option<Instant>,
    retry_at: Option<Instant>,
    last_look: Instant,
    log_tail: Tail,
    changes_tail: Tail,
    /// Song version of the audio the player plays.
    switched_to: u64,
    asked: u64,
    /// The last few sets handed to the mixer (it may still play or switch to them).
    sets: VecDeque<Arc<FileSet>>,
    next_set: u64,
    master_db: Option<f32>,
    open_waiting: bool,
    loaded: Arc<Mutex<Vec<Arc<FileSet>>>>,
    listen: Arc<Mutex<Listen>>,
    /// The live engine, when it plays the song.
    play: Option<Arc<Player>>,
    /// The sample files the waveforms have, as the live engine counts them.
    files_seen: u64,
    /// The live player has this song open (false while the song hasn't read yet: its first
    /// version that reads opens it).
    play_open: bool,
}

/// The files of one song the editor watches.
struct SongFiles {
    song: PathBuf,
    lock: PathBuf,
    folder: PathBuf,
    history: PathBuf,
    reports: PathBuf,
    log: PathBuf,
    changes: PathBuf,
}

impl SongFiles {
    /// A project keeps its history and logs inside its folder; a flat song beside it and in the
    /// reports folder (project.rs, Layout).
    fn of(song: &Path, settings: &Settings) -> Option<SongFiles> {
        song.file_name()?;
        let lay = crate::project::Layout::of(song, settings);
        Some(SongFiles {
            song: song.to_path_buf(),
            lock: PathBuf::from(format!("{}.lock", song.display())),
            history: lay.history,
            folder: lay.folder,
            log: lay.logs.join("commands.log"),
            changes: lay.logs.join("changes.jsonl"),
            reports: lay.logs,
        })
    }
}

fn stamp_of(p: &Path) -> Option<(SystemTime, u64)> {
    let m = std::fs::metadata(p).ok()?;
    Some((m.modified().ok()?, m.len()))
}

impl Control {
    fn note(&self, what: String) {
        let mut v = self.view.lock().unwrap();
        v.events.push((self.t0.elapsed().as_secs_f64(), what));
        if v.events.len() > 200 {
            v.events.remove(0);
        }
    }

    fn error(&self, e: String) {
        self.note(format!("error: {e}"));
        self.view.lock().unwrap().error = e;
    }

    fn run(&mut self, cmds: Receiver<Cmd>) {
        loop {
            while let Ok(c) = cmds.try_recv() {
                match c {
                    Cmd::Open(p) => {
                        self.open(p.clone());
                        let mut o = self.opening.lock().unwrap();
                        if o.as_ref() == Some(&p) {
                            *o = None;
                        }
                    }
                    Cmd::Close => self.close(),
                    Cmd::Quit => return,
                }
            }
            let wait = self.next_wait();
            let events = self.worker.as_ref().map(|w| w.events.clone()).unwrap_or_else(crossbeam_channel::never);
            let wake = self.wake.clone();
            select! {
                recv(events) -> ev => match ev {
                    Ok(ev) => self.on_event(ev),
                    Err(_) => self.restart_worker(),
                },
                recv(wake) -> p => if let Ok(p) = p { self.on_file(p) },
                default(wait) => {}
            }
            while let Ok(p) = self.wake.try_recv() {
                self.on_file(p);
            }
            self.look();
            self.tick_live();
            self.check_switch();
            while self.garbage.try_recv().is_ok() {}
            self.prefetch();
        }
    }

    /// How long the loop may sleep: until the update is due, and short enough to see the
    /// player switch (the stripes go then) and to prefetch.
    fn next_wait(&self) -> Duration {
        let mut wait = Duration::from_millis(25);
        let now = Instant::now();
        for t in [self.debounce.due_at(self.writer_running()), self.log_debounce.due_at(false), self.retry_at].into_iter().flatten() {
            wait = wait.min(t.saturating_duration_since(now));
        }
        wait
    }

    fn writer_running(&self) -> bool {
        self.writer.map(pid_alive).unwrap_or(false)
    }

    fn files(&self) -> Option<SongFiles> {
        SongFiles::of(self.path.as_ref()?, &self.settings)
    }

    /// A file changed (from the watcher).
    fn on_file(&mut self, p: PathBuf) {
        let Some(f) = self.files() else { return };
        if p == f.lock {
            if let Some(pid) = lock_owner(&f.song) {
                if pid != std::process::id() && self.writer != Some(pid) {
                    self.writer = Some(pid);
                    self.note(format!("commands from process {pid}"));
                }
            }
            return;
        }
        let in_history = p.parent() == Some(f.history.as_path());
        if p == f.song || p == f.log || p == f.changes || in_history {
            self.debounce.poke(Instant::now());
        }
        if p == f.log || p == f.changes {
            self.log_debounce.poke(Instant::now());
        }
    }

    /// New log lines while the song update waits for a batch to end: show them now, with the
    /// tracks from the changes log; the song update adds what each one changed exactly.
    fn log_update(&mut self) {
        let Some(f) = self.files() else { return };
        let rows: Vec<ChangeRow> = self.changes_tail.read(&f.changes).iter().filter_map(|l| parse_change_row(l)).collect();
        let lines: Vec<_> = self.log_tail.read(&f.log).iter().filter_map(|l| parse_log_line(l)).collect();
        if rows.is_empty() && lines.is_empty() {
            return;
        }
        self.held.extend(rows.iter().filter(|r| matches!(r, ChangeRow::Change { .. })).cloned());
        let n = lines.len();
        let mut live = self.live.lock().unwrap();
        live.log.add_changes(rows.into_iter().map(|r| (r, None)).collect());
        live.log.add_lines(lines);
        drop(live);
        if n > 0 {
            self.note(format!("log +{n} lines"));
        }
    }

    /// Update when the debounce says so. Once a second, compare the files' size and time in
    /// case the watcher missed something (a folder it could not watch).
    fn look(&mut self) {
        let now = Instant::now();
        if self.path.is_some() && now.duration_since(self.last_look) >= Duration::from_secs(1) {
            self.last_look = now;
            if let Some(f) = self.files() {
                let st = [stamp_of(&f.song), stamp_of(&f.log), stamp_of(&f.changes)];
                if st != self.stamps && !self.debounce.waiting() && self.retry_at.is_none() {
                    self.debounce.poke(now);
                }
            }
        }
        let retry = self.retry_at.map(|t| now >= t).unwrap_or(false);
        if retry || self.debounce.take(now, self.writer_running()) {
            self.update();
            self.log_debounce = Debounce::default(); // the update read the logs too
        } else if self.log_debounce.take(now, false) {
            self.log_update();
        }
    }

    /// The player switched to newer audio: the clips whose change it has stop waiting.
    fn check_switch(&mut self) {
        let v = self.shared.set_version.load(Ordering::Relaxed);
        if v > self.switched_to {
            self.switched_to = v;
            let n = self.live.lock().unwrap().log.switched(v);
            if n > 0 {
                self.note(format!("switched to v{v}: {n} clips have new audio"));
            }
        }
    }

    /// The live engine's turn in the loop: its events, the waveforms of new samples, and the
    /// status line.
    fn tick_live(&mut self) {
        let Some(p) = self.play.clone() else { return };
        for e in p.tick() {
            self.note(e);
        }
        if let Some(files) = p.take_files(&mut self.files_seen) {
            self.peaks.set_samples(&files);
        }
        let st = p.status();
        let mut v = self.view.lock().unwrap();
        if self.path.is_some() {
            v.ready_version = st.complete_version;
            v.rendering = st.samples_done < st.samples_total || !st.settled;
            v.samples_done = st.samples_done;
            v.samples_total = st.samples_total;
            v.building = st.building;
            v.missing = st.missing;
            v.master_db = st.master_db.map(|d| d as f32);
            if !st.error.is_empty() {
                v.error = format!("live: {}", st.error);
            } else if v.error.starts_with("live: ") {
                v.error.clear();
            }
        }
    }

    /// The song file as the song model reads it, for the live engine.
    fn model_song(&self, p: &Path, text: &str) -> Option<music_model::song::Song> {
        match music_model::song::Song::loads(text, Some(p)) {
            Ok(s) => Some(s),
            Err(e) => {
                self.view.lock().unwrap().error = format!("live: {}: {e}", p.display());
                None
            }
        }
    }

    fn restart_worker(&mut self) {
        self.error("The render worker stopped. Starting it again.".into());
        std::thread::sleep(std::time::Duration::from_millis(500));
        let log = self.settings.reports.join("editor").join("worker.log");
        match crate::worker::Worker::start(&self.settings.python(), &self.settings.worker_script(), &self.settings.code, self.out_dir.as_deref(), &log) {
            Ok(w) => {
                self.worker = Some(w);
                if let Some(p) = self.path.clone() {
                    self.send_open(&p);
                    self.ask_render();
                }
            }
            Err(e) => {
                self.error(e);
                std::thread::sleep(std::time::Duration::from_secs(5));
            }
        }
    }

    fn send_open(&mut self, p: &Path) {
        let Some(w) = self.worker.as_mut() else { return };
        if let Err(e) = w.send(json!({"op": "open", "song": p.to_string_lossy()})) {
            self.error(e);
        }
    }

    fn open(&mut self, p: PathBuf) {
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) => return self.error(format!("{}: {e}", p.display())),
        };
        let (song, doc) = match (Song::parse(&text), SongDoc::parse(&text)) {
            (Ok(s), Ok(d)) => (s, d),
            (Err(e), _) | (_, Err(e)) => return self.error(format!("{}: {e}", p.display())),
        };
        if self.play.is_none() {
            let _ = self.player.send(Msg::Stop);
            std::thread::sleep(std::time::Duration::from_millis(15)); // let the 5 ms fade play
            let _ = self.player.send(Msg::Reset);
            let _ = self.player.send(Msg::Grid(song.grid(SR)));
            let _ = self.player.send(Msg::Loop(0, song.grid(SR).end()));
        }
        self.sets.clear();
        self.peaks.clear(); // the last song's samples are not this song's
        self.master_db = None;
        self.version += 1;
        self.switched_to = self.shared.set_version.load(Ordering::Relaxed);
        // the song first, then its version (see the change path)
        let name = song.song.name.clone();
        *self.song.lock().unwrap() = Some(song);
        {
            let mut v = self.view.lock().unwrap();
            v.song_name = name;
            v.song_path = p.to_string_lossy().to_string();
            v.song_version = self.version;
            v.ready_version = 0;
            v.error.clear();
            v.master_db = None;
        }
        self.path = Some(p.clone());
        self.text = Some(text);
        self.debounce = Debounce::default();
        self.log_debounce = Debounce::default();
        self.held.clear();
        self.retry_at = None;
        self.busy_since = None;
        self.watch();
        self.start_log(doc.clone());
        self.doc = Some(doc);
        self.note(format!("open {}", p.display()));
        if let Some(pl) = self.play.clone() {
            // the live engine: map the song now, build its samples on the builder's thread
            self.files_seen = 0;
            self.play_open = false;
            if let Some(ms) = self.model_song(&p, self.text.as_deref().unwrap_or("")) {
                pl.open(&p, self.version, ms);
                self.play_open = true;
            }
            return;
        }
        self.send_open(&p);
        self.ask_render();
    }

    fn close(&mut self) {
        if let Some(p) = &self.play {
            p.close();
            self.play_open = false;
        } else {
            let _ = self.player.send(Msg::Stop);
            std::thread::sleep(std::time::Duration::from_millis(15)); // let the 5 ms fade play
            let _ = self.player.send(Msg::Reset);
        }
        self.watcher = None;
        self.path = None;
        self.text = None;
        self.doc = None;
        self.sets.clear();
        self.peaks.clear();
        self.master_db = None;
        self.version += 1;
        self.asked = self.version; // renders for the old song are dropped
        self.held.clear();
        self.retry_at = None;
        self.busy_since = None;
        self.open_waiting = false;
        self.debounce = Debounce::default();
        self.log_debounce = Debounce::default();
        *self.song.lock().unwrap() = None;
        {
            let mut live = self.live.lock().unwrap();
            *live = Live { log: ChangeLog::new(), doc: SongDoc::default(), song_version: self.version };
        }
        let mut v = self.view.lock().unwrap();
        v.song_name.clear();
        v.song_path.clear();
        v.song_version = self.version;
        v.ready_version = 0;
        v.rendering = false;
        v.error.clear();
        v.master_db = None;
        drop(v);
        self.note("closed the song".into());
    }

    /// Watch the song folder (the song, its lock and its history folder, which may not be there
    /// yet) and the song's reports folder (commands.log, changes.jsonl).
    fn watch(&mut self) {
        use notify::{RecursiveMode, Watcher};
        self.watcher = None;
        let Some(f) = self.files() else { return };
        let _ = std::fs::create_dir_all(&f.reports);
        let tx = self.wake_tx.clone();
        let w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            if let Ok(ev) = res {
                for p in ev.paths {
                    let _ = tx.send(p);
                }
            }
        });
        let mut w = match w {
            Ok(w) => w,
            Err(e) => return self.note(format!("no file watching ({e}); looking once a second")),
        };
        for (dir, mode) in [(&f.folder, RecursiveMode::Recursive), (&f.reports, RecursiveMode::NonRecursive)] {
            if mode == RecursiveMode::NonRecursive && dir.starts_with(&f.folder) {
                continue; // a project's logs are inside its folder, watched already
            }
            if let Err(e) = w.watch(dir, mode) {
                self.note(format!("not watching {} ({e}); looking once a second", dir.display()));
            }
        }
        self.watcher = Some(w);
    }

    /// A new change log for the song: the last lines of the command log, matched to the
    /// changes log, so clicking an older line shows the tracks it changed.
    fn start_log(&mut self, doc: SongDoc) {
        let Some(f) = self.files() else { return };
        let (lt, lines) = Tail::from_end(&f.log, 300);
        let (ct, rows) = Tail::from_end(&f.changes, 2000);
        self.log_tail = lt;
        self.changes_tail = ct;
        self.stamps = [stamp_of(&f.song), stamp_of(&f.log), stamp_of(&f.changes)];
        let lines: Vec<_> = lines.iter().filter_map(|l| parse_log_line(l)).collect();
        // only the changes whose lines are shown
        let mut rows: Vec<ChangeRow> =
            rows.iter().filter_map(|r| parse_change_row(r)).filter(|r| matches!(r, ChangeRow::Change { .. })).collect();
        let shown = lines.iter().filter(|l| l.result == "ok").count();
        if rows.len() > shown {
            rows.drain(..rows.len() - shown);
        }
        let mut live = self.live.lock().unwrap();
        live.log.reset();
        live.log.add_changes(rows.into_iter().map(|r| (r, None)).collect());
        live.log.add_lines(lines);
        live.doc = doc;
        live.song_version = self.version;
    }

    fn ask_render(&mut self) {
        self.asked = self.version;
        if self.worker.is_none() {
            return; // no sound: the song shows, nothing renders
        }
        self.view.lock().unwrap().rendering = true;
        // the text as read, so the render is exactly this version of the song
        let mut req = json!({"op": "render", "version": self.version});
        if let Some(t) = &self.text {
            req["text"] = json!(t);
        }
        if let Err(e) = self.worker.as_mut().map(|w| w.send(req)).unwrap_or(Ok(0)) {
            self.error(e);
        }
        self.note(format!("render asked v{}", self.version));
    }

    /// Read the song, its history and the logs under the song lock (so between two commands),
    /// then show what changed and ask for new audio.
    fn update(&mut self) {
        let Some(f) = self.files() else { return };
        let now = Instant::now();
        let lock = ReadLock::try_take(&f.song);
        if lock.is_none() {
            // a command is running; after 2 s read anyway (a long command holds the lock)
            let since = *self.busy_since.get_or_insert(now);
            if now.duration_since(since) < Duration::from_secs(2) {
                self.retry_at = Some(now + Duration::from_millis(20));
                return;
            }
        }
        self.busy_since = None;
        self.retry_at = None;
        let text = std::fs::read_to_string(&f.song).ok();
        let rows: Vec<ChangeRow> = self.changes_tail.read(&f.changes).iter().filter_map(|l| parse_change_row(l)).collect();
        let lines: Vec<_> = self.log_tail.read(&f.log).iter().filter_map(|l| parse_log_line(l)).collect();
        let changed = text.is_some() && text != self.text;
        // the changes since the song was last read: those shown already, then the new ones
        let held = std::mem::take(&mut self.held);
        let k = held.len() + rows.iter().filter(|r| matches!(r, ChangeRow::Change { .. })).count();
        let history = if changed && k > 0 { read_history(&f.history, k) } else { vec![] };
        self.stamps = [stamp_of(&f.song), stamp_of(&f.log), stamp_of(&f.changes)];
        drop(lock);
        let read_ms = now.elapsed().as_secs_f64() * 1000.0;

        let mut per_marks: Vec<Option<Marks>> = vec![None; rows.len()];
        let mut held_marks: Vec<(u64, Marks)> = vec![];
        if changed {
            let text = text.unwrap();
            let (song, doc) = match (Song::parse(&text), SongDoc::parse(&text)) {
                (Ok(s), Ok(d)) => (s, d),
                (Err(e), _) | (_, Err(e)) => {
                    // changed outside the commands and does not read: keep the last good song
                    return self.error(format!("{}: {e}", f.song.display()));
                }
            };
            let whole = diff(self.doc.as_ref(), &doc);
            let whole_marks = Marks::from_touch(&whole, &doc);
            let changes: Vec<(String, Vec<String>)> = held
                .iter()
                .chain(rows.iter())
                .filter_map(|r| match r {
                    ChangeRow::Change { who, touched, .. } => Some((who.clone(), touched.clone())),
                    _ => None,
                })
                .collect();
            let texts = self.text.as_deref().and_then(|before| chain(before, &history, &text, k));
            let parts = split(texts.as_deref(), &changes, &whole_marks, &doc);
            let per: Vec<(String, Marks)> = changes.iter().map(|(w, _)| w.clone()).zip(parts.iter().cloned()).collect();
            let mut it = parts.into_iter();
            for r in &held {
                if let (ChangeRow::Change { n, .. }, Some(m)) = (r, it.next()) {
                    held_marks.push((*n, m));
                }
            }
            for (i, r) in rows.iter().enumerate() {
                if matches!(r, ChangeRow::Change { .. }) {
                    per_marks[i] = it.next();
                }
            }
            self.version += 1;
            if self.play.is_none() {
                let _ = self.player.send(Msg::Grid(song.grid(SR)));
            }
            for s in &self.sets {
                let _ = self.player.send(Msg::Gains { set: s.id, gains: gains_for(s, &song, &self.listen.lock().unwrap()) });
            }
            // the song first, then its version: a page that sees the new version reads the new song
            *self.song.lock().unwrap() = Some(song);
            self.view.lock().unwrap().song_version = self.version;
            {
                let mut live = self.live.lock().unwrap();
                live.log.song_changed(self.version, self.doc.as_ref(), &doc, &whole, &per, Instant::now());
                live.doc = doc.clone();
                live.song_version = self.version;
            }
            self.note(format!(
                "song changed v{}: {k} commands, {} log lines, {} clips wait, {} clips outlined, split {} ({read_ms:.1} ms reading)",
                self.version,
                lines.len(),
                whole.audio.len(),
                whole.clips.len(),
                if texts.is_some() { "by command" } else { "by track" }
            ));
            self.doc = Some(doc);
            match self.play.clone() {
                Some(pl) => {
                    if let Some(ms) = self.model_song(&f.song, &text) {
                        if self.play_open {
                            pl.song_changed(self.version, ms);
                        } else {
                            // the song didn't read when it opened: this is its first good version
                            pl.open(&f.song, self.version, ms);
                            self.play_open = true;
                        }
                    }
                    self.text = Some(text);
                }
                None => {
                    self.text = Some(text);
                    self.ask_render();
                }
            }
        }
        if !held_marks.is_empty() {
            let mut live = self.live.lock().unwrap();
            for (row, m) in held_marks {
                live.log.set_marks(row, m);
            }
        }
        if !rows.is_empty() || !lines.is_empty() {
            let n = lines.len();
            let mut live = self.live.lock().unwrap();
            live.log.add_changes(rows.into_iter().zip(per_marks).collect());
            live.log.add_lines(lines);
            drop(live);
            if n > 0 {
                self.note(format!("log +{n} lines"));
            }
        }
    }

    fn on_event(&mut self, ev: Value) {
        let event = ev["event"].as_str().unwrap_or("");
        let op = ev["op"].as_str().unwrap_or("");
        match (event, op) {
            ("done", "open") => {
                self.open_waiting = false;
            }
            ("done", "render") => self.on_render(&ev),
            ("dropped", _) => {}
            ("error", "open") => {
                // the worker opens a song only with no jobs queued; try again after the next reply
                self.open_waiting = true;
            }
            ("error", _) => {
                self.view.lock().unwrap().rendering = false;
                self.error(ev["error"].as_str().unwrap_or("render failed").to_string());
            }
            _ => {}
        }
        if self.open_waiting && event != "error" {
            if let Some(p) = self.path.clone() {
                self.open_waiting = false;
                self.send_open(&p);
                self.ask_render();
            }
        }
    }

    fn on_render(&mut self, ev: &Value) {
        let version = ev["version"].as_u64().unwrap_or(0);
        if version < self.asked {
            return; // a newer render is on its way
        }
        let secs = ev["seconds"].as_f64().unwrap_or(0.0);
        self.peaks.set_samples(&SampleFile::from_reply(&ev["samples"]));
        let song = self.song.lock().unwrap().clone();
        let Some(song) = song else { return };
        let mut outputs = vec![];
        for o in ev["outputs"].as_array().cloned().unwrap_or_default() {
            let file = PathBuf::from(o["file"].as_str().unwrap_or(""));
            let wav = match WavFile::open(&file) {
                Ok(w) => w,
                Err(e) => return self.error(e.to_string()),
            };
            outputs.push(Output {
                name: o["name"].as_str().unwrap_or("").into(),
                kind: o["kind"].as_str().unwrap_or("").into(),
                file: wav,
                volume_db: o["volume_db"].as_f64().unwrap_or(0.0) as f32,
                pan: o["pan"].as_f64().unwrap_or(0.0) as f32,
                mute: o["mute"].as_bool().unwrap_or(false),
                automated: o["automated"].as_bool().unwrap_or(false),
            });
        }
        let frames = ev["frames"].as_u64().unwrap_or(0);
        let mut set = FileSet { id: self.next_set, version, outputs, sr: ev["sr"].as_u64().unwrap_or(SR as u64) as u32, frames, master_db: 0.0 };
        self.next_set += 1;
        if set.sr != SR {
            return self.error(format!("the worker's files are {} Hz; the player runs at {SR} Hz", set.sr));
        }
        let gains = gains_for(&set, &song, &self.listen.lock().unwrap());
        let plain = gains_for(&set, &song, &Listen::default());
        let target = ev["target_lufs"].as_f64().unwrap_or(-9.0);
        let ceiling = ev["ceiling_dbtp"].as_f64().unwrap_or(CEILING_DBTP as f64) as f32;
        if self.master_db.is_none() {
            let t = Instant::now();
            let m = master::estimate(&master::premaster(&set, &plain), SR, target, ceiling);
            self.note(format!(
                "master gain {:+.2} dB ({:.2} LUFS before, {:.2} after, {} steps, {:.2} s)",
                m.gain_db, m.lufs_before, m.lufs_after, m.steps, t.elapsed().as_secs_f64()
            ));
            self.master_db = Some(m.gain_db);
        }
        set.master_db = self.master_db.unwrap_or(0.0);
        let set = Arc::new(set);
        let _ = self.player.send(Msg::Load { set: set.clone(), gains });
        self.sets.push_back(set);
        while self.sets.len() > 3 {
            self.sets.pop_front();
        }
        *self.loaded.lock().unwrap() = self.sets.iter().cloned().collect();
        self.note(format!("files v{version} to the player (worker {secs:.2} s)"));
        let mut v = self.view.lock().unwrap();
        v.ready_version = version;
        v.rendering = self.asked > version;
        v.last_render_s = secs;
        v.master_db = self.master_db;
        v.target_lufs = target;
        v.error.clear();
    }

    /// Read the next 3 seconds of the playing set (and the waiting set around its switch) so
    /// the audio callback finds the pages in memory.
    fn prefetch(&self) {
        let pos = self.shared.pos.load(Ordering::Relaxed);
        let cur = self.shared.set_id.load(Ordering::Relaxed);
        let pend = self.shared.pending_at.load(Ordering::Relaxed);
        let mut acc = 0u8;
        for s in &self.sets {
            let from = if s.id == cur { pos } else if pend != u64::MAX && s.id > cur { pend.saturating_sub(SR as u64 / 2) } else { continue };
            for o in &s.outputs {
                acc ^= o.file.prefetch(from, 3 * SR as u64);
            }
        }
        std::hint::black_box(acc);
    }
}

/// What the mixer view changes for listening only: the outputs to hear alone, and fader or pan
/// values that replace the song's while a fader is being dragged.
#[derive(Clone, Debug, Default)]
pub struct Listen {
    pub solo: Vec<String>,
    /// Output name -> (volume_db, pan); None keeps the song's value.
    pub over: std::collections::HashMap<String, (Option<f64>, Option<f64>)>,
}

/// The live gains for a set's outputs from the song as it is now. `listen.solo` names the outputs
/// to hear alone; when none of them is an output of the set, everything plays as the song says.
pub fn gains_for(set: &FileSet, song: &Song, listen: &Listen) -> Gains {
    let solo = &listen.solo;
    let soloing = set.outputs.iter().any(|o| solo.contains(&o.name));
    set.outputs
        .iter()
        .map(|o| match song.track(&o.name) {
            Some(_) if soloing && !solo.contains(&o.name) => [0.0, 0.0],
            Some(t) => {
                let (v, p) = listen.over.get(&o.name).copied().unwrap_or((None, None));
                // a soloed output plays even when it is muted in the song, as in any mixer
                live_gain(o, v.unwrap_or(t.volume_db) as f32, p.unwrap_or(t.pan) as f32, t.mute && !soloing)
            }
            None => [0.0, 0.0], // the track is gone from the song; the next render drops it
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limiter::db2a;
    use crate::wav::write_f32_stereo;

    fn set_of(names: &[&str]) -> (FileSet, PathBuf) {
        let d = std::env::temp_dir().join(format!("me_engine_gains_{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let outputs = names
            .iter()
            .map(|n| {
                let p = d.join(format!("{n}.wav"));
                write_f32_stereo(&p, &[0.1; 64], SR).unwrap();
                Output { name: n.to_string(), kind: "track".into(), file: WavFile::open(&p).unwrap(), volume_db: 0.0, pan: 0.0, mute: false, automated: false }
            })
            .collect();
        (FileSet { id: 1, version: 1, outputs, sr: SR, frames: 32, master_db: 0.0 }, d)
    }

    #[test]
    fn solo_plays_the_soloed_outputs_alone_even_when_muted_and_ignores_names_it_does_not_mix() {
        let song = Song::parse(
            "[song]
name = \"s\"
bars = 4
[[tracks]]
name = \"a\"
[[tracks]]
name = \"b\"
volume_db = -6.0
[[tracks]]
name = \"c\"
mute = true
",
        )
        .unwrap();
        let (set, d) = set_of(&["a", "b", "c"]);
        let solo = |names: &[&str]| Listen { solo: names.iter().map(|s| s.to_string()).collect(), ..Default::default() };
        let none = Listen::default();
        assert_eq!(gains_for(&set, &song, &none), vec![[1.0, 1.0], [db2a(-6.0), db2a(-6.0)], [0.0, 0.0]]);
        let b = gains_for(&set, &song, &solo(&["b"]));
        assert_eq!(b, vec![[0.0, 0.0], [db2a(-6.0), db2a(-6.0)], [0.0, 0.0]]);
        let ac = gains_for(&set, &song, &solo(&["a", "c"]));
        assert_eq!(ac, vec![[1.0, 1.0], [0.0, 0.0], [1.0, 1.0]], "a muted output plays when soloed");
        // a name that isn't an output of the set (a track inside a group) solos nothing
        assert_eq!(gains_for(&set, &song, &solo(&["inside_a_group"])), gains_for(&set, &song, &none));
        // a fader being dragged replaces the song's volume, and the pan, for that output only
        let mut drag = Listen::default();
        drag.over.insert("a".into(), (Some(-12.0), None));
        drag.over.insert("b".into(), (None, Some(1.0)));
        let g = gains_for(&set, &song, &drag);
        assert_eq!(g[0], [db2a(-12.0), db2a(-12.0)]);
        assert_eq!(g[2], [0.0, 0.0], "mute still holds");
        assert!(g[1][0] == 0.0 || g[1][0] < db2a(-6.0), "b panned right: {:?}", g[1]);
        let _ = std::fs::remove_dir_all(d);
    }
}
