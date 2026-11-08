//! The host process: serves one client over two pipes, keeps plugin instances, runs one audio
//! thread per prepared instance.
//!
//! The main thread is the plugins' UI thread: it runs a Win32 message loop (plugin editors need
//! it) and handles every control request, through a message-only window so requests are still
//! handled while a plugin runs a modal loop (menus, dialogs).

pub mod clap;
pub mod internal;
pub mod scan;
pub mod vst3;

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use plughost::protocol::*;
use plughost::shm::{self, Shm, ShmEvent, ShmParamChange, Transport};
use plughost::win;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub type HResult<T> = Result<T, String>;

/// Settings for activation, as the host sees them.
#[derive(Clone, Debug)]
pub struct Setup {
    pub sample_rate: f64,
    pub max_block: u32,
    pub offline: bool,
    pub buses: ActiveBuses,
}

/// The main-thread side of a loaded plugin.
pub trait Backend {
    fn info(&self) -> PluginInfo;
    fn params(&mut self) -> Vec<ParamInfo>;
    fn get_param(&mut self, id: u32) -> HResult<(f64, String)>;
    fn set_param(&mut self, id: u32, value: f64) -> HResult<()>;
    fn param_text(&mut self, id: u32, value: f64) -> HResult<String>;
    fn get_state(&mut self) -> HResult<Vec<u8>>;
    fn set_state(&mut self, state: &[u8]) -> HResult<()>;
    /// Activates and returns the audio-thread side.
    fn activate(&mut self, setup: &Setup) -> HResult<Box<dyn Processor>>;
    /// After the audio thread has stopped.
    fn deactivate(&mut self);
    /// (latency, tail) in samples; tail u32::MAX = infinite.
    fn latency(&mut self) -> (u32, u32);
    /// `fit`: the window's scale and the largest editor that fits its monitor.
    fn open_editor(&mut self, parent: isize, fit: EditorFit) -> HResult<(u32, u32)>;
    /// The open editor's window has a new scale or monitor limit. Returns the editor's size.
    fn fit_editor(&mut self, fit: EditorFit) -> HResult<(u32, u32)>;
    fn close_editor(&mut self);
    /// Main-thread housekeeping, about every 15 ms.
    fn idle(&mut self) {}
}

/// The audio-thread side of an active plugin.
pub trait Processor: Send {
    /// On the audio thread, before the first block.
    fn start(&mut self) {}
    /// Reads inputs from `shm`, writes outputs. False when the plugin reported an error.
    fn process(&mut self, shm: &Shm, frames: usize, events: &[ShmEvent], transport: &Transport) -> bool;
    /// On the audio thread, after the last block.
    fn stop(&mut self) {}
    /// On the audio thread, between blocks: hand queued parameter changes to the plugin without
    /// processing audio (VST3 allows a zero-sample process call for this).
    fn flush(&mut self) {}
}

/// State one instance shares between the main thread, the audio thread and plugin callbacks.
pub struct Shared {
    pub inst: u32,
    /// The current block (set while prepared): plugin-side parameter changes go into its ring.
    block: Mutex<Option<Arc<Shm>>>,
    /// Parameter edits from the editor or the client, for the processor (VST3 needs the host to
    /// pass them on).
    pub to_processor: Mutex<Vec<(u32, f64)>>,
    /// Values the processor changed or automation set, for the controller (main thread).
    pub to_controller: Mutex<Vec<(u32, f64)>>,
    /// Test hook: the next process call never returns.
    pub hang: AtomicBool,
    /// Set by the main thread to have the audio thread call `Processor::flush`.
    flush: AtomicBool,
    flushed: std::sync::atomic::AtomicU64,
    pub latency: AtomicU32,
    pub tail: AtomicU32,
}

impl Shared {
    pub fn new(inst: u32) -> Arc<Shared> {
        Arc::new(Shared {
            inst,
            block: Mutex::new(None),
            to_processor: Mutex::new(Vec::with_capacity(1024)),
            to_controller: Mutex::new(Vec::with_capacity(1024)),
            hang: AtomicBool::new(false),
            flush: AtomicBool::new(false),
            flushed: std::sync::atomic::AtomicU64::new(0),
            latency: AtomicU32::new(0),
            tail: AtomicU32::new(0),
        })
    }

    /// Reports a plugin-side parameter change to the client (main thread or plugin threads).
    pub fn report(&self, id: u32, kind: u32, value: f64) {
        if let Some(b) = self.block.lock().unwrap().as_ref() {
            b.ring_push(ShmParamChange { id, kind, offset: 0, _pad: 0, value });
        }
    }

    /// Audio thread: same, never blocks (drops and counts when the lock is busy).
    pub fn report_rt(&self, shm: &Shm, id: u32, offset: u32, value: f64) {
        self.report_rt_kind(shm, id, shm::pc::VALUE, offset, value);
    }

    /// Audio thread: a value, gesture begin or gesture end (`shm::pc`), never blocks.
    pub fn report_rt_kind(&self, shm: &Shm, id: u32, kind: u32, offset: u32, value: f64) {
        if let Ok(_g) = self.block.try_lock() {
            shm.ring_push(ShmParamChange { id, kind, offset, _pad: 0, value });
        } else {
            shm.header().ring_dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn set_latency(&self, latency: u32, tail: u32) {
        self.latency.store(latency, Ordering::Relaxed);
        self.tail.store(tail, Ordering::Relaxed);
        if let Some(b) = self.block.lock().unwrap().as_ref() {
            b.header().latency.store(latency, Ordering::Relaxed);
            b.header().tail.store(tail, Ordering::Relaxed);
        }
    }
}

/// A 0..1 value as a 7-bit MIDI data byte.
pub fn seven_bit(v: f64) -> u8 {
    (v * 127.0).round().clamp(0.0, 127.0) as u8
}

/// A -1..1 bend as the 14-bit MIDI value (8192 = centre).
pub fn bend_14(v: f64) -> u16 {
    (8192.0 + (v * 8192.0).round()).clamp(0.0, 16383.0) as u16
}

pub fn block_of(s: &Shared) -> Option<Arc<Shm>> {
    s.block.lock().unwrap().clone()
}

// ------------------------------------------------------------------ notices to the client

static MAIN_WINDOW: AtomicUsize = AtomicUsize::new(0);
const WM_WAKE: u32 = WM_APP + 1;

/// Wakes the main thread (safe from any thread).
pub fn wake_main() {
    let h = MAIN_WINDOW.load(Ordering::Acquire);
    if h != 0 {
        unsafe { PostMessageW(h as HWND, WM_WAKE, 0, 0) };
    }
}

static NOTICES: Mutex<Option<Sender<Notice>>> = Mutex::new(None);

/// Sends a notice to the client (safe from any thread).
pub fn notify(n: Notice) {
    if let Some(tx) = NOTICES.lock().unwrap().as_ref() {
        let _ = tx.send(n);
    }
    wake_main();
}

// ------------------------------------------------------------------ audio thread

struct AudioThread {
    quit: std::os::windows::io::OwnedHandle,
    /// The request event, to wake the thread for a flush.
    req: std::os::windows::io::OwnedHandle,
    join: Option<std::thread::JoinHandle<Box<dyn Processor>>>,
}

fn start_audio(mut proc: Box<dyn Processor>, shm: Arc<Shm>, req: String, done: String, shared: Arc<Shared>) -> HResult<AudioThread> {
    let req = win::open_event(&req).map_err(|e| format!("open request event: {e}"))?;
    let done = win::open_event(&done).map_err(|e| format!("open done event: {e}"))?;
    let quit = win::anon_event().map_err(|e| e.to_string())?;
    let quit2 = win::duplicate(win::raw(&quit)).map_err(|e| e.to_string())?;
    let req_main = win::duplicate(win::raw(&req)).map_err(|e| e.to_string())?;
    let join = std::thread::Builder::new()
        .name(format!("audio-{}", shared.inst))
        .spawn(move || {
            win::audio_thread_priority();
            proc.start();
            let h = shm.header();
            // what's done, not what's asked: the client may already have sent the first block
            let mut last = h.done_seq.load(Ordering::Acquire);
            let handles = [win::raw(&req), win::raw(&quit2)];
            loop {
                match win::wait_any(&handles, None) {
                    Some(0) => {}
                    _ => break,
                }
                if shared.flush.swap(false, Ordering::AcqRel) {
                    proc.flush();
                    shared.flushed.fetch_add(1, Ordering::Release);
                }
                let seq = h.req_seq.load(Ordering::Acquire);
                if seq == last {
                    continue;
                }
                if shared.hang.load(Ordering::Relaxed) {
                    // test hook: never finish this block
                    loop {
                        if win::wait_any(&[win::raw(&quit2)], Some(Duration::from_millis(50))).is_some() {
                            proc.stop();
                            return proc;
                        }
                    }
                }
                let frames = (h.frames.load(Ordering::Relaxed) as usize).min(shm.layout().max_frames as usize);
                let events = shm.events();
                let transport = unsafe { *shm.transport() };
                let t = Instant::now();
                let ok = proc.process(&shm, frames, events, &transport);
                h.host_ns.store(t.elapsed().as_nanos() as u64, Ordering::Relaxed);
                h.plugin_error.store(!ok as u32, Ordering::Relaxed);
                h.done_seq.store(seq, Ordering::Release);
                win::set_event(win::raw(&done));
                last = seq;
            }
            proc.stop();
            proc
        })
        .map_err(|e| e.to_string())?;
    Ok(AudioThread { quit, req: req_main, join: Some(join) })
}

impl AudioThread {
    /// Has the audio thread pass queued parameter changes to the plugin, so a state saved next
    /// includes them. Waits up to 500 ms (the thread may be busy with a block).
    fn flush(&self, shared: &Shared) {
        let before = shared.flushed.load(Ordering::Acquire);
        shared.flush.store(true, Ordering::Release);
        win::set_event(win::raw(&self.req));
        let end = Instant::now() + Duration::from_millis(500);
        while shared.flushed.load(Ordering::Acquire) == before && Instant::now() < end {
            std::thread::sleep(Duration::from_micros(200));
        }
    }

    /// Stops the thread. Err when it is stuck in the plugin (the thread is left behind).
    fn stop(mut self) -> HResult<()> {
        win::set_event(win::raw(&self.quit));
        let j = self.join.take().unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while !j.is_finished() {
            if Instant::now() > end {
                std::mem::forget(j);
                return Err("the plugin is stuck in its process call".into());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        j.join().map(|_| ()).map_err(|_| "the audio thread panicked".to_string())
    }
}

// ------------------------------------------------------------------ instances

struct Instance {
    backend: Box<dyn Backend>,
    shared: Arc<Shared>,
    audio: Option<AudioThread>,
    format: Format,
}

impl Instance {
    fn stop_audio(&mut self) -> HResult<()> {
        if let Some(a) = self.audio.take() {
            let r = a.stop();
            if r.is_ok() {
                self.backend.deactivate();
            }
            *self.shared.block.lock().unwrap() = None;
            return r;
        }
        Ok(())
    }
}

pub struct Host {
    instances: HashMap<u32, Instance>,
    test_hooks: bool,
    pub quit: bool,
}

impl Host {
    fn new(test_hooks: bool) -> Host {
        Host { instances: HashMap::new(), test_hooks, quit: false }
    }

    fn inst(&mut self, inst: u32) -> HResult<&mut Instance> {
        self.instances.get_mut(&inst).ok_or_else(|| format!("no plugin instance {inst}"))
    }

    fn handle(&mut self, req: Request, bin: Vec<u8>) -> (Reply, Vec<u8>) {
        match self.handle_inner(req, bin) {
            Ok(r) => r,
            Err(message) => (Reply::Error { message }, Vec::new()),
        }
    }

    fn handle_inner(&mut self, req: Request, bin: Vec<u8>) -> HResult<(Reply, Vec<u8>)> {
        let ok = |r: Reply| Ok((r, Vec::new()));
        match req {
            Request::Hello => ok(Reply::Hello { version: PROTOCOL_VERSION, pid: std::process::id() }),
            Request::Load { inst, format, path, class_id } => {
                if let Some(mut old) = self.instances.remove(&inst) {
                    let _ = old.stop_audio();
                }
                let shared = Shared::new(inst);
                let backend: Box<dyn Backend> = match format {
                    Format::Internal => internal::load(&path, shared.clone())?,
                    Format::Vst3 => Box::new(vst3::Vst3Plugin::load(&path, class_id.as_deref(), shared.clone())?),
                    Format::Clap => Box::new(clap::ClapPlugin::load(&path, class_id.as_deref(), shared.clone())?),
                };
                let info = backend.info();
                self.instances.insert(inst, Instance { backend, shared, audio: None, format });
                ok(Reply::Loaded { info })
            }
            Request::Unload { inst } => {
                if let Some(mut i) = self.instances.remove(&inst) {
                    i.backend.close_editor();
                    i.stop_audio()?;
                }
                ok(Reply::Ok)
            }
            Request::Prepare { inst, sample_rate, max_block, offline, sidechain, multi_out, shm, req_event, done_event } => {
                let i = self.inst(inst)?;
                i.stop_audio()?;
                let block = Arc::new(Shm::open(&shm).map_err(|e| format!("open shared memory: {e}"))?);
                let buses = ActiveBuses::new(&i.backend.info(), sidechain, multi_out);
                if block.layout().in_channels != buses.in_channels() || block.layout().out_channels != buses.out_channels() {
                    return Err("shared memory channel counts don't match the plugin's buses".into());
                }
                let setup = Setup { sample_rate, max_block, offline, buses };
                *i.shared.block.lock().unwrap() = Some(block.clone());
                let proc = match i.backend.activate(&setup) {
                    Ok(p) => p,
                    Err(e) => {
                        *i.shared.block.lock().unwrap() = None;
                        return Err(e);
                    }
                };
                let (latency, tail) = i.backend.latency();
                i.shared.set_latency(latency, tail);
                i.audio = Some(start_audio(proc, block, req_event, done_event, i.shared.clone())?);
                ok(Reply::Prepared { latency, tail })
            }
            Request::Release { inst } => {
                self.inst(inst)?.stop_audio()?;
                ok(Reply::Ok)
            }
            Request::Params { inst } => {
                let params = self.inst(inst)?.backend.params();
                ok(Reply::Params { params })
            }
            Request::GetParam { inst, id } => {
                let i = self.inst(inst)?;
                // CLAP plugins only see a value set while processing at the next block
                if let Some(a) = &i.audio {
                    if i.format == Format::Clap && !i.shared.to_processor.lock().unwrap().is_empty() {
                        a.flush(&i.shared);
                    }
                }
                let (value, text) = i.backend.get_param(id)?;
                ok(Reply::Value { value, text })
            }
            Request::Values { inst } => {
                let i = self.inst(inst)?;
                if let Some(a) = &i.audio {
                    if i.format == Format::Clap && !i.shared.to_processor.lock().unwrap().is_empty() {
                        a.flush(&i.shared);
                    }
                }
                let ids: Vec<u32> = i.backend.params().iter().map(|p| p.id).collect();
                let mut values = Vec::with_capacity(ids.len());
                for id in ids {
                    values.push((id, i.backend.get_param(id)?.0));
                }
                ok(Reply::Values { values })
            }
            Request::SetParam { inst, id, value } => {
                self.inst(inst)?.backend.set_param(id, value)?;
                ok(Reply::Ok)
            }
            Request::ParamText { inst, id, value } => {
                let text = self.inst(inst)?.backend.param_text(id, value)?;
                ok(Reply::Text { text })
            }
            Request::GetState { inst } => {
                let i = self.inst(inst)?;
                if let Some(a) = &i.audio {
                    if !i.shared.to_processor.lock().unwrap().is_empty() {
                        a.flush(&i.shared);
                    }
                }
                let s = i.backend.get_state()?;
                Ok((Reply::State, s))
            }
            Request::SetState { inst } => {
                self.inst(inst)?.backend.set_state(&bin)?;
                ok(Reply::Ok)
            }
            Request::OpenEditor { inst, parent, fit } => {
                let (width, height) = self.inst(inst)?.backend.open_editor(parent as isize, fit)?;
                ok(Reply::Editor { width, height })
            }
            Request::FitEditor { inst, fit } => {
                let (width, height) = self.inst(inst)?.backend.fit_editor(fit)?;
                ok(Reply::Editor { width, height })
            }
            Request::CloseEditor { inst } => {
                self.inst(inst)?.backend.close_editor();
                ok(Reply::Ok)
            }
            Request::Latency { inst } => {
                let i = self.inst(inst)?;
                let (latency, tail) = i.backend.latency();
                i.shared.set_latency(latency, tail);
                ok(Reply::Latency { latency, tail })
            }
            Request::TestCrash { inst } => {
                let hooks = self.test_hooks;
                let i = self.inst(inst)?;
                if !hooks && i.format != Format::Internal {
                    return Err("test hooks are off".into());
                }
                crash_now();
            }
            Request::TestHang { inst } => {
                let hooks = self.test_hooks;
                let i = self.inst(inst)?;
                if !hooks && i.format != Format::Internal {
                    return Err("test hooks are off".into());
                }
                i.shared.hang.store(true, Ordering::Relaxed);
                ok(Reply::Ok)
            }
            Request::Shutdown => {
                self.shutdown();
                ok(Reply::Ok)
            }
        }
    }

    fn shutdown(&mut self) {
        for (_, mut i) in self.instances.drain() {
            i.backend.close_editor();
            let _ = i.stop_audio();
        }
        self.quit = true;
    }

    fn idle(&mut self) {
        for i in self.instances.values_mut() {
            i.backend.idle();
        }
    }
}

/// A real access violation, like a broken plugin would cause.
pub fn crash_now() -> ! {
    unsafe {
        let p = 16usize as *mut u32;
        std::ptr::write_volatile(p, 1);
    }
    std::process::abort()
}

// ------------------------------------------------------------------ main loop

struct MainState {
    host: Host,
    requests: Receiver<(RequestFrame, Vec<u8>)>,
    notices: Receiver<Notice>,
    out: File,
}

thread_local! {
    static STATE: RefCell<Option<MainState>> = const { RefCell::new(None) };
}

fn pump_state() {
    STATE.with(|s| {
        // re-entered from inside a plugin call (its own message loop): the timer retries later
        let Ok(mut g) = s.try_borrow_mut() else { return };
        let Some(st) = g.as_mut() else { return };
        while let Ok((f, bin)) = st.requests.try_recv() {
            let (reply, rbin) = st.host.handle(f.req, bin);
            let json = serde_json::to_vec(&HostFrame { id: f.id, reply: Some(reply), notice: None }).unwrap();
            if write_frame(&mut st.out, &json, &rbin).is_err() {
                st.host.shutdown();
            }
            if st.host.quit {
                break;
            }
        }
        while let Ok(n) = st.notices.try_recv() {
            let json = serde_json::to_vec(&HostFrame { id: 0, reply: None, notice: Some(n) }).unwrap();
            let _ = write_frame(&mut st.out, &json, &[]);
        }
        if st.host.quit {
            unsafe { PostQuitMessage(0) };
        }
    });
}

fn idle_state() {
    STATE.with(|s| {
        let Ok(mut g) = s.try_borrow_mut() else { return };
        if let Some(st) = g.as_mut() {
            st.host.idle();
        }
    });
    pump_state();
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_WAKE => {
            pump_state();
            0
        }
        WM_TIMER => {
            idle_state();
            0
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

pub fn serve(base: &str, parent_pid: Option<u32>, test_hooks: bool) -> i32 {
    win::no_crash_dialogs();
    // a client that never connects: don't linger
    let connected = Arc::new(AtomicBool::new(false));
    {
        let connected = connected.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(20));
            if !connected.load(Ordering::Acquire) {
                std::process::exit(3);
            }
        });
    }
    if let Some(pid) = parent_pid {
        std::thread::spawn(move || unsafe {
            let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !h.is_null() {
                WaitForSingleObject(h, INFINITE);
                std::process::exit(0);
            }
        });
    }
    let inp = match win::pipe_server(&format!("{base}-in"), true) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("pipe: {e}");
            return 2;
        }
    };
    let out = match win::pipe_server(&format!("{base}-out"), false) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("pipe: {e}");
            return 2;
        }
    };
    connected.store(true, Ordering::Release);

    unsafe {
        windows_sys::Win32::System::Ole::OleInitialize(std::ptr::null_mut());
    }
    // message-only window for wake-ups and the idle timer
    let class = win::wide("MusicPlughostMain");
    let hwnd = unsafe {
        let hinst = windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(std::ptr::null());
        let wc = WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: hinst, lpszClassName: class.as_ptr(), ..std::mem::zeroed() };
        RegisterClassW(&wc);
        CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), hinst, std::ptr::null())
    };
    if hwnd.is_null() {
        eprintln!("can't create the main window");
        return 2;
    }
    MAIN_WINDOW.store(hwnd as usize, Ordering::Release);
    unsafe { SetTimer(hwnd, 1, 15, None) };

    let (rtx, rrx) = mpsc::channel();
    let (ntx, nrx) = mpsc::channel();
    *NOTICES.lock().unwrap() = Some(ntx);
    std::thread::Builder::new()
        .name("pipe-reader".into())
        .spawn(move || {
            let mut r = BufReader::with_capacity(1 << 16, inp);
            loop {
                match read_frame(&mut r) {
                    Ok(Some((json, bin))) => match serde_json::from_slice::<RequestFrame>(&json) {
                        Ok(f) => {
                            let _ = rtx.send((f, bin));
                        }
                        Err(e) => eprintln!("bad request: {e}"),
                    },
                    _ => {
                        // client gone
                        let _ = rtx.send((RequestFrame { id: 0, req: Request::Shutdown }, Vec::new()));
                        wake_main();
                        break;
                    }
                }
                wake_main();
            }
        })
        .unwrap();

    STATE.with(|s| *s.borrow_mut() = Some(MainState { host: Host::new(test_hooks), requests: rrx, notices: nrx, out }));
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    STATE.with(|s| {
        if let Ok(mut g) = s.try_borrow_mut() {
            if let Some(mut st) = g.take() {
                st.host.shutdown();
            }
        }
    });
    0
}
