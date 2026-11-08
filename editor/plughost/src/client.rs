//! The client the app links: starts host processes, loads plugins into them and processes audio
//! through shared memory.
//!
//! Threading: `Plugin::process`, `latency`, `tail`, `param_changes`, `is_alive` and `stats` are
//! safe on the audio thread (no allocation, no locks, a bounded wait). Every other call is a pipe
//! round trip to the host and belongs on a control thread.

use std::fmt;
use std::io::{BufReader, Read};
use std::os::windows::io::{AsRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::HANDLE;

use crate::protocol::*;
use crate::shm::{self, Layout, Shm, ShmEvent, ShmParamChange};
pub use crate::shm::Transport;
use crate::win;

#[derive(Debug, Clone)]
pub enum Error {
    /// The host process exited or its pipes closed.
    HostDied { exit_code: Option<u32> },
    /// A control call didn't finish in time. The host was killed (a hung plugin can't be saved).
    Timeout { what: &'static str },
    /// The plugin or the host refused the call.
    Plugin(String),
    Io(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::HostDied { exit_code: Some(c) } => write!(f, "plugin host exited (code 0x{c:08x})"),
            Error::HostDied { exit_code: None } => write!(f, "plugin host exited"),
            Error::Timeout { what } => write!(f, "plugin host did not answer {what} in time"),
            Error::Plugin(m) => write!(f, "{m}"),
            Error::Io(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

fn io_err(e: std::io::Error) -> Error {
    Error::Io(e.to_string())
}

#[derive(Debug, Clone)]
pub struct HostOptions {
    /// `music-plughost.exe`. Default: beside the running exe, or `MUSIC_PLUGHOST_EXE`.
    pub exe: PathBuf,
    /// How long a new host gets to open its pipes.
    pub start_timeout: Duration,
    /// Limit for a plugin load (some sample players take tens of seconds).
    pub load_timeout: Duration,
    /// Limit for other control calls.
    pub call_timeout: Duration,
    /// Enables the test-only crash and hang commands for real plugins.
    pub test_hooks: bool,
}

impl Default for HostOptions {
    fn default() -> Self {
        let exe = std::env::var_os("MUSIC_PLUGHOST_EXE").map(PathBuf::from).unwrap_or_else(|| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("music-plughost.exe")))
                .unwrap_or_else(|| PathBuf::from("music-plughost.exe"))
        });
        HostOptions {
            exe,
            start_timeout: Duration::from_secs(10),
            load_timeout: Duration::from_secs(120),
            call_timeout: Duration::from_secs(20),
            test_hooks: false,
        }
    }
}

type ReplyMsg = (u64, Reply, Vec<u8>);

struct Conn {
    child: Child,
    process: Arc<OwnedHandle>,
    writer: std::fs::File,
    replies: Receiver<ReplyMsg>,
    next_id: u64,
    alive: Arc<AtomicBool>,
    generation: u64,
}

/// One host process. Plugins loaded into the same `HostProcess` share it (and share a crash);
/// `Plugin::launch` gives each plugin its own.
pub struct HostProcess {
    opts: HostOptions,
    conn: Mutex<Conn>,
    job: OwnedHandle,
    notices_tx: Sender<Notice>,
    notices: Mutex<Notices>,
    log: Arc<Mutex<LogTail>>,
    next_inst: AtomicU64,
}

/// Notices from the host, with the ones read for other instances set aside (`poll_notice_for`).
struct Notices {
    rx: Receiver<Notice>,
    stash: std::collections::VecDeque<Notice>,
}

fn notice_inst(n: &Notice) -> u32 {
    match *n {
        Notice::LatencyChanged { inst, .. } | Notice::ParamsChanged { inst } | Notice::EditorResized { inst, .. } | Notice::RestartRequested { inst } => inst,
    }
}

/// The last lines the host and its plugins printed (for crash reports).
#[derive(Default)]
struct LogTail {
    lines: std::collections::VecDeque<String>,
}

impl LogTail {
    fn push(&mut self, l: String) {
        if self.lines.len() >= 200 {
            self.lines.pop_front();
        }
        self.lines.push_back(l);
    }
}

impl HostProcess {
    pub fn spawn(opts: HostOptions) -> Result<Arc<HostProcess>> {
        let job = win::kill_on_close_job().map_err(io_err)?;
        let (tx, rx) = mpsc::channel();
        let log = Arc::new(Mutex::new(LogTail::default()));
        let conn = Self::start(&opts, &job, tx.clone(), log.clone(), 1)?;
        Ok(Arc::new(HostProcess {
            opts,
            conn: Mutex::new(conn),
            job,
            notices_tx: tx,
            notices: Mutex::new(Notices { rx, stash: std::collections::VecDeque::new() }),
            log,
            next_inst: AtomicU64::new(1),
        }))
    }

    fn start(opts: &HostOptions, job: &OwnedHandle, notices: Sender<Notice>, log: Arc<Mutex<LogTail>>, generation: u64) -> Result<Conn> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let base = format!(r"\\.\pipe\{}", win::unique_name("pipe"));
        let mut cmd = Command::new(&opts.exe);
        cmd.arg("--serve").arg(&base).arg("--parent").arg(std::process::id().to_string());
        if opts.test_hooks {
            cmd.arg("--test-hooks");
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(CREATE_NO_WINDOW);
        let mut child = cmd.spawn().map_err(|e| Error::Io(format!("can't start {}: {e}", opts.exe.display())))?;
        let ph = child.as_raw_handle() as HANDLE;
        win::assign_to_job(job, ph);
        let process = Arc::new(win::duplicate(ph).map_err(io_err)?);
        for s in [child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>), child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>)].into_iter().flatten() {
            let log = log.clone();
            std::thread::Builder::new()
                .name("plughost-log".into())
                .spawn(move || {
                    use std::io::BufRead;
                    for line in BufReader::new(s).lines() {
                        let Ok(line) = line else { break };
                        if std::env::var_os("MUSIC_PLUGHOST_LOG").is_some() {
                            eprintln!("[plughost] {line}");
                        }
                        log.lock().unwrap().push(line);
                    }
                })
                .ok();
        }
        let deadline = Instant::now() + opts.start_timeout;
        let ph2 = process.clone();
        let keep = || Instant::now() < deadline && !win::process_exited(win::raw(&ph2));
        let writer = win::pipe_client(&format!("{base}-in"), true, keep);
        let writer = match writer {
            Ok(w) => w,
            Err(e) => {
                let _ = child.kill();
                return Err(if win::process_exited(win::raw(&process)) { Error::HostDied { exit_code: win::exit_code(win::raw(&process)) } } else { io_err(e) });
            }
        };
        let reader = match win::pipe_client(&format!("{base}-out"), false, || Instant::now() < deadline && !win::process_exited(win::raw(&process))) {
            Ok(r) => r,
            Err(e) => {
                let _ = child.kill();
                return Err(io_err(e));
            }
        };
        let alive = Arc::new(AtomicBool::new(true));
        let (rtx, rrx) = mpsc::channel();
        {
            let alive = alive.clone();
            std::thread::Builder::new()
                .name("plughost-reader".into())
                .spawn(move || {
                    let mut r = BufReader::with_capacity(1 << 16, reader);
                    while let Ok(Some((json, bin))) = read_frame(&mut r) {
                        let Ok(f) = serde_json::from_slice::<HostFrame>(&json) else { break };
                        if let Some(n) = f.notice {
                            let _ = notices.send(n);
                        }
                        if let Some(rep) = f.reply {
                            if rtx.send((f.id, rep, bin)).is_err() {
                                break;
                            }
                        }
                    }
                    alive.store(false, Ordering::Release);
                })
                .map_err(io_err)?;
        }
        let mut conn = Conn { child, process, writer, replies: rrx, next_id: 1, alive, generation };
        match Self::call_on(&mut conn, &Request::Hello, &[], opts.start_timeout, "hello")? {
            (Reply::Hello { version, .. }, _) if version == PROTOCOL_VERSION => Ok(conn),
            (Reply::Hello { version, .. }, _) => Err(Error::Io(format!("plugin host speaks protocol {version}, need {PROTOCOL_VERSION}"))),
            (r, _) => Err(Error::Io(format!("unexpected hello reply {r:?}"))),
        }
    }

    fn call_on(conn: &mut Conn, req: &Request, bin: &[u8], timeout: Duration, what: &'static str) -> Result<(Reply, Vec<u8>)> {
        // Opening or closing an editor creates or destroys a child of the app's window from the
        // host's thread. Windows sends the parent a message for that and waits for it, so the
        // calling thread keeps handling its window messages while it waits for these replies. The
        // same goes for reading a plugin from its window's thread while its editor is open.
        let pump = matches!(
            req,
            Request::OpenEditor { .. } | Request::FitEditor { .. } | Request::CloseEditor { .. } | Request::Unload { .. } | Request::Shutdown | Request::GetState { .. } | Request::Values { .. }
        );
        if !conn.alive.load(Ordering::Acquire) {
            return Err(Error::HostDied { exit_code: wait_exit_code(&conn.process) });
        }
        let id = conn.next_id;
        conn.next_id += 1;
        let json = serde_json::to_vec(&RequestFrame { id, req: req.clone() }).map_err(|e| Error::Io(e.to_string()))?;
        if let Err(_e) = write_frame(&mut conn.writer, &json, bin) {
            return Err(Error::HostDied { exit_code: wait_exit_code(&conn.process) });
        }
        let deadline = Instant::now() + timeout;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let step = if pump { left.min(Duration::from_millis(1)) } else { left };
            match conn.replies.recv_timeout(step) {
                Ok((rid, rep, bin)) if rid == id => {
                    return match rep {
                        Reply::Error { message } => Err(Error::Plugin(message)),
                        r => Ok((r, bin)),
                    }
                }
                Ok(_) => continue, // a late reply to a call that timed out
                Err(RecvTimeoutError::Timeout) if pump && Instant::now() < deadline => {
                    win::pump_messages();
                    continue;
                }
                Err(RecvTimeoutError::Timeout) => {
                    let _ = conn.child.kill();
                    conn.alive.store(false, Ordering::Release);
                    return Err(Error::Timeout { what });
                }
                Err(RecvTimeoutError::Disconnected) => return Err(Error::HostDied { exit_code: wait_exit_code(&conn.process) }),
            }
        }
    }

    fn call(&self, req: &Request, bin: &[u8], what: &'static str) -> Result<(Reply, Vec<u8>)> {
        let t = if matches!(req, Request::Load { .. }) { self.opts.load_timeout } else { self.opts.call_timeout };
        let mut c = self.conn.lock().unwrap();
        Self::call_on(&mut c, req, bin, t, what)
    }

    pub fn is_alive(&self) -> bool {
        let c = self.conn.lock().unwrap();
        c.alive.load(Ordering::Acquire) && !win::process_exited(win::raw(&c.process))
    }

    pub fn pid(&self) -> u32 {
        self.conn.lock().unwrap().child.id()
    }

    fn generation(&self) -> u64 {
        self.conn.lock().unwrap().generation
    }

    fn process_handle(&self) -> Arc<OwnedHandle> {
        self.conn.lock().unwrap().process.clone()
    }

    /// Starts a new process when the one of generation `seen` is dead. Plugins sharing the
    /// process each call this; only the first one restarts it.
    fn respawn_if_dead(&self, seen: u64) -> Result<()> {
        let mut c = self.conn.lock().unwrap();
        if c.generation != seen {
            return Ok(());
        }
        if c.alive.load(Ordering::Acquire) && !win::process_exited(win::raw(&c.process)) {
            return Ok(());
        }
        let _ = c.child.kill();
        let next = Self::start(&self.opts, &self.job, self.notices_tx.clone(), self.log.clone(), c.generation + 1)?;
        *c = next;
        Ok(())
    }

    /// Notices from the host (latency changed, parameter list changed, editor resized, restart
    /// requested). Poll from the control thread.
    pub fn poll_notice(&self) -> Option<Notice> {
        let mut n = self.notices.lock().unwrap();
        n.stash.pop_front().or_else(|| n.rx.try_recv().ok())
    }

    /// The next notice for one plugin instance. Notices for other instances in this process stay
    /// queued for their own callers (plugins that share a host each poll their own).
    pub fn poll_notice_for(&self, inst: u32) -> Option<Notice> {
        let mut n = self.notices.lock().unwrap();
        while let Ok(x) = n.rx.try_recv() {
            n.stash.push_back(x);
        }
        let k = n.stash.iter().position(|x| notice_inst(x) == inst)?;
        n.stash.remove(k)
    }

    /// The last lines the host and its plugins wrote to stdout and stderr.
    pub fn log_tail(&self) -> Vec<String> {
        self.log.lock().unwrap().lines.iter().cloned().collect()
    }

    /// Kills the process (a hung plugin). Plugins in it report `Status::Dead`; `restart` them.
    pub fn kill(&self) {
        let mut c = self.conn.lock().unwrap();
        let _ = c.child.kill();
        let _ = c.child.wait();
        c.alive.store(false, Ordering::Release);
    }

    /// Test only: makes the host process crash now.
    pub fn test_crash(&self, inst: u32) {
        let _ = self.call(&Request::TestCrash { inst }, &[], "test crash");
    }
}

fn wait_exit_code(h: &OwnedHandle) -> Option<u32> {
    // the pipe can close a moment before the process is gone
    let _ = win::wait_any(&[win::raw(h)], Some(Duration::from_millis(500)));
    win::exit_code(win::raw(h))
}

impl Drop for HostProcess {
    fn drop(&mut self) {
        let mut c = self.conn.lock().unwrap();
        if c.alive.load(Ordering::Acquire) {
            let _ = Self::call_on(&mut c, &Request::Shutdown, &[], Duration::from_secs(5), "shutdown");
            if win::wait_any(&[win::raw(&c.process)], Some(Duration::from_secs(5))).is_none() {
                let _ = c.child.kill();
            }
        }
        let _ = c.child.wait();
    }
}

/// Control calls for a plugin whose `Plugin` is busy elsewhere (on an audio thread, say). It
/// talks to the same instance through the host's pipe, so it is safe to use while that thread
/// processes. It stays valid across `Plugin::restart` (same host object, same instance).
#[derive(Clone)]
pub struct Remote {
    host: Arc<HostProcess>,
    inst: u32,
}

impl Remote {
    pub fn host(&self) -> &Arc<HostProcess> {
        &self.host
    }
    pub fn instance_id(&self) -> u32 {
        self.inst
    }
    fn call(&self, req: Request, bin: &[u8], what: &'static str) -> Result<(Reply, Vec<u8>)> {
        self.host.call(&req, bin, what)
    }
    pub fn params(&self) -> Result<Vec<ParamInfo>> {
        match self.call(Request::Params { inst: self.inst }, &[], "params")? {
            (Reply::Params { params }, _) => Ok(params),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }
    /// (id, normalized value) of every parameter, in one round trip.
    pub fn values(&self) -> Result<Vec<(u32, f64)>> {
        match self.call(Request::Values { inst: self.inst }, &[], "values")? {
            (Reply::Values { values }, _) => Ok(values),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }
    pub fn get_param(&self, id: u32) -> Result<(f64, String)> {
        match self.call(Request::GetParam { inst: self.inst, id }, &[], "get param")? {
            (Reply::Value { value, text }, _) => Ok((value, text)),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }
    pub fn set_param(&self, id: u32, value: f64) -> Result<()> {
        self.call(Request::SetParam { inst: self.inst, id, value: value.clamp(0.0, 1.0) }, &[], "set param").map(|_| ())
    }
    pub fn param_text(&self, id: u32, value: f64) -> Result<String> {
        match self.call(Request::ParamText { inst: self.inst, id, value }, &[], "param text")? {
            (Reply::Text { text }, _) => Ok(text),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }
    pub fn save_state(&self) -> Result<Vec<u8>> {
        match self.call(Request::GetState { inst: self.inst }, &[], "get state")? {
            (Reply::State, bin) => Ok(bin),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }
    pub fn load_state(&self, state: &[u8]) -> Result<()> {
        self.call(Request::SetState { inst: self.inst }, state, "set state").map(|_| ())
    }
    pub fn query_latency(&self) -> Result<(u32, u32)> {
        match self.call(Request::Latency { inst: self.inst }, &[], "latency")? {
            (Reply::Latency { latency, tail }, _) => Ok((latency, tail)),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }
    /// See `Plugin::open_editor`. An editor opened here is not reopened by `Plugin::restart`.
    pub fn open_editor(&self, parent: u64, fit: EditorFit) -> Result<(u32, u32)> {
        match self.call(Request::OpenEditor { inst: self.inst, parent, fit }, &[], "open editor")? {
            (Reply::Editor { width, height }, _) => Ok((width, height)),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }
    /// Passes a new scale or monitor limit to the open editor. Returns its size.
    pub fn fit_editor(&self, fit: EditorFit) -> Result<(u32, u32)> {
        match self.call(Request::FitEditor { inst: self.inst, fit }, &[], "fit editor")? {
            (Reply::Editor { width, height }, _) => Ok((width, height)),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }
    pub fn close_editor(&self) -> Result<()> {
        self.call(Request::CloseEditor { inst: self.inst }, &[], "close editor").map(|_| ())
    }
    /// The next notice from the host for this instance.
    pub fn poll_notice(&self) -> Option<Notice> {
        self.host.poll_notice_for(self.inst)
    }
    /// Test only: the next process call in the host never returns.
    pub fn test_hang(&self) -> Result<()> {
        self.call(Request::TestHang { inst: self.inst }, &[], "test hang").map(|_| ())
    }
    /// Test only: crashes the host process.
    pub fn test_crash(&self) {
        self.host.test_crash(self.inst);
    }
}

/// What to load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginRef {
    pub format: Format,
    /// The VST3 bundle folder or .vst3 file, the .clap file, or `internal:<name>`.
    pub path: String,
    /// Which class or plugin in the file; None = the first one.
    pub class_id: Option<String>,
}

impl PluginRef {
    pub fn vst3(path: impl AsRef<Path>) -> PluginRef {
        PluginRef { format: Format::Vst3, path: path.as_ref().to_string_lossy().into_owned(), class_id: None }
    }
    pub fn clap(path: impl AsRef<Path>) -> PluginRef {
        PluginRef { format: Format::Clap, path: path.as_ref().to_string_lossy().into_owned(), class_id: None }
    }
    pub fn internal(name: &str) -> PluginRef {
        PluginRef { format: Format::Internal, path: format!("internal:{name}"), class_id: None }
    }
}

/// Settings for `prepare`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProcessSetup {
    pub sample_rate: f64,
    pub max_block: u32,
    /// Offline render: the plugin may use slower, better algorithms, and `Deadline::Offline`
    /// waits as long as it takes.
    pub offline: bool,
    /// Also activate the first aux input bus (sidechain).
    pub sidechain: bool,
    /// Also activate the plugin's other output buses.
    pub multi_out: bool,
}

/// How long `process` may wait for the host.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Deadline {
    /// Real time: give up after this long and output silence.
    Within(Duration),
    /// Offline render: wait until the block is done, up to `Plugin::offline_limit`.
    Offline,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EventKind {
    NoteOn { channel: u8, key: u8, velocity: f32, note_id: i32 },
    NoteOff { channel: u8, key: u8, velocity: f32, note_id: i32 },
    /// Set a parameter to a normalized value at this sample (automation).
    Param { id: u32, value: f64 },
    /// Channel pitch bend, -1..1. The plugin's own bend range applies.
    PitchBend { channel: u8, value: f32 },
    /// Control change (`cc` 0..127), value 0..1.
    Cc { channel: u8, cc: u8, value: f32 },
    /// Channel pressure (aftertouch), 0..1.
    ChannelPressure { channel: u8, value: f32 },
    /// Pressure of one note, 0..1. `note_id` -1 matches the key on the channel.
    PolyPressure { channel: u8, key: u8, note_id: i32, value: f32 },
    /// Per-note expression; the value is in the kind's units (see `NoteExpression`).
    NoteExpression { channel: u8, key: u8, note_id: i32, kind: NoteExpression, value: f32 },
}

/// Per-note expression kinds, as CLAP and VST3 define them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteExpression {
    /// Linear gain 0..4, 1 = no change.
    Volume,
    /// -1 (left) to 1 (right).
    Pan,
    /// Semitones, -120..120.
    Tuning,
    /// 0..1.
    Vibrato,
    /// 0..1.
    Expression,
    /// 0..1.
    Brightness,
}

impl NoteExpression {
    pub fn code(self) -> u32 {
        match self {
            NoteExpression::Volume => shm::expr::VOLUME,
            NoteExpression::Pan => shm::expr::PAN,
            NoteExpression::Tuning => shm::expr::TUNING,
            NoteExpression::Vibrato => shm::expr::VIBRATO,
            NoteExpression::Expression => shm::expr::EXPRESSION,
            NoteExpression::Brightness => shm::expr::BRIGHTNESS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Event {
    /// Sample offset in the block.
    pub offset: u32,
    pub kind: EventKind,
}

impl Event {
    pub fn note_on(offset: u32, key: u8, velocity: f32) -> Event {
        Event { offset, kind: EventKind::NoteOn { channel: 0, key, velocity, note_id: -1 } }
    }
    pub fn note_off(offset: u32, key: u8) -> Event {
        Event { offset, kind: EventKind::NoteOff { channel: 0, key, velocity: 0.0, note_id: -1 } }
    }
    pub fn param(offset: u32, id: u32, value: f64) -> Event {
        Event { offset, kind: EventKind::Param { id, value } }
    }
    fn to_shm(self) -> ShmEvent {
        match self.kind {
            EventKind::NoteOn { channel, key, velocity, note_id } => {
                ShmEvent { kind: shm::ev::NOTE_ON, offset: self.offset, channel: channel as u16, key: key as i16, note_id, value: velocity as f64, ..Default::default() }
            }
            EventKind::NoteOff { channel, key, velocity, note_id } => {
                ShmEvent { kind: shm::ev::NOTE_OFF, offset: self.offset, channel: channel as u16, key: key as i16, note_id, value: velocity as f64, ..Default::default() }
            }
            EventKind::Param { id, value } => ShmEvent { kind: shm::ev::PARAM, offset: self.offset, id, note_id: -1, value, ..Default::default() },
            EventKind::PitchBend { channel, value } => {
                ShmEvent { kind: shm::ev::PITCH_BEND, offset: self.offset, channel: channel as u16 & 15, key: -1, note_id: -1, value: finite(value, 0.0).clamp(-1.0, 1.0), ..Default::default() }
            }
            EventKind::Cc { channel, cc, value } => ShmEvent {
                kind: shm::ev::CC,
                offset: self.offset,
                id: cc as u32 & 127,
                channel: channel as u16 & 15,
                key: -1,
                note_id: -1,
                value: finite(value, 0.0).clamp(0.0, 1.0),
                ..Default::default()
            },
            EventKind::ChannelPressure { channel, value } => {
                ShmEvent { kind: shm::ev::CHANNEL_PRESSURE, offset: self.offset, channel: channel as u16 & 15, key: -1, note_id: -1, value: finite(value, 0.0).clamp(0.0, 1.0), ..Default::default() }
            }
            EventKind::PolyPressure { channel, key, note_id, value } => ShmEvent {
                kind: shm::ev::POLY_PRESSURE,
                offset: self.offset,
                channel: channel as u16 & 15,
                key: (key & 127) as i16,
                note_id,
                value: finite(value, 0.0).clamp(0.0, 1.0),
                ..Default::default()
            },
            EventKind::NoteExpression { channel, key, note_id, kind, value } => {
                let value = match kind {
                    NoteExpression::Volume => finite(value, 1.0).clamp(0.0, 4.0),
                    NoteExpression::Pan => finite(value, 0.0).clamp(-1.0, 1.0),
                    NoteExpression::Tuning => finite(value, 0.0).clamp(-120.0, 120.0),
                    _ => finite(value, 0.0).clamp(0.0, 1.0),
                };
                ShmEvent { kind: shm::ev::NOTE_EXPRESSION, offset: self.offset, id: kind.code(), channel: channel as u16 & 15, key: (key & 127) as i16, note_id, value, ..Default::default() }
            }
        }
    }
}

fn finite(v: f32, neutral: f64) -> f64 {
    if v.is_finite() {
        v as f64
    } else {
        neutral
    }
}

/// A parameter change made by the plugin (its editor, or its own processing).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ParamChange {
    /// The user grabbed a control (start of an automation recording pass for this parameter).
    Begin { id: u32 },
    Value { id: u32, value: f64, offset: u32 },
    End { id: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Output holds the plugin's audio for this block.
    Ok,
    /// The host didn't finish in time; output is silent. Events were kept for the next block.
    Missed,
    /// The host process is gone; output is silent. Call `restart` from a control thread.
    Dead,
    /// `prepare` hasn't run; output is silent.
    NotPrepared,
}

/// Running counts, all updated without locks on the audio thread.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    pub blocks: u64,
    pub missed: u64,
    pub dead: u64,
    /// Events dropped because the pending buffer was full during missed blocks.
    pub dropped_events: u64,
    /// Plugin parameter changes the host dropped because the ring was full.
    pub dropped_param_changes: u32,
    /// Last and worst round trip (client write to client read), in nanoseconds.
    pub last_round_trip_ns: u64,
    pub max_round_trip_ns: u64,
    /// Time spent in the plugin's own process call for the last block, in nanoseconds.
    pub last_plugin_ns: u64,
}

struct Prepared {
    setup: ProcessSetup,
    shm: Shm,
    req: OwnedHandle,
    done: OwnedHandle,
    buses: ActiveBuses,
}

/// A loaded plugin.
pub struct Plugin {
    host: Arc<HostProcess>,
    generation: u64,
    process_handle: Arc<OwnedHandle>,
    timer: OwnedHandle,
    inst: u32,
    plugin: PluginRef,
    info: PluginInfo,
    prepared: Option<Prepared>,
    latency: u32,
    tail: u32,
    pending: Vec<ShmEvent>,
    /// Sounding notes, one bit per key for each MIDI channel (for `reset`).
    held: [u128; 16],
    stats: Stats,
    dead: bool,
    last_state: Option<Vec<u8>>,
    editor_parent: Option<(u64, EditorFit)>,
    /// Hard limit for `Deadline::Offline`; a block taking longer counts as missed.
    pub offline_limit: Duration,
    /// Spin this long before sleeping on the done event (cuts wake-up latency for fast plugins).
    pub spin: Duration,
}

impl Plugin {
    /// Starts a host process just for this plugin and loads it (crash isolation per plugin).
    pub fn launch(opts: HostOptions, plugin: PluginRef) -> Result<Plugin> {
        let host = HostProcess::spawn(opts)?;
        Plugin::load(&host, plugin)
    }

    /// Loads a plugin into an existing host process (shared with other plugins).
    pub fn load(host: &Arc<HostProcess>, plugin: PluginRef) -> Result<Plugin> {
        let inst = host.next_inst.fetch_add(1, Ordering::Relaxed) as u32;
        let info = Self::load_into(host, inst, &plugin)?;
        Ok(Plugin {
            host: host.clone(),
            generation: host.generation(),
            process_handle: host.process_handle(),
            timer: win::hires_timer().map_err(io_err)?,
            inst,
            plugin,
            info,
            prepared: None,
            latency: 0,
            tail: 0,
            pending: Vec::with_capacity(shm::MAX_EVENTS),
            held: [0; 16],
            stats: Stats::default(),
            dead: false,
            last_state: None,
            editor_parent: None,
            offline_limit: Duration::from_secs(30),
            spin: Duration::from_micros(20),
        })
    }

    fn load_into(host: &HostProcess, inst: u32, p: &PluginRef) -> Result<PluginInfo> {
        match host.call(&Request::Load { inst, format: p.format, path: p.path.clone(), class_id: p.class_id.clone() }, &[], "load")? {
            (Reply::Loaded { info }, _) => Ok(info),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }

    pub fn info(&self) -> &PluginInfo {
        &self.info
    }
    pub fn plugin_ref(&self) -> &PluginRef {
        &self.plugin
    }
    pub fn host(&self) -> &Arc<HostProcess> {
        &self.host
    }
    pub fn instance_id(&self) -> u32 {
        self.inst
    }

    /// A handle for control calls to this instance from another thread.
    pub fn remote(&self) -> Remote {
        Remote { host: self.host.clone(), inst: self.inst }
    }

    /// (id, normalized value) of every parameter, in one round trip.
    pub fn values(&mut self) -> Result<Vec<(u32, f64)>> {
        match self.call(Request::Values { inst: self.inst }, &[], "values")? {
            (Reply::Values { values }, _) => Ok(values),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }

    /// Flat channel counts `process` expects (see `ActiveBuses`), once prepared.
    pub fn channels(&self) -> Option<(u32, u32)> {
        self.prepared.as_ref().map(|p| (p.buses.in_channels(), p.buses.out_channels()))
    }

    /// Activates the plugin for processing. Call again to change settings.
    pub fn prepare(&mut self, setup: ProcessSetup) -> Result<()> {
        self.prepared = None;
        let buses = ActiveBuses::new(&self.info, setup.sidechain, setup.multi_out);
        let base = format!(r"Local\{}", win::unique_name("blk"));
        let shm = Shm::create(&base, Layout::new(setup.max_block.max(1), buses.in_channels(), buses.out_channels())).map_err(io_err)?;
        let req = win::create_event(&format!("{base}-req")).map_err(io_err)?;
        let done = win::create_event(&format!("{base}-done")).map_err(io_err)?;
        let r = self.host.call(
            &Request::Prepare {
                inst: self.inst,
                sample_rate: setup.sample_rate,
                max_block: setup.max_block,
                offline: setup.offline,
                sidechain: setup.sidechain,
                multi_out: setup.multi_out,
                shm: base.clone(),
                req_event: format!("{base}-req"),
                done_event: format!("{base}-done"),
            },
            &[],
            "prepare",
        )?;
        match r {
            (Reply::Prepared { latency, tail }, _) => {
                self.latency = latency;
                self.tail = tail;
                self.prepared = Some(Prepared { setup, shm, req, done, buses });
                self.pending.clear();
                Ok(())
            }
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }

    /// Stops processing in the host. `process` outputs silence until the next `prepare`.
    pub fn release(&mut self) -> Result<()> {
        self.prepared = None;
        self.host.call(&Request::Release { inst: self.inst }, &[], "release").map(|_| ())
    }

    /// Processes one block. `inputs` and `outputs` hold one slice per flat channel (see
    /// `channels`); missing channels are treated as silence or ignored. Real-time safe.
    pub fn process(&mut self, inputs: &[&[f32]], outputs: &mut [&mut [f32]], events: &[Event], transport: &Transport, deadline: Deadline) -> Status {
        let frames = if outputs.is_empty() {
            inputs.iter().map(|i| i.len()).min().unwrap_or(0)
        } else {
            outputs.iter().map(|o| o.len()).min().unwrap_or(0)
        };
        let silence = |outputs: &mut [&mut [f32]]| {
            for o in outputs.iter_mut() {
                o.fill(0.0);
            }
        };
        for e in events {
            match e.kind {
                EventKind::NoteOn { channel, key, .. } if key < 128 => self.held[channel as usize & 15] |= 1u128 << key,
                EventKind::NoteOff { channel, key, .. } if key < 128 => self.held[channel as usize & 15] &= !(1u128 << key),
                _ => {}
            }
        }
        let Some(p) = self.prepared.as_ref() else {
            silence(outputs);
            return Status::NotPrepared;
        };
        if self.dead || win::process_exited(win::raw(&self.process_handle)) {
            if !self.dead {
                self.dead = true;
            }
            self.stats.dead += 1;
            silence(outputs);
            return Status::Dead;
        }
        let h = p.shm.header();
        let frames = frames.min(p.shm.layout().max_frames as usize);
        // the host still works on an earlier block we gave up on
        if h.done_seq.load(Ordering::Acquire) != h.req_seq.load(Ordering::Relaxed) {
            for e in events {
                if self.pending.len() < self.pending.capacity() {
                    let mut s = e.to_shm();
                    s.offset = 0;
                    self.pending.push(s);
                } else {
                    self.stats.dropped_events += 1;
                }
            }
            self.stats.missed += 1;
            silence(outputs);
            return Status::Missed;
        }
        let t0 = Instant::now();
        // inputs
        let ic = p.shm.layout().in_channels as usize;
        for ch in 0..ic {
            let dst = unsafe { std::slice::from_raw_parts_mut(p.shm.input_ptr(ch as u32), frames) };
            match inputs.get(ch) {
                Some(src) => {
                    let n = src.len().min(frames);
                    dst[..n].copy_from_slice(&src[..n]);
                    dst[n..].fill(0.0);
                }
                None => dst.fill(0.0),
            }
        }
        // events: the ones held from missed blocks first, then this block's, sorted by offset
        let evp = p.shm.events_ptr();
        let mut n = 0usize;
        for e in self.pending.iter().copied() {
            if n < shm::MAX_EVENTS {
                unsafe { evp.add(n).write(e) };
                n += 1;
            }
        }
        self.pending.clear();
        for e in events {
            if n < shm::MAX_EVENTS {
                let mut s = e.to_shm();
                s.offset = s.offset.min(frames.saturating_sub(1) as u32);
                unsafe { evp.add(n).write(s) };
                n += 1;
            } else {
                self.stats.dropped_events += 1;
            }
        }
        let evs = unsafe { std::slice::from_raw_parts_mut(evp, n) };
        // stable insertion sort: no allocation, blocks hold few events
        for i in 1..evs.len() {
            let mut j = i;
            while j > 0 && evs[j - 1].offset > evs[j].offset {
                evs.swap(j - 1, j);
                j -= 1;
            }
        }
        unsafe { *p.shm.transport() = *transport };
        h.frames.store(frames as u32, Ordering::Relaxed);
        h.n_events.store(n as u32, Ordering::Relaxed);
        let seq = h.req_seq.load(Ordering::Relaxed) + 1;
        h.req_seq.store(seq, Ordering::Release);
        win::set_event(win::raw(&p.req));

        let ok = Self::wait_done(h, seq, &p.done, &self.timer, &self.process_handle, deadline, self.spin, self.offline_limit, t0);
        match ok {
            WaitResult::Done => {
                let oc = p.shm.layout().out_channels as usize;
                for (ch, o) in outputs.iter_mut().enumerate() {
                    if ch < oc {
                        let src = unsafe { std::slice::from_raw_parts(p.shm.output_ptr(ch as u32), frames) };
                        let n = o.len().min(frames);
                        o[..n].copy_from_slice(&src[..n]);
                        o[n..].fill(0.0);
                    } else {
                        o.fill(0.0);
                    }
                }
                let rt = t0.elapsed().as_nanos() as u64;
                self.stats.blocks += 1;
                self.stats.last_round_trip_ns = rt;
                self.stats.max_round_trip_ns = self.stats.max_round_trip_ns.max(rt);
                self.stats.last_plugin_ns = h.host_ns.load(Ordering::Relaxed);
                self.latency = h.latency.load(Ordering::Relaxed);
                self.tail = h.tail.load(Ordering::Relaxed);
                Status::Ok
            }
            WaitResult::Late => {
                self.stats.missed += 1;
                silence(outputs);
                Status::Missed
            }
            WaitResult::Dead => {
                self.dead = true;
                self.stats.dead += 1;
                silence(outputs);
                Status::Dead
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn wait_done(h: &shm::Header, seq: u64, done: &OwnedHandle, timer: &OwnedHandle, process: &OwnedHandle, deadline: Deadline, spin: Duration, offline_limit: Duration, t0: Instant) -> WaitResult {
        let limit = match deadline {
            Deadline::Within(d) => d,
            Deadline::Offline => offline_limit,
        };
        let end = t0 + limit;
        // short spin: a fast plugin is often done before a sleep would even start
        let spin_end = t0 + spin.min(limit);
        while Instant::now() < spin_end {
            if h.done_seq.load(Ordering::Acquire) == seq {
                return WaitResult::Done;
            }
            std::hint::spin_loop();
        }
        let handles = [win::raw(done), win::raw(process), win::raw(timer)];
        loop {
            if h.done_seq.load(Ordering::Acquire) == seq {
                return WaitResult::Done;
            }
            let now = Instant::now();
            if now >= end {
                return WaitResult::Late;
            }
            win::arm_timer(win::raw(timer), end - now);
            match win::wait_any(&handles, None) {
                Some(0) => continue,
                Some(1) => {
                    return if h.done_seq.load(Ordering::Acquire) == seq { WaitResult::Done } else { WaitResult::Dead };
                }
                _ => continue, // timer: loop checks the clock
            }
        }
    }

    /// Clears the plugin's sound state before the next block and keeps its parameters: the
    /// plugin's own reset (VST3 `setProcessing` off and on, CLAP `reset`), plus a note-off for
    /// every note still sounding, since many plugins keep voices through their reset. Events
    /// held from missed blocks are dropped. Real-time safe.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.pending.push(ShmEvent { kind: shm::ev::RESET, offset: 0, note_id: -1, ..Default::default() });
        for (ch, bits) in self.held.iter_mut().enumerate() {
            let mut b = *bits;
            while b != 0 && self.pending.len() < self.pending.capacity() {
                let key = b.trailing_zeros();
                b &= b - 1;
                self.pending.push(ShmEvent { kind: shm::ev::NOTE_OFF, offset: 0, channel: ch as u16, key: key as i16, note_id: -1, value: 0.0, ..Default::default() });
            }
            *bits = 0;
        }
    }

    /// Plugin-side parameter changes since the last call, oldest first. Real-time safe.
    pub fn param_changes(&mut self, mut f: impl FnMut(ParamChange)) {
        let Some(p) = self.prepared.as_ref() else { return };
        while let Some(ShmParamChange { id, kind, offset, value, .. }) = p.shm.ring_pop() {
            f(match kind {
                shm::pc::BEGIN => ParamChange::Begin { id },
                shm::pc::END => ParamChange::End { id },
                _ => ParamChange::Value { id, value, offset },
            });
        }
        self.stats.dropped_param_changes = p.shm.header().ring_dropped.load(Ordering::Relaxed);
    }

    /// Latency in samples, as last reported. Real-time safe.
    pub fn latency(&self) -> u32 {
        self.latency
    }

    /// Tail in samples (u32::MAX = infinite). Real-time safe.
    pub fn tail(&self) -> u32 {
        self.tail
    }

    pub fn stats(&self) -> Stats {
        self.stats
    }

    /// False once the host process is gone. Real-time safe.
    pub fn is_alive(&self) -> bool {
        !self.dead && !win::process_exited(win::raw(&self.process_handle))
    }

    /// The host's exit code once it has died.
    pub fn exit_code(&self) -> Option<u32> {
        win::exit_code(win::raw(&self.process_handle))
    }

    /// After a crash: starts the host again (once for all plugins sharing it), loads the plugin,
    /// prepares it with the last settings and restores `state`, or the last state this client
    /// saved or loaded when `state` is None.
    pub fn restart(&mut self, state: Option<&[u8]>) -> Result<()> {
        self.host.respawn_if_dead(self.generation)?;
        self.generation = self.host.generation();
        self.process_handle = self.host.process_handle();
        self.dead = false;
        self.info = Self::load_into(&self.host, self.inst, &self.plugin)?;
        let state = state.map(|s| s.to_vec()).or_else(|| self.last_state.clone());
        if let Some(s) = &state {
            self.load_state(s)?;
        }
        if let Some(setup) = self.prepared.as_ref().map(|p| p.setup) {
            self.prepare(setup)?;
        }
        if let Some((parent, fit)) = self.editor_parent {
            self.open_editor(parent, fit)?;
        }
        Ok(())
    }

    fn call(&mut self, req: Request, bin: &[u8], what: &'static str) -> Result<(Reply, Vec<u8>)> {
        let r = self.host.call(&req, bin, what);
        if matches!(r, Err(Error::HostDied { .. }) | Err(Error::Timeout { .. })) {
            self.dead = true;
        }
        r
    }

    pub fn params(&mut self) -> Result<Vec<ParamInfo>> {
        match self.call(Request::Params { inst: self.inst }, &[], "params")? {
            (Reply::Params { params }, _) => Ok(params),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }

    /// The current normalized value and its display text.
    pub fn get_param(&mut self, id: u32) -> Result<(f64, String)> {
        match self.call(Request::GetParam { inst: self.inst, id }, &[], "get param")? {
            (Reply::Value { value, text }, _) => Ok((value, text)),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }

    /// Sets a parameter from the control thread (the editor and the processor both follow).
    /// For sample-accurate automation, send `Event::param` with `process` instead.
    pub fn set_param(&mut self, id: u32, value: f64) -> Result<()> {
        self.call(Request::SetParam { inst: self.inst, id, value: value.clamp(0.0, 1.0) }, &[], "set param").map(|_| ())
    }

    pub fn param_text(&mut self, id: u32, value: f64) -> Result<String> {
        match self.call(Request::ParamText { inst: self.inst, id, value }, &[], "param text")? {
            (Reply::Text { text }, _) => Ok(text),
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }

    /// The plugin's whole state as bytes for the song file.
    pub fn save_state(&mut self) -> Result<Vec<u8>> {
        match self.call(Request::GetState { inst: self.inst }, &[], "get state")? {
            (Reply::State, bin) => {
                self.last_state = Some(bin.clone());
                Ok(bin)
            }
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }

    pub fn load_state(&mut self, state: &[u8]) -> Result<()> {
        self.call(Request::SetState { inst: self.inst }, state, "set state")?;
        self.last_state = Some(state.to_vec());
        Ok(())
    }

    /// Asks the host for latency and tail now (`latency()` and `tail()` give the values seen
    /// while processing).
    pub fn query_latency(&mut self) -> Result<(u32, u32)> {
        match self.call(Request::Latency { inst: self.inst }, &[], "latency")? {
            (Reply::Latency { latency, tail }, _) => {
                self.latency = latency;
                self.tail = tail;
                Ok((latency, tail))
            }
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }

    /// Opens the plugin's editor inside `parent` (an app-owned HWND). Returns its size in
    /// pixels; size the parent to fit. Resizes arrive as `Notice::EditorResized`.
    /// Passes a new scale or monitor limit to the open editor. Returns its size.
    pub fn fit_editor(&mut self, fit: EditorFit) -> Result<(u32, u32)> {
        match self.call(Request::FitEditor { inst: self.inst, fit }, &[], "fit editor")? {
            (Reply::Editor { width, height }, _) => {
                if let Some(e) = self.editor_parent.as_mut() {
                    e.1 = fit;
                }
                Ok((width, height))
            }
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }

    pub fn open_editor(&mut self, parent: u64, fit: EditorFit) -> Result<(u32, u32)> {
        match self.call(Request::OpenEditor { inst: self.inst, parent, fit }, &[], "open editor")? {
            (Reply::Editor { width, height }, _) => {
                self.editor_parent = Some((parent, fit));
                Ok((width, height))
            }
            (r, _) => Err(Error::Io(format!("unexpected reply {r:?}"))),
        }
    }

    pub fn close_editor(&mut self) -> Result<()> {
        self.editor_parent = None;
        self.call(Request::CloseEditor { inst: self.inst }, &[], "close editor").map(|_| ())
    }

    /// Test only: the next process call in the host never returns.
    pub fn test_hang(&mut self) -> Result<()> {
        self.call(Request::TestHang { inst: self.inst }, &[], "test hang").map(|_| ())
    }

    /// Test only: crashes the host process.
    pub fn test_crash(&mut self) {
        self.host.test_crash(self.inst);
    }
}

enum WaitResult {
    Done,
    Late,
    Dead,
}

impl Drop for Plugin {
    fn drop(&mut self) {
        if self.is_alive() {
            let _ = self.host.call(&Request::Unload { inst: self.inst }, &[], "unload");
        }
    }
}
