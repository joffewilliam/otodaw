//! The editor's control thread: opens a song, keeps the render worker busy with the newest
//! version of the song file, and hands each finished render to the mixer, which switches to it
//! at the next bar line. Volume, pan and mute of a top-level output change in the mixer at once.
//!
//! The mixer itself runs wherever the sound goes: the device callback in the app, or a paced
//! thread writing a buffer in the offline check. `Engine::start` returns it as a `MixerPort`.

use crate::master;
use crate::mixer::{live_gain, BarGrid, FileSet, Garbage, Gains, Mixer, Msg, Output, Shared};
use crate::settings::Settings;
use crate::song::Song;
use crate::wav::WavFile;
use crossbeam_channel::{bounded, Receiver, RecvTimeoutError, Sender};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

pub const SR: u32 = 48000;
const CEILING_DBTP: f32 = -1.0;

/// The mixer and its message queue, for the thread that makes the sound.
pub struct MixerPort {
    pub mixer: Mixer,
    rx: Receiver<Msg>,
}

impl MixerPort {
    /// Take waiting messages, then fill `out` (interleaved stereo at 48 kHz).
    pub fn process(&mut self, out: &mut [f32]) {
        while let Ok(m) = self.rx.try_recv() {
            self.mixer.handle(m);
        }
        self.mixer.process(out);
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
    pub error: String,
    pub master_db: Option<f32>,
    pub target_lufs: f64,
    pub last_render_s: f64,
    /// Seconds from engine start, and what happened (for timing checks).
    pub events: Vec<(f64, String)>,
}

enum Cmd {
    Open(PathBuf),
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
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Engine {
    /// Start the worker and the control thread. out_dir: where the worker writes output files
    /// (None: its default, reports/daw/<song>/outputs).
    pub fn start(settings: Settings, out_dir: Option<PathBuf>) -> Result<(Engine, MixerPort), String> {
        let (ptx, prx) = bounded::<Msg>(256);
        let (gtx, grx) = bounded::<Garbage>(256);
        let mixer = Mixer::new(SR, CEILING_DBTP, BarGrid::new(120.0, 1, SR), Some(gtx));
        let shared = mixer.shared.clone();
        let (ctx, crx) = bounded::<Cmd>(16);
        let view = Arc::new(Mutex::new(View::default()));
        let song = Arc::new(Mutex::new(None));
        let loaded = Arc::new(Mutex::new(Vec::new()));
        let log = settings.reports.join("editor").join("worker.log");
        let worker = crate::worker::Worker::start(&settings.python(), &settings.worker_script(), &settings.code, out_dir.as_deref(), &log)?;
        let mut ctl = Control {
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
            stamp: None,
            version: 0,
            asked: 0,
            sets: VecDeque::new(),
            next_set: 1,
            master_db: None,
            open_waiting: false,
            loaded: loaded.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("editor-control".into())
            .spawn(move || ctl.run(crx))
            .map_err(|e| e.to_string())?;
        Ok((Engine { cmd: ctx, player: ptx, shared, view, song, loaded, thread: Some(thread) }, MixerPort { mixer, rx: prx }))
    }

    pub fn open(&self, path: &Path) {
        let _ = self.cmd.send(Cmd::Open(path.to_path_buf()));
    }

    pub fn send(&self, m: Msg) {
        let _ = self.player.send(m);
    }

    pub fn view(&self) -> View {
        self.view.lock().unwrap().clone()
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
    settings: Settings,
    out_dir: Option<PathBuf>,
    worker: crate::worker::Worker,
    player: Sender<Msg>,
    shared: Arc<Shared>,
    view: Arc<Mutex<View>>,
    song: Arc<Mutex<Option<Song>>>,
    garbage: Receiver<Garbage>,
    t0: Instant,
    path: Option<PathBuf>,
    stamp: Option<(SystemTime, u64)>,
    /// Version of the song file as last read, and the newest version a render was asked for.
    version: u64,
    asked: u64,
    /// The last few sets handed to the mixer (it may still play or switch to them).
    sets: VecDeque<Arc<FileSet>>,
    next_set: u64,
    master_db: Option<f32>,
    open_waiting: bool,
    loaded: Arc<Mutex<Vec<Arc<FileSet>>>>,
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
                    Cmd::Open(p) => self.open(p),
                    Cmd::Quit => return,
                }
            }
            match self.worker.events.recv_timeout(std::time::Duration::from_millis(100)) {
                Ok(ev) => self.on_event(ev),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => self.restart_worker(),
            }
            self.check_song();
            while self.garbage.try_recv().is_ok() {}
            self.prefetch();
        }
    }

    fn restart_worker(&mut self) {
        self.error("The render worker stopped. Starting it again.".into());
        std::thread::sleep(std::time::Duration::from_millis(500));
        let log = self.settings.reports.join("editor").join("worker.log");
        match crate::worker::Worker::start(&self.settings.python(), &self.settings.worker_script(), &self.settings.code, self.out_dir.as_deref(), &log) {
            Ok(w) => {
                self.worker = w;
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
        if let Err(e) = self.worker.send(json!({"op": "open", "song": p.to_string_lossy()})) {
            self.error(e);
        }
    }

    fn open(&mut self, p: PathBuf) {
        let song = match Song::load(&p) {
            Ok(s) => s,
            Err(e) => return self.error(e),
        };
        let _ = self.player.send(Msg::Stop);
        std::thread::sleep(std::time::Duration::from_millis(15)); // let the 5 ms fade play
        let _ = self.player.send(Msg::Reset);
        let _ = self.player.send(Msg::Grid(song.grid(SR)));
        let _ = self.player.send(Msg::Loop(0, song.grid(SR).end()));
        self.sets.clear();
        self.master_db = None;
        self.stamp = stamp_of(&p);
        self.version += 1;
        {
            let mut v = self.view.lock().unwrap();
            v.song_name = song.song.name.clone();
            v.song_path = p.to_string_lossy().to_string();
            v.song_version = self.version;
            v.ready_version = 0;
            v.error.clear();
            v.master_db = None;
        }
        *self.song.lock().unwrap() = Some(song);
        self.path = Some(p.clone());
        self.note(format!("open {}", p.display()));
        self.send_open(&p);
        self.ask_render();
    }

    fn ask_render(&mut self) {
        self.asked = self.version;
        self.view.lock().unwrap().rendering = true;
        if let Err(e) = self.worker.send(json!({"op": "render", "version": self.version})) {
            self.error(e);
        }
        self.note(format!("render asked v{}", self.version));
    }

    fn check_song(&mut self) {
        let Some(p) = self.path.clone() else { return };
        let st = stamp_of(&p);
        if st.is_none() || st == self.stamp {
            return;
        }
        let song = match Song::load(&p) {
            Ok(s) => s,
            Err(_) => return, // being written; read it on the next look
        };
        self.stamp = st;
        self.version += 1;
        self.note(format!("song changed v{}", self.version));
        let _ = self.player.send(Msg::Grid(song.grid(SR)));
        for s in &self.sets {
            let _ = self.player.send(Msg::Gains { set: s.id, gains: gains_for(s, &song) });
        }
        self.view.lock().unwrap().song_version = self.version;
        *self.song.lock().unwrap() = Some(song);
        self.ask_render();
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
        let gains = gains_for(&set, &song);
        let target = ev["target_lufs"].as_f64().unwrap_or(-9.0);
        let ceiling = ev["ceiling_dbtp"].as_f64().unwrap_or(CEILING_DBTP as f64) as f32;
        if self.master_db.is_none() {
            let t = Instant::now();
            let m = master::estimate(&master::premaster(&set, &gains), SR, target, ceiling);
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

/// The live gains for a set's outputs from the song as it is now.
pub fn gains_for(set: &FileSet, song: &Song) -> Gains {
    set.outputs
        .iter()
        .map(|o| match song.track(&o.name) {
            Some(t) => live_gain(o, t.volume_db as f32, t.pan as f32, t.mute),
            None => [0.0, 0.0], // the track is gone from the song; the next render drops it
        })
        .collect()
}
