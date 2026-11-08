//! CLAP plugins through clack-host.
//!
//! The client works in normalized 0..1 parameter values for every format. CLAP parameters are
//! plain values with a range, so this module converts: plain = min + v * (max - min), rounded
//! for stepped parameters.

use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use clack_extensions::audio_ports::*;
use clack_extensions::gui::*;
use clack_extensions::latency::*;
use clack_extensions::log::*;
use clack_extensions::note_ports::*;
use clack_extensions::params::{HostParams, HostParamsImplMainThread, HostParamsImplShared, ParamClearFlags, ParamInfoBuffer, ParamInfoFlags, ParamRescanFlags, PluginParams};
use clack_extensions::render::*;
use clack_extensions::state::*;
use clack_extensions::tail::*;
use clack_extensions::thread_check::*;
use clack_host::events::event_types::*;
use clack_host::events::io::{EventBuffer, InputEvents, OutputEvents, TryPushError};
use clack_host::events::spaces::CoreEventSpace;
use clack_host::events::{Match, Pckn, UnknownEvent};
use clack_host::prelude::*;
use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::events::*;
use clap_sys::fixedpoint::{CLAP_BEATTIME_FACTOR, CLAP_SECTIME_FACTOR};

use plughost::protocol::*;
use plughost::sizing::resize_to_fit;
use plughost::shm::{self, ev, Shm, ShmEvent, Transport};

use super::{bend_14, notify, seven_bit, wake_main, Backend, HResult, Processor, Setup, Shared};

thread_local! {
    static IS_MAIN: Cell<bool> = const { Cell::new(false) };
    static IS_AUDIO: Cell<bool> = const { Cell::new(false) };
}

/// Requests from plugin callbacks, handled on the main thread in `idle`.
#[derive(Default)]
struct Flags {
    callback: AtomicBool,
    restart: AtomicBool,
    flush: AtomicBool,
    rescan_params: AtomicBool,
    latency_changed: AtomicBool,
    tail_changed: AtomicBool,
    resize: Mutex<Option<(u32, u32)>>,
}

pub struct ClapHost;

pub struct HShared {
    flags: Arc<Flags>,
}

pub struct HMain<'a> {
    s: &'a HShared,
}

pub struct HAudio<'a> {
    s: &'a HShared,
}

impl HostHandlers for ClapHost {
    type Shared<'a> = HShared;
    type MainThread<'a> = HMain<'a>;
    type AudioProcessor<'a> = HAudio<'a>;

    fn declare_extensions(b: &mut HostExtensions<Self>, _s: &HShared) {
        b.register::<HostLog>()
            .register::<HostThreadCheck>()
            .register::<HostParams>()
            .register::<HostState>()
            .register::<HostLatency>()
            .register::<HostTail>()
            .register::<HostGui>()
            .register::<HostAudioPorts>()
            .register::<HostNotePorts>();
    }
}

impl<'a> SharedHandler<'a> for HShared {
    fn request_restart(&self) {
        self.flags.restart.store(true, Ordering::Release);
        wake_main();
    }
    fn request_process(&self) {
        // an active instance is always processing
    }
    fn request_callback(&self) {
        self.flags.callback.store(true, Ordering::Release);
        wake_main();
    }
}

impl HostLogImpl for HShared {
    fn log(&self, severity: LogSeverity, message: &str) {
        // goes to the client's log tail; plugins rarely log from the audio thread
        if !IS_AUDIO.with(|a| a.get()) {
            eprintln!("[plugin {severity}] {message}");
        }
    }
}

impl HostThreadCheckImpl for HShared {
    fn is_main_thread(&self) -> bool {
        IS_MAIN.with(|m| m.get())
    }
    fn is_audio_thread(&self) -> bool {
        IS_AUDIO.with(|a| a.get())
    }
}

impl HostParamsImplShared for HShared {
    fn request_flush(&self) {
        self.flags.flush.store(true, Ordering::Release);
        wake_main();
    }
}

impl HostGuiImpl for HShared {
    fn resize_hints_changed(&self) {}
    fn request_resize(&self, size: GuiSize) -> Result<(), HostError> {
        *self.flags.resize.lock().unwrap() = Some((size.width, size.height));
        wake_main();
        Ok(())
    }
    fn request_show(&self) -> Result<(), HostError> {
        Ok(())
    }
    fn request_hide(&self) -> Result<(), HostError> {
        Ok(())
    }
    fn closed(&self, _was_destroyed: bool) {}
}

impl<'a> MainThreadHandler<'a> for HMain<'a> {}

impl HostParamsImplMainThread for HMain<'_> {
    fn rescan(&self, _flags: ParamRescanFlags) {
        self.s.flags.rescan_params.store(true, Ordering::Release);
    }
    fn clear(&self, _param_id: ClapId, _flags: ParamClearFlags) {}
}

impl HostStateImpl for HMain<'_> {
    fn mark_dirty(&self) {}
}

impl HostLatencyImpl for HMain<'_> {
    fn changed(&self) {
        self.s.flags.latency_changed.store(true, Ordering::Release);
    }
}

impl HostAudioPortsImpl for HMain<'_> {
    fn is_rescan_flag_supported(&self, _flag: AudioPortRescanFlags) -> bool {
        true
    }
    fn rescan(&self, _flags: AudioPortRescanFlags) {
        self.s.flags.restart.store(true, Ordering::Release);
    }
}

impl HostNotePortsImpl for HMain<'_> {
    fn supported_dialects(&self) -> NoteDialects {
        NoteDialects::CLAP | NoteDialects::MIDI
    }
    fn rescan(&self, _flags: NotePortRescanFlags) {}
}

impl<'a> AudioProcessorHandler<'a> for HAudio<'a> {}

impl HostTailImpl for HAudio<'_> {
    fn changed(&mut self) {
        self.s.flags.tail_changed.store(true, Ordering::Release);
    }
}

// ------------------------------------------------------------------ parameter ranges

#[derive(Clone, Copy, Debug)]
struct Range {
    min: f64,
    max: f64,
    stepped: bool,
}

impl Range {
    fn plain(&self, v: f64) -> f64 {
        let p = self.min + v.clamp(0.0, 1.0) * (self.max - self.min);
        if self.stepped {
            p.round()
        } else {
            p
        }
    }
    fn norm(&self, p: f64) -> f64 {
        if self.max > self.min {
            ((p - self.min) / (self.max - self.min)).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

type Ranges = Arc<HashMap<u32, Range>>;

/// Output events the plugin sends: keeps parameter changes only, in preallocated space, and
/// refuses more than fit (never allocates on the audio thread).
struct ParamOut {
    /// (kind from shm::pc, id, offset, plain value)
    changes: Vec<(u32, u32, u32, f64)>,
}

impl ParamOut {
    fn new() -> ParamOut {
        ParamOut { changes: Vec::with_capacity(1024) }
    }
}

impl clack_host::events::io::OutputEventBuffer for ParamOut {
    fn try_push(&mut self, e: &UnknownEvent) -> Result<(), TryPushError> {
        let c = match e.as_core_event() {
            Some(CoreEventSpace::ParamValue(p)) => p.param_id().map(|id| (shm::pc::VALUE, id.get(), p.header().time(), p.value())),
            Some(CoreEventSpace::ParamGestureBegin(p)) => p.param_id().map(|id| (shm::pc::BEGIN, id.get(), p.header().time(), 0.0)),
            Some(CoreEventSpace::ParamGestureEnd(p)) => p.param_id().map(|id| (shm::pc::END, id.get(), p.header().time(), 0.0)),
            // notes and MIDI the plugin sends aren't passed on (yet)
            _ => return Ok(()),
        };
        if let Some(c) = c {
            if self.changes.len() == self.changes.capacity() {
                return Err(TryPushError::new());
            }
            self.changes.push(c);
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ the plugin

struct Port {
    info: BusInfo,
}

pub struct ClapPlugin {
    // the instance borrows nothing from the entry, but it must be dropped first
    instance: PluginInstance<ClapHost>,
    _entry: PluginEntry,
    shared: Arc<Shared>,
    flags: Arc<Flags>,
    info: PluginInfo,
    ins: Vec<Port>,
    outs: Vec<Port>,
    /// The first note input port, whether it wants MIDI instead of CLAP note events, and whether
    /// it takes MIDI at all (channel messages: pitch bend, CC, pressure).
    note_port: Option<(u16, bool, bool)>,
    params: Option<PluginParams>,
    state: Option<PluginState>,
    gui: Option<PluginGui>,
    latency: Option<PluginLatency>,
    tail: Option<PluginTail>,
    render: Option<PluginRender>,
    ranges: Ranges,
    editor_open: bool,
}

fn cstr_lossy(c: Option<&CStr>) -> String {
    c.map(|c| c.to_string_lossy().into_owned()).unwrap_or_default()
}

fn bytes_str(b: &[u8]) -> String {
    String::from_utf8_lossy(b).trim_end_matches('\0').to_string()
}

pub fn load_entry(path: &str) -> HResult<PluginEntry> {
    let p = std::path::Path::new(path);
    if !p.is_file() {
        return Err(format!("{path} is not a CLAP file"));
    }
    unsafe { PluginEntry::load(p) }.map_err(|e| format!("can't load {path}: {e}"))
}

pub struct Descriptor {
    pub id: String,
    pub name: String,
    pub vendor: String,
    pub version: String,
    pub features: Vec<String>,
}

pub fn descriptors(entry: &PluginEntry) -> Vec<Descriptor> {
    let Some(f) = entry.get_plugin_factory() else { return Vec::new() };
    f.plugin_descriptors()
        .filter_map(|d| {
            Some(Descriptor {
                id: d.id()?.to_string_lossy().into_owned(),
                name: cstr_lossy(d.name()),
                vendor: cstr_lossy(d.vendor()),
                version: cstr_lossy(d.version()),
                features: d.features().map(|f| f.to_string_lossy().into_owned()).collect(),
            })
        })
        .collect()
}

pub fn clap_version(entry: &PluginEntry) -> String {
    let v = entry.raw_entry().clap_version;
    format!("CLAP {}.{}.{}", v.major, v.minor, v.revision)
}

fn kind_of(features: &[String], has_audio_in: bool, has_note_in: bool) -> Kind {
    let has = |f: &str| features.iter().any(|x| x == f);
    if has("instrument") {
        Kind::Instrument
    } else if has("audio-effect") || has("analyzer") {
        Kind::Effect
    } else if has("note-effect") {
        Kind::Other
    } else if has_audio_in {
        Kind::Effect
    } else if has_note_in {
        Kind::Instrument
    } else {
        Kind::Other
    }
}

impl ClapPlugin {
    pub fn load(path: &str, class_id: Option<&str>, shared: Arc<Shared>) -> HResult<ClapPlugin> {
        IS_MAIN.with(|m| m.set(true));
        let entry = load_entry(path)?;
        let all = descriptors(&entry);
        let d = match class_id {
            Some(id) => all.iter().find(|d| d.id == id).ok_or_else(|| format!("no plugin {id} in {path}"))?,
            None => all.first().ok_or("no plugins in the file")?,
        };
        let host_info = HostInfo::new("Music", "Music", "", env!("CARGO_PKG_VERSION")).map_err(|e| e.to_string())?;
        let flags = Arc::new(Flags::default());
        let f2 = flags.clone();
        let id = CString::new(d.id.clone()).map_err(|e| e.to_string())?;
        let mut instance = PluginInstance::<ClapHost>::new(|_| HShared { flags: f2 }, |s| HMain { s }, &entry, &id, &host_info)
            .map_err(|e| format!("the plugin failed to start: {e}"))?;

        let h = instance.plugin_shared_handle();
        let params = h.get_extension::<PluginParams>();
        let state = h.get_extension::<PluginState>();
        let gui = h.get_extension::<PluginGui>();
        let latency = h.get_extension::<PluginLatency>();
        let tail = h.get_extension::<PluginTail>();
        let render = h.get_extension::<PluginRender>();
        let audio_ports = h.get_extension::<PluginAudioPorts>();
        let note_ports = h.get_extension::<PluginNotePorts>();

        let mut ins = Vec::new();
        let mut outs = Vec::new();
        let mut note_port = None;
        let has_editor;
        {
            let mh = instance.plugin_handle();
            if let Some(ap) = audio_ports {
                let mut buf = AudioPortInfoBuffer::new();
                for (is_input, list) in [(true, &mut ins), (false, &mut outs)] {
                    for i in 0..ap.count(&mh, is_input) {
                        if let Some(p) = ap.get(&mh, i, is_input, &mut buf) {
                            list.push(Port {
                                info: BusInfo { name: bytes_str(p.name), channels: p.channel_count, main: p.flags.contains(AudioPortFlags::IS_MAIN) },
                            });
                        }
                    }
                }
            }
            if let Some(np) = note_ports {
                let mut buf = NotePortInfoBuffer::new();
                if np.count(&mh, true) > 0 {
                    if let Some(p) = np.get(&mh, 0, true, &mut buf) {
                        let clap = p.supported_dialects.supports(NoteDialect::Clap);
                        let midi = p.supported_dialects.supports(NoteDialect::Midi);
                        if clap || midi {
                            note_port = Some((0u16, !clap, midi));
                        }
                    }
                }
            }
            has_editor = gui.is_some_and(|g| g.is_api_supported(&mh, GuiConfiguration { api_type: GuiApiType::WIN32, is_floating: false }));
        }
        let kind = kind_of(&d.features, ins.iter().any(|p| p.info.channels > 0), note_port.is_some());
        let info = PluginInfo {
            name: d.name.clone(),
            vendor: d.vendor.clone(),
            version: d.version.clone(),
            kind,
            class_id: d.id.clone(),
            inputs: ins.iter().map(|p| p.info.clone()).collect(),
            outputs: outs.iter().map(|p| p.info.clone()).collect(),
            has_editor,
        };
        let mut p = ClapPlugin {
            instance,
            _entry: entry,
            shared,
            flags,
            info,
            ins,
            outs,
            note_port,
            params,
            state,
            gui,
            latency,
            tail,
            render,
            ranges: Arc::new(HashMap::new()),
            editor_open: false,
        };
        p.ranges = Arc::new(p.read_ranges());
        Ok(p)
    }

    fn read_ranges(&mut self) -> HashMap<u32, Range> {
        let mut m = HashMap::new();
        let Some(pp) = self.params else { return m };
        let h = self.instance.plugin_handle();
        let mut buf = ParamInfoBuffer::new();
        for i in 0..pp.count(&h) {
            if let Some(p) = pp.get_info(&h, i, &mut buf) {
                m.insert(p.id.get(), Range { min: p.min_value, max: p.max_value, stepped: p.flags.contains(ParamInfoFlags::IS_STEPPED) });
            }
        }
        m
    }

    fn range(&self, id: u32) -> HResult<Range> {
        self.ranges.get(&id).copied().ok_or_else(|| format!("no parameter {id}"))
    }

    fn text(&mut self, id: u32, plain: f64) -> String {
        let Some(pp) = self.params else { return String::new() };
        let Some(cid) = ClapId::from_raw(id) else { return String::new() };
        let h = self.instance.plugin_handle();
        let mut buf = [0u8; 256];
        match pp.value_to_text(&h, cid, plain, &mut buf) {
            Ok(b) => String::from_utf8_lossy(b).into_owned(),
            Err(_) => format!("{plain}"),
        }
    }

    /// Passes parameter changes to an inactive plugin and reports what it sends back.
    fn flush_inactive(&mut self, input: &EventBuffer) {
        let Some(pp) = self.params else { return };
        let ranges = self.ranges.clone();
        let mut out = ParamOut::new();
        if let Some(mut h) = self.instance.inactive_plugin_handle() {
            pp.flush(&mut h, &InputEvents::from_buffer(input), &mut OutputEvents::from_buffer(&mut out));
        }
        for &(kind, id, _off, v) in &out.changes {
            let v = if kind == shm::pc::VALUE { ranges.get(&id).map(|r| r.norm(v)).unwrap_or(v) } else { 0.0 };
            self.shared.report(id, kind, v);
        }
    }
}

/// The editor's size after asking a resizable editor to fit inside `fit.max_size`.
fn fit_gui(g: PluginGui, h: &PluginMainThreadHandle, fit: EditorFit) -> (u32, u32) {
    let read = |h: &PluginMainThreadHandle| g.get_size(h).map(|s| (s.width, s.height)).unwrap_or((0, 0));
    let size = read(h);
    let Some(max) = fit.max_size else { return size };
    if (size.0 <= max.0 && size.1 <= max.1) || !g.can_resize(h) {
        return size;
    }
    resize_to_fit(
        size,
        max,
        |w, h2| g.adjust_size(h, GuiSize { width: w, height: h2 }).map(|s| (s.width, s.height)),
        |w, h2| {
            let _ = g.set_size(h, GuiSize { width: w, height: h2 });
            read(h)
        },
    )
}

impl Backend for ClapPlugin {
    fn info(&self) -> PluginInfo {
        self.info.clone()
    }

    fn params(&mut self) -> Vec<ParamInfo> {
        let Some(pp) = self.params else { return Vec::new() };
        let h = self.instance.plugin_handle();
        let mut buf = ParamInfoBuffer::new();
        let mut out = Vec::new();
        for i in 0..pp.count(&h) {
            let Some(p) = pp.get_info(&h, i, &mut buf) else { continue };
            let r = Range { min: p.min_value, max: p.max_value, stepped: p.flags.contains(ParamInfoFlags::IS_STEPPED) };
            let name = bytes_str(p.name);
            out.push(ParamInfo {
                id: p.id.get(),
                short_name: name.clone(),
                name,
                unit: String::new(),
                group: bytes_str(p.module),
                min: p.min_value,
                max: p.max_value,
                default: r.norm(p.default_value),
                steps: if r.stepped && p.max_value > p.min_value { (p.max_value - p.min_value).round() as u32 } else { 0 },
                automatable: p.flags.contains(ParamInfoFlags::IS_AUTOMATABLE),
                read_only: p.flags.contains(ParamInfoFlags::IS_READONLY),
                hidden: p.flags.contains(ParamInfoFlags::IS_HIDDEN),
                bypass: p.flags.contains(ParamInfoFlags::IS_BYPASS),
            });
        }
        out
    }

    fn get_param(&mut self, id: u32) -> HResult<(f64, String)> {
        let pp = self.params.ok_or("the plugin has no parameters")?;
        let r = self.range(id)?;
        let cid = ClapId::from_raw(id).ok_or("bad parameter id")?;
        let plain = {
            let h = self.instance.plugin_handle();
            pp.get_value(&h, cid).ok_or_else(|| format!("the plugin has no value for parameter {id}"))?
        };
        Ok((r.norm(plain), self.text(id, plain)))
    }

    fn set_param(&mut self, id: u32, value: f64) -> HResult<()> {
        self.params.ok_or("the plugin has no parameters")?;
        self.range(id)?;
        if self.instance.is_active() {
            self.shared.to_processor.lock().unwrap().push((id, value));
        } else {
            let r = self.range(id)?;
            let mut b = EventBuffer::with_capacity(1);
            b.push(&ParamValueEvent::new(0, ClapId::from_raw(id).ok_or("bad parameter id")?, Pckn::match_all(), r.plain(value)));
            self.flush_inactive(&b);
        }
        Ok(())
    }

    fn param_text(&mut self, id: u32, value: f64) -> HResult<String> {
        let r = self.range(id)?;
        Ok(self.text(id, r.plain(value)))
    }

    fn get_state(&mut self) -> HResult<Vec<u8>> {
        let st = self.state.ok_or("the plugin has no state")?;
        let mut out = Vec::new();
        let h = self.instance.plugin_handle();
        st.save(&h, &mut out).map_err(|_| "the plugin refused to save its state".to_string())?;
        Ok(out)
    }

    fn set_state(&mut self, state: &[u8]) -> HResult<()> {
        let st = self.state.ok_or("the plugin has no state")?;
        let h = self.instance.plugin_handle();
        let mut r = state;
        st.load(&h, &mut r).map_err(|_| "the plugin refused the state".to_string())
    }

    fn activate(&mut self, setup: &Setup) -> HResult<Box<dyn Processor>> {
        let block = super::block_of(&self.shared).ok_or("no shared memory")?;
        if let Some(r) = self.render {
            let h = self.instance.plugin_handle();
            let _ = r.set(&h, if setup.offline { RenderMode::Offline } else { RenderMode::Realtime });
        }
        let cfg = PluginAudioConfiguration { sample_rate: setup.sample_rate, min_frames_count: 1, max_frames_count: setup.max_block.max(1) };
        let stopped = self.instance.activate(|s, _| HAudio { s }, cfg).map_err(|e| format!("the plugin failed to activate: {e}"))?;
        let mut proc: PluginAudioProcessor<ClapHost> = stopped.into();
        let tail = match self.tail {
            Some(t) => match t.get(&proc.plugin_handle()) {
                TailLength::Finite(n) => n,
                TailLength::Infinite => u32::MAX,
            },
            None => 0,
        };
        self.shared.tail.store(tail, Ordering::Relaxed);
        Ok(Box::new(ClapProc::new(self, proc, setup, &block)))
    }

    fn deactivate(&mut self) {
        if self.instance.is_active() {
            let _ = self.instance.try_deactivate();
        }
    }

    fn latency(&mut self) -> (u32, u32) {
        let l = match self.latency {
            Some(l) if self.instance.is_active() => {
                let h = self.instance.plugin_handle();
                l.get(&h)
            }
            _ => 0,
        };
        // set at activation, updated by the audio side when the plugin reports a change
        (l, self.shared.tail.load(Ordering::Relaxed))
    }

    fn open_editor(&mut self, parent: isize, fit: EditorFit) -> HResult<(u32, u32)> {
        self.close_editor();
        let g = self.gui.ok_or("the plugin has no editor")?;
        let h = self.instance.plugin_handle();
        let cfg = GuiConfiguration { api_type: GuiApiType::WIN32, is_floating: false };
        if !g.is_api_supported(&h, cfg) {
            return Err("the plugin's editor doesn't support Windows".into());
        }
        g.create(&h, cfg).map_err(|_| "the plugin's editor failed to open".to_string())?;
        if let Some(s) = fit.scale {
            // a plugin that reads the scale from the window itself says no: that is fine
            let _ = g.set_scale(&h, s);
        }
        if unsafe { g.set_parent(&h, Window::from_win32_hwnd(parent as *mut std::ffi::c_void)) }.is_err() {
            g.destroy(&h);
            return Err("the plugin's editor failed to attach".into());
        }
        let size = fit_gui(g, &h, fit);
        let _ = g.show(&h);
        self.editor_open = true;
        Ok(size)
    }

    fn fit_editor(&mut self, fit: EditorFit) -> HResult<(u32, u32)> {
        if !self.editor_open {
            return Err("the plugin's editor isn't open".into());
        }
        let g = self.gui.ok_or("the plugin has no editor")?;
        let h = self.instance.plugin_handle();
        if let Some(s) = fit.scale {
            let _ = g.set_scale(&h, s);
        }
        Ok(fit_gui(g, &h, fit))
    }

    fn close_editor(&mut self) {
        if self.editor_open {
            if let Some(g) = self.gui {
                let h = self.instance.plugin_handle();
                let _ = g.hide(&h);
                g.destroy(&h);
            }
            self.editor_open = false;
        }
    }

    fn idle(&mut self) {
        let f = self.flags.clone();
        if f.callback.swap(false, Ordering::AcqRel) {
            self.instance.call_on_main_thread_callback();
        }
        if f.flush.swap(false, Ordering::AcqRel) && !self.instance.is_active() {
            self.flush_inactive(&EventBuffer::new());
        }
        if f.rescan_params.swap(false, Ordering::AcqRel) {
            if !self.instance.is_active() {
                self.ranges = Arc::new(self.read_ranges());
            }
            notify(Notice::ParamsChanged { inst: self.shared.inst });
        }
        if f.latency_changed.swap(false, Ordering::AcqRel) {
            let (l, t) = self.latency();
            self.shared.set_latency(l, t);
            notify(Notice::LatencyChanged { inst: self.shared.inst, latency: l });
        }
        if let Some((w, h)) = f.resize.lock().unwrap().take() {
            if self.editor_open {
                if let Some(g) = self.gui {
                    let ph = self.instance.plugin_handle();
                    let _ = g.set_size(&ph, GuiSize { width: w, height: h });
                }
                notify(Notice::EditorResized { inst: self.shared.inst, width: w, height: h });
            }
        }
        if f.restart.swap(false, Ordering::AcqRel) {
            notify(Notice::RestartRequested { inst: self.shared.inst });
        }
    }
}

impl Drop for ClapPlugin {
    fn drop(&mut self) {
        self.close_editor();
        self.deactivate();
    }
}

/// Pitch bend, CC or channel pressure as a MIDI 1.0 message.
fn channel_midi(e: &ShmEvent) -> Option<[u8; 3]> {
    let ch = e.channel as u8 & 0x0f;
    match e.kind {
        ev::PITCH_BEND => {
            let m = bend_14(e.value);
            Some([0xE0 | ch, (m & 0x7f) as u8, (m >> 7) as u8])
        }
        ev::CC => Some([0xB0 | ch, e.id as u8 & 0x7f, seven_bit(e.value)]),
        ev::CHANNEL_PRESSURE => Some([0xD0 | ch, seven_bit(e.value), 0]),
        _ => None,
    }
}

/// Poly pressure or a note expression as a CLAP note expression and its value.
fn clap_expression(e: &ShmEvent) -> Option<(NoteExpressionType, f64)> {
    use plughost::shm::expr;
    if e.kind == ev::POLY_PRESSURE {
        return Some((NoteExpressionType::Pressure, e.value));
    }
    Some(match e.id {
        expr::VOLUME => (NoteExpressionType::Volume, e.value),
        expr::PAN => (NoteExpressionType::Pan, (e.value + 1.0) * 0.5),
        expr::TUNING => (NoteExpressionType::Tuning, e.value),
        expr::VIBRATO => (NoteExpressionType::Vibrato, e.value),
        expr::EXPRESSION => (NoteExpressionType::Expression, e.value),
        expr::BRIGHTNESS => (NoteExpressionType::Brightness, e.value),
        _ => return None,
    })
}

// ------------------------------------------------------------------ the audio side

struct ClapProc {
    proc: PluginAudioProcessor<ClapHost>,
    shared: Arc<Shared>,
    flags: Arc<Flags>,
    params: Option<PluginParams>,
    tail: Option<PluginTail>,
    ranges: Ranges,
    note_port: Option<(u16, bool, bool)>,
    _in_ptrs: Vec<Vec<*mut f32>>,
    _out_ptrs: Vec<Vec<*mut f32>>,
    in_bufs: Vec<clap_audio_buffer>,
    out_bufs: Vec<clap_audio_buffer>,
    out_active: Vec<bool>,
    _scratch: Vec<f32>,
    out_channels: Vec<*mut f32>,
    events: EventBuffer,
    out: ParamOut,
    steady: u64,
    sr: f64,
}

unsafe impl Send for ClapProc {}

impl ClapProc {
    fn new(p: &ClapPlugin, proc: PluginAudioProcessor<ClapHost>, setup: &Setup, block: &Shm) -> ClapProc {
        let mf = setup.max_block.max(1) as usize;
        let inactive_ch: usize = p
            .ins
            .iter()
            .enumerate()
            .filter(|(i, _)| !setup.buses.inputs.iter().any(|b| b.0 == *i))
            .chain(p.outs.iter().enumerate().filter(|(i, _)| !setup.buses.outputs.iter().any(|b| b.0 == *i)))
            .map(|(_, b)| b.info.channels as usize)
            .sum();
        // ports the client didn't ask for still get valid (silent) memory: CLAP has no inactive ports
        let mut scratch = vec![0f32; inactive_ch * mf + 1];
        let mut next = 0usize;
        let mut take_scratch = || {
            let q = unsafe { scratch.as_mut_ptr().add(next * mf) };
            next += 1;
            q
        };
        let mut shm_in = 0u32;
        let mut in_ptrs = Vec::new();
        for (i, b) in p.ins.iter().enumerate() {
            let active = setup.buses.inputs.iter().any(|x| x.0 == i);
            in_ptrs.push(
                (0..b.info.channels)
                    .map(|_| {
                        if active {
                            let q = block.input_ptr(shm_in);
                            shm_in += 1;
                            q
                        } else {
                            take_scratch()
                        }
                    })
                    .collect::<Vec<_>>(),
            );
        }
        let mut shm_out = 0u32;
        let mut out_ptrs = Vec::new();
        let mut out_channels = Vec::new();
        for (i, b) in p.outs.iter().enumerate() {
            let active = setup.buses.outputs.iter().any(|x| x.0 == i);
            out_ptrs.push(
                (0..b.info.channels)
                    .map(|_| {
                        if active {
                            let q = block.output_ptr(shm_out);
                            shm_out += 1;
                            out_channels.push(q);
                            q
                        } else {
                            take_scratch()
                        }
                    })
                    .collect::<Vec<_>>(),
            );
        }
        let mk = |ptrs: &mut Vec<Vec<*mut f32>>| -> Vec<clap_audio_buffer> {
            ptrs.iter_mut()
                .map(|v| clap_audio_buffer { data32: v.as_mut_ptr(), data64: ptr::null_mut(), channel_count: v.len() as u32, latency: 0, constant_mask: 0 })
                .collect()
        };
        let in_bufs = mk(&mut in_ptrs);
        let out_bufs = mk(&mut out_ptrs);
        ClapProc {
            proc,
            shared: p.shared.clone(),
            flags: p.flags.clone(),
            params: p.params,
            tail: p.tail,
            ranges: p.ranges.clone(),
            note_port: p.note_port,
            _in_ptrs: in_ptrs,
            _out_ptrs: out_ptrs,
            in_bufs,
            out_bufs,
            out_active: (0..p.outs.len()).map(|i| setup.buses.outputs.iter().any(|b| b.0 == i)).collect(),
            _scratch: scratch,
            out_channels,
            events: EventBuffer::with_capacity(shm::MAX_EVENTS + 1024),
            out: ParamOut::new(),
            steady: 0,
            sr: setup.sample_rate,
        }
    }

    fn push_param(&mut self, offset: u32, id: u32, v: f64) {
        if self.events.len() as usize >= shm::MAX_EVENTS + 1024 {
            return;
        }
        let (Some(r), Some(cid)) = (self.ranges.get(&id), ClapId::from_raw(id)) else { return };
        self.events.push(&ParamValueEvent::new(offset, cid, Pckn::match_all(), r.plain(v)));
    }

    fn take_queued(&mut self) {
        let shared = self.shared.clone();
        let Ok(mut q) = shared.to_processor.try_lock() else { return };
        for &(id, v) in q.iter() {
            self.push_param(0, id, v);
        }
        q.clear();
    }

    /// Plugin-side parameter changes to the client.
    fn report_out(&mut self, shm: &Shm) {
        for &(kind, id, off, v) in &self.out.changes {
            let v = if kind == shm::pc::VALUE { self.ranges.get(&id).map(|r| r.norm(v)).unwrap_or(v) } else { 0.0 };
            self.shared.report_rt_kind(shm, id, kind, off, v);
        }
        self.out.changes.clear();
    }
}

impl Processor for ClapProc {
    fn start(&mut self) {
        IS_AUDIO.with(|a| a.set(true));
        let _ = self.proc.start_processing();
    }

    fn stop(&mut self) {
        let _ = self.proc.stop_processing();
    }

    fn flush(&mut self) {
        let Some(pp) = self.params else { return };
        self.events.clear();
        self.take_queued();
        if self.events.is_empty() {
            return;
        }
        self.out.changes.clear();
        pp.flush_active(&mut self.proc.plugin_handle(), &InputEvents::from_buffer(&self.events), &mut OutputEvents::from_buffer(&mut self.out));
        if let Some(b) = super::block_of(&self.shared) {
            self.report_out(&b);
        }
    }

    fn process(&mut self, shm: &Shm, frames: usize, events: &[ShmEvent], t: &Transport) -> bool {
        if shm::has_reset(events) {
            if let Ok(s) = self.proc.as_started_mut() {
                s.reset();
            }
            self.steady = 0;
        }
        self.events.clear();
        self.out.changes.clear();
        self.take_queued();
        for e in events {
            if self.events.len() as usize >= shm::MAX_EVENTS + 1024 {
                break;
            }
            match e.kind {
                ev::NOTE_ON | ev::NOTE_OFF => {
                    let Some((port, midi, _)) = self.note_port else { continue };
                    let on = e.kind == ev::NOTE_ON;
                    if e.key < 0 {
                        continue;
                    }
                    if midi {
                        let status = if on { 0x90u8 } else { 0x80u8 } | (e.channel as u8 & 0x0f);
                        let vel = ((e.value * 127.0).round() as i32).clamp(if on { 1 } else { 0 }, 127) as u8;
                        self.events.push(&MidiEvent::new(e.offset, port, [status, e.key as u8 & 0x7f, vel]));
                    } else {
                        let nid: Match<u32> = if e.note_id < 0 { Match::All } else { Match::Specific(e.note_id as u32) };
                        let pckn = Pckn::new(port, e.channel, e.key as u16, nid);
                        if on {
                            self.events.push(&NoteOnEvent::new(e.offset, pckn, e.value));
                        } else {
                            self.events.push(&NoteOffEvent::new(e.offset, pckn, e.value));
                        }
                    }
                }
                ev::PARAM => self.push_param(e.offset, e.id, e.value),
                // CLAP has no channel-wide bend, CC or pressure outside the MIDI dialect: a port
                // without MIDI gets none of them
                ev::PITCH_BEND | ev::CC | ev::CHANNEL_PRESSURE => {
                    let Some((port, _, true)) = self.note_port else { continue };
                    if let Some(data) = channel_midi(e) {
                        self.events.push(&MidiEvent::new(e.offset, port, data));
                    }
                }
                ev::POLY_PRESSURE | ev::NOTE_EXPRESSION => {
                    let Some((port, midi, has_midi)) = self.note_port else { continue };
                    if e.key < 0 {
                        continue;
                    }
                    if !midi {
                        let Some((kind, value)) = clap_expression(e) else { continue };
                        let nid: Match<u32> = if e.note_id < 0 { Match::All } else { Match::Specific(e.note_id as u32) };
                        let pckn = Pckn::new(port, e.channel, e.key as u16, nid);
                        self.events.push(&NoteExpressionEvent::new(e.offset, pckn, kind, value));
                    } else if has_midi && e.kind == ev::POLY_PRESSURE {
                        // a MIDI-only port: poly aftertouch; MIDI 1.0 has no other per-note values
                        self.events.push(&MidiEvent::new(e.offset, port, [0xA0 | (e.channel as u8 & 0x0f), e.key as u8 & 0x7f, seven_bit(e.value)]));
                    }
                }
                _ => {}
            }
        }
        // the plugin may need events in time order
        self.events.sort();

        for &c in &self.out_channels {
            unsafe { std::slice::from_raw_parts_mut(c, frames).fill(0.0) };
        }
        for b in self.out_bufs.iter_mut() {
            b.constant_mask = 0;
        }
        let mut flags = TRANSPORT_HAS_TEMPO_FLAGS;
        if t.playing != 0 {
            flags |= CLAP_TRANSPORT_IS_PLAYING;
        }
        let secs = t.sample_pos as f64 / self.sr;
        let raw = clap_event_transport {
            header: clap_event_header {
                size: std::mem::size_of::<clap_event_transport>() as u32,
                time: 0,
                space_id: CLAP_CORE_EVENT_SPACE_ID,
                type_: CLAP_EVENT_TRANSPORT,
                flags: 0,
            },
            flags,
            song_pos_beats: (t.beat_pos * CLAP_BEATTIME_FACTOR as f64).round() as i64,
            song_pos_seconds: (secs * CLAP_SECTIME_FACTOR as f64).round() as i64,
            tempo: t.tempo,
            tempo_inc: 0.0,
            loop_start_beats: 0,
            loop_end_beats: 0,
            loop_start_seconds: 0,
            loop_end_seconds: 0,
            bar_start: (t.bar_start * CLAP_BEATTIME_FACTOR as f64).round() as i64,
            bar_number: if t.ts_den > 0 && t.ts_num > 0 { (t.bar_start / (t.ts_num as f64 * 4.0 / t.ts_den as f64)).round() as i32 } else { 0 },
            tsig_num: t.ts_num as u16,
            tsig_denom: t.ts_den as u16,
        };
        let transport = TransportEvent::from_raw(&raw);
        let ok = {
            let Ok(started) = self.proc.as_started_mut() else { return false };
            let inputs = unsafe { InputAudioBuffers::from_raw_buffers(&self.in_bufs, frames as u32) };
            let mut outputs = unsafe { OutputAudioBuffers::from_raw_buffers(&mut self.out_bufs, frames as u32) };
            let input_events = InputEvents::from_buffer(&self.events);
            let mut output_events = OutputEvents::from_buffer(&mut self.out);
            started.process(&inputs, &mut outputs, &input_events, &mut output_events, Some(self.steady), Some(&transport)).is_ok()
        };
        self.steady += frames as u64;
        // a channel the plugin flags constant holds one value
        let mut ch = 0usize;
        for (bi, b) in self.out_bufs.iter().enumerate() {
            if !self.out_active[bi] {
                continue;
            }
            for c in 0..b.channel_count as usize {
                if c < 64 && b.constant_mask & (1u64 << c) != 0 && ch < self.out_channels.len() && frames > 0 {
                    let s = unsafe { std::slice::from_raw_parts_mut(self.out_channels[ch], frames) };
                    let v = s[0];
                    s.fill(v);
                }
                ch += 1;
            }
        }
        self.report_out(shm);
        if self.flags.tail_changed.swap(false, Ordering::AcqRel) {
            if let Some(tl) = self.tail {
                let n = match tl.get(&self.proc.plugin_handle()) {
                    TailLength::Finite(n) => n,
                    TailLength::Infinite => u32::MAX,
                };
                self.shared.tail.store(n, Ordering::Relaxed);
                shm.header().tail.store(n, Ordering::Relaxed);
            }
        }
        ok
    }
}

const TRANSPORT_HAS_TEMPO_FLAGS: u32 = CLAP_TRANSPORT_HAS_TEMPO | CLAP_TRANSPORT_HAS_BEATS_TIMELINE | CLAP_TRANSPORT_HAS_SECONDS_TIMELINE | CLAP_TRANSPORT_HAS_TIME_SIGNATURE;

#[cfg(test)]
mod tests {
    use super::*;

    fn e(kind: u32, channel: u16, id: u32, value: f64) -> ShmEvent {
        ShmEvent { kind, channel, id, key: 60, note_id: 5, value, ..Default::default() }
    }

    #[test]
    fn channel_messages_become_midi_bytes() {
        assert_eq!(channel_midi(&e(ev::PITCH_BEND, 2, 0, 0.0)), Some([0xE2, 0x00, 0x40]));
        assert_eq!(channel_midi(&e(ev::PITCH_BEND, 0, 0, 1.0)), Some([0xE0, 0x7f, 0x7f]));
        assert_eq!(channel_midi(&e(ev::PITCH_BEND, 0, 0, -1.0)), Some([0xE0, 0x00, 0x00]));
        assert_eq!(channel_midi(&e(ev::CC, 15, 64, 1.0)), Some([0xBF, 64, 127]));
        assert_eq!(channel_midi(&e(ev::CC, 0, 1, 0.5)), Some([0xB0, 1, 64]));
        assert_eq!(channel_midi(&e(ev::CHANNEL_PRESSURE, 1, 0, 0.25)), Some([0xD1, 32, 0]));
        assert_eq!(channel_midi(&e(ev::NOTE_ON, 0, 0, 1.0)), None);
    }

    #[test]
    fn note_values_become_clap_expressions() {
        use plughost::shm::expr;
        assert_eq!(clap_expression(&e(ev::POLY_PRESSURE, 0, 0, 0.7)), Some((NoteExpressionType::Pressure, 0.7)));
        assert_eq!(clap_expression(&e(ev::NOTE_EXPRESSION, 0, expr::PAN, -1.0)), Some((NoteExpressionType::Pan, 0.0)));
        assert_eq!(clap_expression(&e(ev::NOTE_EXPRESSION, 0, expr::PAN, 0.0)), Some((NoteExpressionType::Pan, 0.5)));
        assert_eq!(clap_expression(&e(ev::NOTE_EXPRESSION, 0, expr::TUNING, -12.5)), Some((NoteExpressionType::Tuning, -12.5)));
        assert_eq!(clap_expression(&e(ev::NOTE_EXPRESSION, 0, expr::VOLUME, 2.0)), Some((NoteExpressionType::Volume, 2.0)));
        assert_eq!(clap_expression(&e(ev::NOTE_EXPRESSION, 0, 99, 2.0)), None);
    }
}
