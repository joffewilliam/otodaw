//! VST3 hosting through the `vst3` crate (bindings generated from the VST3 SDK 3.8, MIT).

use std::cell::{Cell, RefCell, UnsafeCell};
use std::collections::HashMap;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::ptr;
use std::rc::Rc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, Mutex};

use plughost::protocol::{BusInfo as PBus, EditorFit, Kind, Notice, ParamInfo, PluginInfo};
use plughost::sizing::resize_to_fit;
use vst3::Steinberg::Vst::IAttributeList_::AttrID;
use plughost::shm::{self, ev, Shm, ShmEvent, Transport};
use plughost::win::wide;
use vst3::Steinberg::Vst::*;
use vst3::Steinberg::*;
use vst3::{Class, ComPtr, ComWrapper, Interface};
use windows_sys::Win32::Foundation::HMODULE;
use windows_sys::Win32::System::LibraryLoader::*;

use super::{bend_14, notify, Backend, HResult, Processor, Setup, Shared};

const AUDIO_MODULE_CLASS: &str = "Audio Module Class";

// ------------------------------------------------------------------ strings

fn cstr(b: &[c_char]) -> String {
    let bytes: Vec<u8> = b.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn wstr(b: &[TChar]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}

fn copy_wstring(src: &str, dst: &mut [TChar]) {
    let mut n = 0;
    for (d, s) in dst.iter_mut().zip(src.encode_utf16()) {
        *d = s;
        n += 1;
    }
    let last = dst.len() - 1;
    dst[n.min(last)] = 0;
}

pub fn tuid_hex(t: &TUID) -> String {
    t.iter().map(|&b| format!("{:02X}", b as u8)).collect()
}

fn same_iid(t: *const TUID, iid: &[u8; 16]) -> bool {
    if t.is_null() {
        return false;
    }
    let t = unsafe { &*t };
    t.iter().zip(iid.iter()).all(|(&a, &b)| a as u8 == b)
}

// ------------------------------------------------------------------ module loading

pub struct Module {
    _lib: HMODULE,
    pub factory: ComPtr<IPluginFactory>,
}

thread_local! {
    // Modules stay loaded for the life of the process: unloading plugin DLLs is a common source
    // of crashes, and a host process is cheap to restart.
    static MODULES: RefCell<HashMap<PathBuf, Rc<Module>>> = RefCell::new(HashMap::new());
}

/// The DLL inside a bundle folder (`X.vst3/Contents/x86_64-win/X.vst3`), or the path itself for
/// a single-file plugin.
pub fn dll_path(path: &Path) -> HResult<PathBuf> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if !path.is_dir() {
        return Err(format!("{} does not exist", path.display()));
    }
    let arch = path.join("Contents").join("x86_64-win");
    let same = arch.join(path.file_name().unwrap_or_default());
    if same.is_file() {
        return Ok(same);
    }
    let found = std::fs::read_dir(&arch)
        .ok()
        .and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.extension().map(|e| e.eq_ignore_ascii_case("vst3")).unwrap_or(false) && p.is_file()));
    found.ok_or_else(|| format!("{} has no 64-bit Windows binary", path.display()))
}

pub fn load_module(path: &Path) -> HResult<Rc<Module>> {
    let dll = dll_path(path)?;
    let key = dll.canonicalize().unwrap_or(dll.clone());
    if let Some(m) = MODULES.with(|m| m.borrow().get(&key).cloned()) {
        return Ok(m);
    }
    let w = wide(&dll);
    let lib = unsafe { LoadLibraryExW(w.as_ptr(), ptr::null_mut(), LOAD_WITH_ALTERED_SEARCH_PATH) };
    if lib.is_null() {
        return Err(format!("can't load {}: {}", dll.display(), std::io::Error::last_os_error()));
    }
    unsafe {
        if let Some(init) = GetProcAddress(lib, c"InitDll".as_ptr() as *const u8) {
            let init: unsafe extern "system" fn() -> bool = std::mem::transmute(init);
            if !init() {
                return Err("the plugin's InitDll failed".into());
            }
        }
        let Some(gpf) = GetProcAddress(lib, c"GetPluginFactory".as_ptr() as *const u8) else {
            return Err(format!("{} is not a VST3 plugin (no GetPluginFactory)", dll.display()));
        };
        let gpf: unsafe extern "system" fn() -> *mut IPluginFactory = std::mem::transmute(gpf);
        let Some(factory) = ComPtr::from_raw(gpf()) else {
            return Err("the plugin returned no factory".into());
        };
        let m = Rc::new(Module { _lib: lib, factory });
        MODULES.with(|ms| ms.borrow_mut().insert(key, m.clone()));
        Ok(m)
    }
}

#[derive(Debug, Clone)]
pub struct ClassInfo {
    pub cid: TUID,
    pub name: String,
    pub category: String,
    pub sub_categories: String,
    pub vendor: String,
    pub version: String,
    pub sdk_version: String,
}

pub fn classes(m: &Module) -> Vec<ClassInfo> {
    let f = &m.factory;
    let mut out = Vec::new();
    unsafe {
        let mut fi: PFactoryInfo = std::mem::zeroed();
        let fvendor = if f.getFactoryInfo(&mut fi) == kResultOk { cstr(&fi.vendor) } else { String::new() };
        let f2 = f.cast::<IPluginFactory2>();
        for i in 0..f.countClasses() {
            if let Some(f2) = &f2 {
                let mut ci: PClassInfo2 = std::mem::zeroed();
                if f2.getClassInfo2(i, &mut ci) == kResultOk {
                    let vendor = cstr(&ci.vendor);
                    out.push(ClassInfo {
                        cid: ci.cid,
                        name: cstr(&ci.name),
                        category: cstr(&ci.category),
                        sub_categories: cstr(&ci.subCategories),
                        vendor: if vendor.is_empty() { fvendor.clone() } else { vendor },
                        version: cstr(&ci.version),
                        sdk_version: cstr(&ci.sdkVersion),
                    });
                    continue;
                }
            }
            let mut ci: PClassInfo = std::mem::zeroed();
            if f.getClassInfo(i, &mut ci) == kResultOk {
                out.push(ClassInfo {
                    cid: ci.cid,
                    name: cstr(&ci.name),
                    category: cstr(&ci.category),
                    sub_categories: String::new(),
                    vendor: fvendor.clone(),
                    version: String::new(),
                    sdk_version: String::new(),
                });
            }
        }
    }
    out
}

// ------------------------------------------------------------------ host-side COM objects

pub struct HostApp;

impl Class for HostApp {
    type Interfaces = (IHostApplication,);
}

impl IHostApplicationTrait for HostApp {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        if name.is_null() {
            return kInvalidArgument;
        }
        copy_wstring("Music", &mut *name);
        kResultOk
    }

    unsafe fn createInstance(&self, cid: *mut TUID, iid: *mut TUID, obj: *mut *mut c_void) -> tresult {
        if obj.is_null() {
            return kInvalidArgument;
        }
        *obj = ptr::null_mut();
        let want = |i: &[u8; 16]| same_iid(cid, i) || same_iid(iid, i);
        if want(&IMessage::IID) {
            let m = ComWrapper::new(HostMessage { id: Mutex::new(None), attrs: ComWrapper::new(AttrList::default()) });
            *obj = m.to_com_ptr::<IMessage>().unwrap().into_raw() as *mut c_void;
            return kResultOk;
        }
        if want(&IAttributeList::IID) {
            let a = ComWrapper::new(AttrList::default());
            *obj = a.to_com_ptr::<IAttributeList>().unwrap().into_raw() as *mut c_void;
            return kResultOk;
        }
        kNoInterface
    }
}

struct HostMessage {
    id: Mutex<Option<CString>>,
    attrs: ComWrapper<AttrList>,
}

impl Class for HostMessage {
    type Interfaces = (IMessage,);
}

impl IMessageTrait for HostMessage {
    unsafe fn getMessageID(&self) -> FIDString {
        self.id.lock().unwrap().as_ref().map(|c| c.as_ptr()).unwrap_or(ptr::null())
    }
    unsafe fn setMessageID(&self, id: FIDString) {
        *self.id.lock().unwrap() = if id.is_null() { None } else { Some(CStr::from_ptr(id).to_owned()) };
    }
    unsafe fn getAttributes(&self) -> *mut IAttributeList {
        // not add-ref'd: the message keeps it
        self.attrs.as_com_ref::<IAttributeList>().unwrap().as_ptr()
    }
}

enum Attr {
    Int(i64),
    Float(f64),
    Str(Vec<u16>),
    Bin(Vec<u8>),
}

#[derive(Default)]
struct AttrList {
    map: Mutex<HashMap<String, Attr>>,
}

impl Class for AttrList {
    type Interfaces = (IAttributeList,);
}

unsafe fn attr_key(id: AttrID) -> Option<String> {
    if id.is_null() {
        None
    } else {
        Some(CStr::from_ptr(id).to_string_lossy().into_owned())
    }
}

impl IAttributeListTrait for AttrList {
    unsafe fn setInt(&self, id: AttrID, value: int64) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        self.map.lock().unwrap().insert(k, Attr::Int(value));
        kResultOk
    }
    unsafe fn getInt(&self, id: AttrID, value: *mut int64) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        match self.map.lock().unwrap().get(&k) {
            Some(Attr::Int(v)) if !value.is_null() => {
                *value = *v;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn setFloat(&self, id: AttrID, value: f64) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        self.map.lock().unwrap().insert(k, Attr::Float(value));
        kResultOk
    }
    unsafe fn getFloat(&self, id: AttrID, value: *mut f64) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        match self.map.lock().unwrap().get(&k) {
            Some(Attr::Float(v)) if !value.is_null() => {
                *value = *v;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn setString(&self, id: AttrID, string: *const TChar) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        if string.is_null() {
            return kInvalidArgument;
        }
        let mut n = 0;
        while *string.add(n) != 0 {
            n += 1;
        }
        let v = std::slice::from_raw_parts(string, n).to_vec();
        self.map.lock().unwrap().insert(k, Attr::Str(v));
        kResultOk
    }
    unsafe fn getString(&self, id: AttrID, string: *mut TChar, size_in_bytes: uint32) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        match self.map.lock().unwrap().get(&k) {
            Some(Attr::Str(v)) if !string.is_null() && size_in_bytes >= 2 => {
                let cap = size_in_bytes as usize / 2 - 1;
                let n = v.len().min(cap);
                ptr::copy_nonoverlapping(v.as_ptr(), string, n);
                *string.add(n) = 0;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn setBinary(&self, id: AttrID, data: *const c_void, size_in_bytes: uint32) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        let v = if data.is_null() { Vec::new() } else { std::slice::from_raw_parts(data as *const u8, size_in_bytes as usize).to_vec() };
        self.map.lock().unwrap().insert(k, Attr::Bin(v));
        kResultOk
    }
    unsafe fn getBinary(&self, id: AttrID, data: *mut *const c_void, size_in_bytes: *mut uint32) -> tresult {
        let Some(k) = attr_key(id) else { return kInvalidArgument };
        match self.map.lock().unwrap().get(&k) {
            Some(Attr::Bin(v)) if !data.is_null() && !size_in_bytes.is_null() => {
                // the bytes live as long as the attribute does
                *data = v.as_ptr() as *const c_void;
                *size_in_bytes = v.len() as u32;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
}

/// Receives the controller's edits (editor knob moves) and restart requests.
struct ComponentHandler {
    shared: Arc<Shared>,
    restart: Arc<AtomicI32>,
}

impl Class for ComponentHandler {
    type Interfaces = (IComponentHandler,);
}

impl IComponentHandlerTrait for ComponentHandler {
    unsafe fn beginEdit(&self, id: ParamID) -> tresult {
        self.shared.report(id, shm::pc::BEGIN, 0.0);
        kResultOk
    }
    unsafe fn performEdit(&self, id: ParamID, value: ParamValue) -> tresult {
        self.shared.report(id, shm::pc::VALUE, value);
        self.shared.to_processor.lock().unwrap().push((id, value));
        kResultOk
    }
    unsafe fn endEdit(&self, id: ParamID) -> tresult {
        self.shared.report(id, shm::pc::END, 0.0);
        kResultOk
    }
    unsafe fn restartComponent(&self, flags: int32) -> tresult {
        // handled on the main thread in idle(); this may be called from any thread
        self.restart.fetch_or(flags, Ordering::AcqRel);
        super::wake_main();
        kResultOk
    }
}

struct PlugFrame {
    inst: u32,
}

impl Class for PlugFrame {
    type Interfaces = (IPlugFrame,);
}

impl IPlugFrameTrait for PlugFrame {
    unsafe fn resizeView(&self, view: *mut IPlugView, new_size: *mut ViewRect) -> tresult {
        if view.is_null() || new_size.is_null() {
            return kInvalidArgument;
        }
        let r = *new_size;
        let _ = ((*(*view).vtbl).onSize)(view, new_size);
        notify(Notice::EditorResized { inst: self.inst, width: (r.right - r.left).max(0) as u32, height: (r.bottom - r.top).max(0) as u32 });
        kResultTrue
    }
}

/// Tells the view the window's scale, when it takes one.
unsafe fn set_view_scale(view: &ComPtr<IPlugView>, scale: Option<f64>) {
    if let (Some(s), Some(v)) = (scale, view.cast::<IPlugViewContentScaleSupport>()) {
        let _ = v.setContentScaleFactor(s as f32);
    }
}

unsafe fn view_size(view: &ComPtr<IPlugView>) -> (u32, u32) {
    let mut r = ViewRect { left: 0, top: 0, right: 0, bottom: 0 };
    view.getSize(&mut r);
    ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32)
}

/// The view's size after asking a resizable view to fit inside `fit.max_size`.
unsafe fn fit_view(view: &ComPtr<IPlugView>, fit: EditorFit) -> (u32, u32) {
    let size = view_size(view);
    let Some(max) = fit.max_size else { return size };
    if (size.0 <= max.0 && size.1 <= max.1) || view.canResize() != kResultTrue {
        return size;
    }
    let rect = |w: u32, h: u32| ViewRect { left: 0, top: 0, right: w as i32, bottom: h as i32 };
    resize_to_fit(
        size,
        max,
        |w, h| {
            let mut r = rect(w, h);
            (view.checkSizeConstraint(&mut r) == kResultTrue).then(|| ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32))
        },
        |w, h| {
            let mut r = rect(w, h);
            let _ = view.onSize(&mut r);
            view_size(view)
        },
    )
}

/// An in-memory IBStream.
#[derive(Default)]
pub struct MemStream {
    data: Mutex<(Vec<u8>, usize)>,
}

impl Class for MemStream {
    type Interfaces = (IBStream,);
}

impl MemStream {
    pub fn with(bytes: &[u8]) -> ComWrapper<MemStream> {
        ComWrapper::new(MemStream { data: Mutex::new((bytes.to_vec(), 0)) })
    }
    pub fn bytes(&self) -> Vec<u8> {
        self.data.lock().unwrap().0.clone()
    }
}

impl IBStreamTrait for MemStream {
    unsafe fn read(&self, buffer: *mut c_void, num_bytes: int32, num_read: *mut int32) -> tresult {
        let mut g = self.data.lock().unwrap();
        let (data, pos) = &mut *g;
        let n = (num_bytes.max(0) as usize).min(data.len().saturating_sub(*pos));
        if n > 0 {
            ptr::copy_nonoverlapping(data.as_ptr().add(*pos), buffer as *mut u8, n);
        }
        *pos += n;
        if !num_read.is_null() {
            *num_read = n as i32;
        }
        kResultOk
    }
    unsafe fn write(&self, buffer: *mut c_void, num_bytes: int32, num_written: *mut int32) -> tresult {
        let mut g = self.data.lock().unwrap();
        let (data, pos) = &mut *g;
        let n = num_bytes.max(0) as usize;
        if data.len() < *pos + n {
            data.resize(*pos + n, 0);
        }
        ptr::copy_nonoverlapping(buffer as *const u8, data.as_mut_ptr().add(*pos), n);
        *pos += n;
        if !num_written.is_null() {
            *num_written = n as i32;
        }
        kResultOk
    }
    unsafe fn seek(&self, pos: int64, mode: int32, result: *mut int64) -> tresult {
        let mut g = self.data.lock().unwrap();
        let (data, p) = &mut *g;
        let base = match mode as u32 as i32 {
            m if m == IBStream_::IStreamSeekMode_::kIBSeekSet as i32 => 0i64,
            m if m == IBStream_::IStreamSeekMode_::kIBSeekCur as i32 => *p as i64,
            m if m == IBStream_::IStreamSeekMode_::kIBSeekEnd as i32 => data.len() as i64,
            _ => return kInvalidArgument,
        };
        let np = base + pos;
        if np < 0 {
            return kInvalidArgument;
        }
        *p = np as usize;
        if !result.is_null() {
            *result = np;
        }
        kResultOk
    }
    unsafe fn tell(&self, pos: *mut int64) -> tresult {
        if pos.is_null() {
            return kInvalidArgument;
        }
        *pos = self.data.lock().unwrap().1 as i64;
        kResultOk
    }
}

// ------------------------------------------------------------------ audio-thread objects

const MAX_POINTS: usize = 128;
const MAX_QUEUES: usize = 512;

struct ParamQueue {
    id: Cell<u32>,
    points: UnsafeCell<Vec<(i32, f64)>>,
}

impl Class for ParamQueue {
    type Interfaces = (IParamValueQueue,);
}

impl ParamQueue {
    fn points(&self) -> &mut Vec<(i32, f64)> {
        unsafe { &mut *self.points.get() }
    }
}

impl IParamValueQueueTrait for ParamQueue {
    unsafe fn getParameterId(&self) -> ParamID {
        self.id.get()
    }
    unsafe fn getPointCount(&self) -> int32 {
        self.points().len() as i32
    }
    unsafe fn getPoint(&self, index: int32, offset: *mut int32, value: *mut ParamValue) -> tresult {
        match self.points().get(index as usize) {
            Some(&(o, v)) if !offset.is_null() && !value.is_null() => {
                *offset = o;
                *value = v;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn addPoint(&self, offset: int32, value: ParamValue, index: *mut int32) -> tresult {
        let p = self.points();
        // keep points sorted by offset; same offset replaces
        if let Some(last) = p.last_mut() {
            if last.0 == offset {
                last.1 = value;
                if !index.is_null() {
                    *index = p.len() as i32 - 1;
                }
                return kResultOk;
            }
        }
        if p.len() >= MAX_POINTS {
            let l = p.len() - 1;
            p[l] = (offset, value);
        } else {
            p.push((offset, value));
        }
        if !index.is_null() {
            *index = p.len() as i32 - 1;
        }
        kResultOk
    }
}

/// Preallocated IParameterChanges: no allocation while processing.
struct ParamChanges {
    queues: Vec<ComWrapper<ParamQueue>>,
    ptrs: Vec<*mut IParamValueQueue>,
    used: Cell<usize>,
}

impl Class for ParamChanges {
    type Interfaces = (IParameterChanges,);
}

impl ParamChanges {
    fn new() -> ParamChanges {
        let queues: Vec<_> = (0..MAX_QUEUES).map(|_| ComWrapper::new(ParamQueue { id: Cell::new(0), points: UnsafeCell::new(Vec::with_capacity(MAX_POINTS)) })).collect();
        let ptrs = queues.iter().map(|q| q.as_com_ref::<IParamValueQueue>().unwrap().as_ptr()).collect();
        ParamChanges { queues, ptrs, used: Cell::new(0) }
    }
    fn clear(&self) {
        for q in &self.queues[..self.used.get()] {
            q.points().clear();
        }
        self.used.set(0);
    }
    fn queue_for(&self, id: u32) -> Option<&ParamQueue> {
        let n = self.used.get();
        if let Some(i) = (0..n).find(|&i| self.queues[i].id.get() == id) {
            return Some(&self.queues[i]);
        }
        if n >= MAX_QUEUES {
            return None;
        }
        self.queues[n].id.set(id);
        self.used.set(n + 1);
        Some(&self.queues[n])
    }
    fn add(&self, id: u32, offset: i32, value: f64) {
        if let Some(q) = self.queue_for(id) {
            unsafe { q.addPoint(offset, value, ptr::null_mut()) };
        }
    }
}

impl IParameterChangesTrait for ParamChanges {
    unsafe fn getParameterCount(&self) -> int32 {
        self.used.get() as i32
    }
    unsafe fn getParameterData(&self, index: int32) -> *mut IParamValueQueue {
        if index >= 0 && (index as usize) < self.used.get() {
            self.ptrs[index as usize]
        } else {
            ptr::null_mut()
        }
    }
    unsafe fn addParameterData(&self, id: *const ParamID, index: *mut int32) -> *mut IParamValueQueue {
        if id.is_null() {
            return ptr::null_mut();
        }
        let n = self.used.get();
        let i = match (0..n).find(|&i| self.queues[i].id.get() == *id) {
            Some(i) => i,
            None if n < MAX_QUEUES => {
                self.queues[n].id.set(*id);
                self.used.set(n + 1);
                n
            }
            None => return ptr::null_mut(),
        };
        if !index.is_null() {
            *index = i as i32;
        }
        self.ptrs[i]
    }
}

struct EventList {
    events: UnsafeCell<Vec<Event>>,
}

impl Class for EventList {
    type Interfaces = (IEventList,);
}

impl EventList {
    fn list(&self) -> &mut Vec<Event> {
        unsafe { &mut *self.events.get() }
    }
}

impl IEventListTrait for EventList {
    unsafe fn getEventCount(&self) -> int32 {
        self.list().len() as i32
    }
    unsafe fn getEvent(&self, index: int32, e: *mut Event) -> tresult {
        match self.list().get(index as usize) {
            Some(ev) if !e.is_null() => {
                *e = *ev;
                kResultOk
            }
            _ => kResultFalse,
        }
    }
    unsafe fn addEvent(&self, e: *mut Event) -> tresult {
        let l = self.list();
        if e.is_null() || l.len() >= l.capacity() {
            return kResultFalse;
        }
        l.push(*e);
        kResultOk
    }
}

// ------------------------------------------------------------------ the plugin

struct RawBus {
    info: PBus,
}

pub struct Vst3Plugin {
    _module: Rc<Module>,
    component: ComPtr<IComponent>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<ComPtr<IEditController>>,
    separate_controller: bool,
    connections: Option<(ComPtr<IConnectionPoint>, ComPtr<IConnectionPoint>)>,
    _host_app: ComWrapper<HostApp>,
    handler: ComWrapper<ComponentHandler>,
    restart: Arc<AtomicI32>,
    shared: Arc<Shared>,
    info: PluginInfo,
    ins: Vec<RawBus>,
    outs: Vec<RawBus>,
    event_ins: i32,
    active: bool,
    view: Option<(ComPtr<IPlugView>, ComWrapper<PlugFrame>)>,
    units: HashMap<i32, String>,
    /// A state was loaded and the controller hasn't been re-synced since (see `idle`).
    resync_pending: bool,
}

fn kind_of(sub: &str, has_audio_in: bool, has_event_in: bool) -> Kind {
    let parts: Vec<&str> = sub.split('|').collect();
    if parts.iter().any(|p| p.eq_ignore_ascii_case("Instrument")) {
        Kind::Instrument
    } else if parts.iter().any(|p| p.eq_ignore_ascii_case("Fx")) {
        Kind::Effect
    } else if has_event_in && !has_audio_in {
        Kind::Instrument
    } else if has_audio_in {
        Kind::Effect
    } else {
        Kind::Other
    }
}

unsafe fn buses(component: &ComPtr<IComponent>, dir: BusDirection) -> Vec<RawBus> {
    let n = component.getBusCount(MediaTypes_::kAudio as MediaType, dir);
    (0..n)
        .map(|i| {
            let mut bi: BusInfo = std::mem::zeroed();
            let ok = component.getBusInfo(MediaTypes_::kAudio as MediaType, dir, i, &mut bi) == kResultOk;
            RawBus {
                info: PBus {
                    name: if ok { wstr(&bi.name) } else { format!("Bus {}", i + 1) },
                    channels: if ok { bi.channelCount.max(0) as u32 } else { 0 },
                    main: ok && bi.busType == BusTypes_::kMain as BusType,
                },
            }
        })
        .collect()
}


impl Vst3Plugin {
    pub fn load(path: &str, class_id: Option<&str>, shared: Arc<Shared>) -> HResult<Vst3Plugin> {
        let module = load_module(Path::new(path))?;
        let all = classes(&module);
        let class = all
            .iter()
            .filter(|c| c.category == AUDIO_MODULE_CLASS)
            .find(|c| class_id.map(|id| tuid_hex(&c.cid).eq_ignore_ascii_case(id)).unwrap_or(true))
            .cloned()
            .ok_or_else(|| match class_id {
                Some(id) => format!("{path} has no audio class {id}"),
                None => format!("{path} has no audio classes"),
            })?;
        let host_app = ComWrapper::new(HostApp);
        let ctx = host_app.as_com_ref::<IHostApplication>().unwrap().as_ptr() as *mut FUnknown;
        unsafe {
            let mut obj: *mut c_void = ptr::null_mut();
            let r = module.factory.createInstance(class.cid.as_ptr(), IComponent::IID.as_ptr() as FIDString, &mut obj);
            let component = match ComPtr::from_raw(obj as *mut IComponent) {
                Some(c) if r == kResultOk => c,
                _ => return Err(format!("can't create {} (result {r})", class.name)),
            };
            if component.initialize(ctx) != kResultOk {
                return Err(format!("{} failed to initialize", class.name));
            }
            let Some(processor) = component.cast::<IAudioProcessor>() else {
                component.terminate();
                return Err(format!("{} has no audio processor", class.name));
            };
            // the controller: the component itself, or a separate class
            let mut separate = false;
            let controller = match component.cast::<IEditController>() {
                Some(c) => Some(c),
                None => {
                    let mut cid: TUID = [0; 16];
                    if component.getControllerClassId(&mut cid) == kResultOk {
                        let mut obj: *mut c_void = ptr::null_mut();
                        let r = module.factory.createInstance(cid.as_ptr(), IEditController::IID.as_ptr() as FIDString, &mut obj);
                        match ComPtr::from_raw(obj as *mut IEditController) {
                            Some(c) if r == kResultOk => {
                                if c.initialize(ctx) == kResultOk {
                                    separate = true;
                                    Some(c)
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        }
                    } else {
                        None
                    }
                }
            };
            let mut connections = None;
            if let (true, Some(ctl)) = (separate, &controller) {
                if let (Some(a), Some(b)) = (component.cast::<IConnectionPoint>(), ctl.cast::<IConnectionPoint>()) {
                    a.connect(b.as_ptr());
                    b.connect(a.as_ptr());
                    connections = Some((a, b));
                }
            }
            let restart = Arc::new(AtomicI32::new(0));
            let handler = ComWrapper::new(ComponentHandler { shared: shared.clone(), restart: restart.clone() });
            if let Some(ctl) = &controller {
                // the controller starts from the component's state
                let s = MemStream::with(&[]);
                if component.getState(s.as_com_ref::<IBStream>().unwrap().as_ptr()) == kResultOk {
                    let s2 = MemStream::with(&s.bytes());
                    ctl.setComponentState(s2.as_com_ref::<IBStream>().unwrap().as_ptr());
                }
                ctl.setComponentHandler(handler.as_com_ref::<IComponentHandler>().unwrap().as_ptr());
            }
            let ins = buses(&component, BusDirections_::kInput as BusDirection);
            let outs = buses(&component, BusDirections_::kOutput as BusDirection);
            let event_ins = component.getBusCount(MediaTypes_::kEvent as MediaType, BusDirections_::kInput as BusDirection);
            let kind = kind_of(&class.sub_categories, !ins.is_empty(), event_ins > 0);
            let info = PluginInfo {
                name: class.name.clone(),
                vendor: class.vendor.clone(),
                version: class.version.clone(),
                kind,
                class_id: tuid_hex(&class.cid),
                inputs: ins.iter().map(|b| b.info.clone()).collect(),
                outputs: outs.iter().map(|b| b.info.clone()).collect(),
                has_editor: controller.is_some(),
            };
            let mut units = HashMap::new();
            if let Some(ui) = controller.as_ref().and_then(|c| c.cast::<IUnitInfo>()) {
                for i in 0..ui.getUnitCount() {
                    let mut u: UnitInfo = std::mem::zeroed();
                    if ui.getUnitInfo(i, &mut u) == kResultOk {
                        units.insert(u.id, wstr(&u.name));
                    }
                }
            }
            Ok(Vst3Plugin {
                _module: module,
                component,
                processor,
                controller,
                separate_controller: separate,
                connections,
                _host_app: host_app,
                handler,
                restart,
                shared,
                info,
                ins,
                outs,
                event_ins,
                active: false,
                view: None,
                units,
                resync_pending: false,
            })
        }
    }

    fn ctl(&self) -> HResult<&ComPtr<IEditController>> {
        self.controller.as_ref().ok_or_else(|| "the plugin has no controller".to_string())
    }

    fn param_text_raw(&self, id: u32, v: f64) -> String {
        let Some(c) = &self.controller else { return String::new() };
        let mut s: String128 = [0; 128];
        unsafe {
            if c.getParamStringByValue(id, v, &mut s) == kResultOk {
                wstr(&s)
            } else {
                String::new()
            }
        }
    }
}

const STATE_MAGIC: &[u8; 4] = b"MPV3";

impl Backend for Vst3Plugin {
    fn info(&self) -> PluginInfo {
        self.info.clone()
    }

    fn params(&mut self) -> Vec<ParamInfo> {
        let Some(c) = &self.controller else { return Vec::new() };
        let mut out = Vec::new();
        unsafe {
            for i in 0..c.getParameterCount() {
                let mut p: ParameterInfo = std::mem::zeroed();
                if c.getParameterInfo(i, &mut p) != kResultOk {
                    continue;
                }
                let f = p.flags;
                use ParameterInfo_::ParameterFlags_::*;
                out.push(ParamInfo {
                    id: p.id,
                    name: wstr(&p.title),
                    short_name: wstr(&p.shortTitle),
                    unit: wstr(&p.units),
                    group: self.units.get(&p.unitId).cloned().unwrap_or_default(),
                    min: c.normalizedParamToPlain(p.id, 0.0),
                    max: c.normalizedParamToPlain(p.id, 1.0),
                    default: p.defaultNormalizedValue,
                    steps: p.stepCount.max(0) as u32,
                    automatable: f & kCanAutomate as i32 != 0,
                    read_only: f & kIsReadOnly as i32 != 0,
                    hidden: f & kIsHidden as i32 != 0,
                    bypass: f & kIsBypass as i32 != 0,
                });
            }
        }
        out
    }

    fn get_param(&mut self, id: u32) -> HResult<(f64, String)> {
        let v = unsafe { self.ctl()?.getParamNormalized(id) };
        Ok((v, self.param_text_raw(id, v)))
    }

    fn set_param(&mut self, id: u32, value: f64) -> HResult<()> {
        let c = self.ctl()?;
        unsafe { c.setParamNormalized(id, value) };
        self.shared.to_processor.lock().unwrap().push((id, value));
        Ok(())
    }

    fn param_text(&mut self, id: u32, value: f64) -> HResult<String> {
        self.ctl()?;
        Ok(self.param_text_raw(id, value))
    }

    fn get_state(&mut self) -> HResult<Vec<u8>> {
        unsafe {
            let a = MemStream::with(&[]);
            if self.component.getState(a.as_com_ref::<IBStream>().unwrap().as_ptr()) != kResultOk {
                return Err("the plugin refused to save its state".into());
            }
            let b = MemStream::with(&[]);
            if self.separate_controller {
                if let Some(c) = &self.controller {
                    c.getState(b.as_com_ref::<IBStream>().unwrap().as_ptr());
                }
            }
            let (a, b) = (a.bytes(), b.bytes());
            let mut out = Vec::with_capacity(12 + a.len() + b.len());
            out.extend_from_slice(STATE_MAGIC);
            out.extend_from_slice(&(a.len() as u32).to_le_bytes());
            out.extend_from_slice(&a);
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(&b);
            Ok(out)
        }
    }

    fn set_state(&mut self, state: &[u8]) -> HResult<()> {
        let (a, b) = split_state(state).ok_or("not a VST3 state from this host")?;
        unsafe {
            let s = MemStream::with(a);
            if self.component.setState(s.as_com_ref::<IBStream>().unwrap().as_ptr()) != kResultOk {
                return Err("the plugin refused the state".into());
            }
            if let Some(c) = &self.controller {
                let s = MemStream::with(a);
                c.setComponentState(s.as_com_ref::<IBStream>().unwrap().as_ptr());
                if self.separate_controller && !b.is_empty() {
                    let s = MemStream::with(b);
                    c.setState(s.as_com_ref::<IBStream>().unwrap().as_ptr());
                }
            }
        }
        self.resync_pending = true;
        Ok(())
    }

    fn activate(&mut self, setup: &Setup) -> HResult<Box<dyn Processor>> {
        let block = self.shared_block()?;
        unsafe {
            let kaudio = MediaTypes_::kAudio as MediaType;
            let (kin, kout) = (BusDirections_::kInput as BusDirection, BusDirections_::kOutput as BusDirection);
            // arrangements as the plugin has them now
            let mut in_arr: Vec<SpeakerArrangement> = (0..self.ins.len()).map(|i| {
                let mut a = 0;
                self.processor.getBusArrangement(kin, i as i32, &mut a);
                a
            }).collect();
            let mut out_arr: Vec<SpeakerArrangement> = (0..self.outs.len()).map(|i| {
                let mut a = 0;
                self.processor.getBusArrangement(kout, i as i32, &mut a);
                a
            }).collect();
            self.processor.setBusArrangements(in_arr.as_mut_ptr(), in_arr.len() as i32, out_arr.as_mut_ptr(), out_arr.len() as i32);
            for i in 0..self.ins.len() {
                let on = setup.buses.inputs.iter().any(|b| b.0 == i);
                self.component.activateBus(kaudio, kin, i as i32, on as TBool);
            }
            for i in 0..self.outs.len() {
                let on = setup.buses.outputs.iter().any(|b| b.0 == i);
                self.component.activateBus(kaudio, kout, i as i32, on as TBool);
            }
            for i in 0..self.event_ins {
                self.component.activateBus(MediaTypes_::kEvent as MediaType, kin, i, 1);
            }
            let mut ps = ProcessSetup {
                processMode: if setup.offline { ProcessModes_::kOffline as i32 } else { ProcessModes_::kRealtime as i32 },
                symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
                maxSamplesPerBlock: setup.max_block as i32,
                sampleRate: setup.sample_rate,
            };
            if self.processor.canProcessSampleSize(SymbolicSampleSizes_::kSample32 as i32) != kResultOk {
                return Err("the plugin can't process 32-bit float audio".into());
            }
            if self.processor.setupProcessing(&mut ps) != kResultOk {
                return Err("the plugin refused the process setup".into());
            }
            if self.component.setActive(1) != kResultOk {
                return Err("the plugin failed to activate".into());
            }
        }
        self.active = true;
        Ok(Box::new(Vst3Proc::new(self, setup, &block)))
    }

    fn deactivate(&mut self) {
        if self.active {
            unsafe { self.component.setActive(0) };
            self.active = false;
        }
    }

    fn latency(&mut self) -> (u32, u32) {
        unsafe {
            let l = self.processor.getLatencySamples();
            let t = self.processor.getTailSamples();
            (l, t)
        }
    }

    fn open_editor(&mut self, parent: isize, fit: EditorFit) -> HResult<(u32, u32)> {
        self.close_editor();
        let c = self.ctl()?;
        unsafe {
            let v = c.createView(ViewType::kEditor);
            let Some(view) = ComPtr::from_raw(v) else { return Err("the plugin has no editor".into()) };
            if view.isPlatformTypeSupported(kPlatformTypeHWND) != kResultTrue {
                return Err("the plugin's editor doesn't support Windows".into());
            }
            set_view_scale(&view, fit.scale);
            let frame = ComWrapper::new(PlugFrame { inst: self.shared.inst });
            view.setFrame(frame.as_com_ref::<IPlugFrame>().unwrap().as_ptr());
            if view.attached(parent as *mut c_void, kPlatformTypeHWND) != kResultOk {
                view.setFrame(ptr::null_mut());
                return Err("the plugin's editor failed to open".into());
            }
            let size = fit_view(&view, fit);
            self.view = Some((view, frame));
            Ok(size)
        }
    }

    fn fit_editor(&mut self, fit: EditorFit) -> HResult<(u32, u32)> {
        let Some((view, _)) = &self.view else { return Err("the plugin's editor isn't open".into()) };
        unsafe {
            set_view_scale(view, fit.scale);
            Ok(fit_view(view, fit))
        }
    }

    fn close_editor(&mut self) {
        if let Some((view, _frame)) = self.view.take() {
            unsafe {
                view.removed();
                view.setFrame(ptr::null_mut());
            }
        }
    }

    fn idle(&mut self) {
        // values the processor or automation changed: show them in the editor
        // drain, not take: the audio thread only pushes into spare capacity
        let changes: Vec<(u32, f64)> = self.shared.to_controller.lock().unwrap().drain(..).collect();
        if let Some(c) = &self.controller {
            for (id, v) in changes {
                unsafe { c.setParamNormalized(id, v) };
            }
        }
        let flags = self.restart.swap(0, Ordering::AcqRel);
        if flags != 0 {
            use RestartFlags_::*;
            if flags & kLatencyChanged as i32 != 0 {
                let (l, t) = self.latency();
                self.shared.set_latency(l, t);
                notify(Notice::LatencyChanged { inst: self.shared.inst, latency: l });
            }
            if flags & (kParamValuesChanged as i32 | kParamTitlesChanged as i32) != 0 {
                // Some plugins (JUCE-based, like Surge XT) apply a loaded state in the audio
                // thread, after the controller already read the old values in
                // setComponentState. When they then report new values, hand the controller the
                // component state again, once per load.
                if self.resync_pending && flags & kParamValuesChanged as i32 != 0 {
                    self.resync_pending = false;
                    if let Some(c) = &self.controller {
                        unsafe {
                            let s = MemStream::with(&[]);
                            if self.component.getState(s.as_com_ref::<IBStream>().unwrap().as_ptr()) == kResultOk {
                                let s2 = MemStream::with(&s.bytes());
                                c.setComponentState(s2.as_com_ref::<IBStream>().unwrap().as_ptr());
                            }
                        }
                    }
                }
                notify(Notice::ParamsChanged { inst: self.shared.inst });
            }
            if flags & (kReloadComponent as i32 | kIoChanged as i32) != 0 {
                notify(Notice::RestartRequested { inst: self.shared.inst });
            }
        }
    }
}

impl Vst3Plugin {
    fn shared_block(&self) -> HResult<Arc<Shm>> {
        super::block_of(&self.shared).ok_or_else(|| "no shared memory".to_string())
    }
}

pub fn split_state(s: &[u8]) -> Option<(&[u8], &[u8])> {
    if s.len() < 12 || &s[..4] != STATE_MAGIC {
        return None;
    }
    let la = u32::from_le_bytes(s[4..8].try_into().ok()?) as usize;
    let a = s.get(8..8 + la)?;
    let lb = u32::from_le_bytes(s.get(8 + la..12 + la)?.try_into().ok()?) as usize;
    let b = s.get(12 + la..12 + la + lb)?;
    Some((a, b))
}

impl Drop for Vst3Plugin {
    fn drop(&mut self) {
        self.close_editor();
        self.deactivate();
        unsafe {
            if let Some((a, b)) = self.connections.take() {
                a.disconnect(b.as_ptr());
                b.disconnect(a.as_ptr());
            }
            if let Some(c) = &self.controller {
                c.setComponentHandler(ptr::null_mut());
                if self.separate_controller {
                    c.terminate();
                }
            }
            self.controller = None;
            self.component.terminate();
        }
        let _ = &self.handler;
    }
}

// ------------------------------------------------------------------ processing

struct Vst3Proc {
    processor: ComPtr<IAudioProcessor>,
    shared: Arc<Shared>,
    // channel pointer arrays the bus buffers point into
    _in_ptrs: Vec<Vec<*mut f32>>,
    _out_ptrs: Vec<Vec<*mut f32>>,
    in_bufs: Vec<AudioBusBuffers>,
    out_bufs: Vec<AudioBusBuffers>,
    /// For buses that aren't active: plugins still get valid memory.
    _scratch: Vec<f32>,
    out_channels: Vec<*mut f32>,
    out_active: Vec<bool>,
    in_changes: ComWrapper<ParamChanges>,
    out_changes: ComWrapper<ParamChanges>,
    events: ComWrapper<EventList>,
    out_events: ComWrapper<EventList>,
    context: ProcessContext,
    mode: i32,
    sr: f64,
    continuous: i64,
    /// `IMidiMapping`: the parameter each channel's controller drives (0..127 CC, 128 channel
    /// pressure, 129 pitch bend), `NO_PARAM` for none.
    midi_map: Box<[[u32; MIDI_CTRLS]; 16]>,
    /// Note expression type ids (bit n = type n) the controller lists for bus 0, channel 0.
    note_expr: u32,
}

unsafe impl Send for Vst3Proc {}

const MIDI_CTRLS: usize = ControllerNumbers_::kCountCtrlNumber as usize;
const NO_PARAM: u32 = u32::MAX;

/// What the controller maps MIDI controllers to, and the note expressions it lists.
fn midi_assignments(controller: Option<&ComPtr<IEditController>>, event_ins: i32) -> (Box<[[u32; MIDI_CTRLS]; 16]>, u32) {
    let mut map = Box::new([[NO_PARAM; MIDI_CTRLS]; 16]);
    let mut types = 0u32;
    let Some(c) = controller else { return (map, types) };
    if event_ins <= 0 {
        return (map, types);
    }
    unsafe {
        if let Some(mm) = c.cast::<IMidiMapping>() {
            for (ch, row) in map.iter_mut().enumerate() {
                for (n, slot) in row.iter_mut().enumerate() {
                    let mut id: ParamID = 0;
                    if mm.getMidiControllerAssignment(0, ch as i16, n as CtrlNumber, &mut id) == kResultOk {
                        *slot = id;
                    }
                }
            }
        }
        if let Some(ne) = c.cast::<INoteExpressionController>() {
            for i in 0..ne.getNoteExpressionCount(0, 0).clamp(0, 1024) {
                let mut info: NoteExpressionTypeInfo = std::mem::zeroed();
                if ne.getNoteExpressionInfo(0, 0, i, &mut info) == kResultOk && info.typeId < 32 {
                    types |= 1 << info.typeId;
                }
            }
        }
    }
    (map, types)
}

/// A host note expression value as the VST3 normalized value of the same standard type.
fn vst3_expression_norm(id: u32, v: f64) -> f64 {
    use plughost::shm::expr;
    match id {
        // plain = 20 log10(4 norm): unity gain at 0.25
        expr::VOLUME => v / 4.0,
        expr::PAN => (v + 1.0) * 0.5,
        // plain = 240 (norm - 0.5) semitones
        expr::TUNING => 0.5 + v / 240.0,
        _ => v,
    }
    .clamp(0.0, 1.0)
}

impl Vst3Proc {
    fn new(p: &Vst3Plugin, setup: &Setup, block: &Shm) -> Vst3Proc {
        let mf = setup.max_block.max(1) as usize;
        let inactive_ch: usize = p
            .ins
            .iter()
            .enumerate()
            .filter(|(i, _)| !setup.buses.inputs.iter().any(|b| b.0 == *i))
            .chain(p.outs.iter().enumerate().filter(|(i, _)| !setup.buses.outputs.iter().any(|b| b.0 == *i)))
            .map(|(_, b)| b.info.channels as usize)
            .sum();
        let mut scratch = vec![0f32; inactive_ch * mf + 1];
        let mut next_scratch = 0usize;
        let mut take_scratch = || {
            let p = unsafe { scratch.as_mut_ptr().add(next_scratch * mf) };
            next_scratch += 1;
            p
        };
        let mut shm_in = 0u32;
        let mut in_ptrs = Vec::new();
        for (i, b) in p.ins.iter().enumerate() {
            let active = setup.buses.inputs.iter().any(|x| x.0 == i);
            let v: Vec<*mut f32> = (0..b.info.channels)
                .map(|_| {
                    if active {
                        let q = block.input_ptr(shm_in);
                        shm_in += 1;
                        q
                    } else {
                        take_scratch()
                    }
                })
                .collect();
            in_ptrs.push(v);
        }
        let mut shm_out = 0u32;
        let mut out_ptrs = Vec::new();
        let mut out_channels = Vec::new();
        for (i, b) in p.outs.iter().enumerate() {
            let active = setup.buses.outputs.iter().any(|x| x.0 == i);
            let v: Vec<*mut f32> = (0..b.info.channels)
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
                .collect();
            out_ptrs.push(v);
        }
        let mk = |ptrs: &mut Vec<Vec<*mut f32>>| -> Vec<AudioBusBuffers> {
            ptrs.iter_mut()
                .map(|v| AudioBusBuffers { numChannels: v.len() as i32, silenceFlags: 0, __field0: AudioBusBuffers__type0 { channelBuffers32: v.as_mut_ptr() } })
                .collect()
        };
        let in_bufs = mk(&mut in_ptrs);
        let out_bufs = mk(&mut out_ptrs);
        let (midi_map, note_expr) = midi_assignments(p.controller.as_ref(), p.event_ins);
        Vst3Proc {
            processor: p.processor.clone(),
            shared: p.shared.clone(),
            _in_ptrs: in_ptrs,
            _out_ptrs: out_ptrs,
            in_bufs,
            out_bufs,
            _scratch: scratch,
            out_active: (0..p.outs.len()).map(|i| setup.buses.outputs.iter().any(|b| b.0 == i)).collect(),
            out_channels,
            in_changes: ComWrapper::new(ParamChanges::new()),
            out_changes: ComWrapper::new(ParamChanges::new()),
            events: ComWrapper::new(EventList { events: UnsafeCell::new(Vec::with_capacity(shm::MAX_EVENTS)) }),
            out_events: ComWrapper::new(EventList { events: UnsafeCell::new(Vec::with_capacity(512)) }),
            context: unsafe { std::mem::zeroed() },
            mode: if setup.offline { ProcessModes_::kOffline as i32 } else { ProcessModes_::kRealtime as i32 },
            sr: setup.sample_rate,
            continuous: 0,
            midi_map,
            note_expr,
        }
    }
}

impl Processor for Vst3Proc {
    fn start(&mut self) {
        unsafe { self.processor.setProcessing(1) };
    }

    fn stop(&mut self) {
        unsafe { self.processor.setProcessing(0) };
    }

    fn flush(&mut self) {
        self.in_changes.clear();
        self.out_changes.clear();
        self.events.list().clear();
        {
            let mut q = self.shared.to_processor.lock().unwrap();
            for &(id, v) in q.iter() {
                self.in_changes.add(id, 0, v);
            }
            q.clear();
        }
        if self.in_changes.used.get() == 0 {
            return;
        }
        let mut data = ProcessData {
            processMode: self.mode,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            numSamples: 0,
            numInputs: 0,
            numOutputs: 0,
            inputs: ptr::null_mut(),
            outputs: ptr::null_mut(),
            inputParameterChanges: self.in_changes.as_com_ref::<IParameterChanges>().unwrap().as_ptr(),
            outputParameterChanges: self.out_changes.as_com_ref::<IParameterChanges>().unwrap().as_ptr(),
            inputEvents: self.events.as_com_ref::<IEventList>().unwrap().as_ptr(),
            outputEvents: ptr::null_mut(),
            processContext: &mut self.context,
        };
        unsafe { self.processor.process(&mut data) };
    }

    fn process(&mut self, shm: &Shm, frames: usize, events: &[ShmEvent], t: &Transport) -> bool {
        if shm::has_reset(events) {
            // the VST3 way to clear sound state; JUCE-based plugins call their reset() here
            unsafe {
                self.processor.setProcessing(0);
                self.processor.setProcessing(1);
            }
        }
        self.in_changes.clear();
        self.out_changes.clear();
        self.events.list().clear();
        self.out_events.list().clear();
        let list = self.events.list();
        let mut to_ctl = self.shared.to_controller.try_lock().ok();
        for e in events {
            match e.kind {
                ev::NOTE_ON | ev::NOTE_OFF if list.len() < list.capacity() => {
                    let on = e.kind == ev::NOTE_ON;
                    let body = if on {
                        Event__type0 { noteOn: NoteOnEvent { channel: e.channel as i16, pitch: e.key, tuning: 0.0, velocity: e.value as f32, length: 0, noteId: e.note_id } }
                    } else {
                        Event__type0 { noteOff: NoteOffEvent { channel: e.channel as i16, pitch: e.key, velocity: e.value as f32, noteId: e.note_id, tuning: 0.0 } }
                    };
                    list.push(Event {
                        busIndex: 0,
                        sampleOffset: e.offset as i32,
                        ppqPosition: 0.0,
                        flags: Event_::EventFlags_::kIsLive as u16,
                        r#type: if on { Event_::EventTypes_::kNoteOnEvent as u16 } else { Event_::EventTypes_::kNoteOffEvent as u16 },
                        __field0: body,
                    });
                }
                ev::PARAM => {
                    self.in_changes.add(e.id, e.offset as i32, e.value);
                    if let Some(q) = to_ctl.as_mut() {
                        if q.len() < q.capacity() {
                            q.push((e.id, e.value));
                        }
                    }
                }
                // VST3 has no MIDI channel messages: the controller maps them to parameters
                // (IMidiMapping); unmapped ones are dropped
                ev::PITCH_BEND | ev::CC | ev::CHANNEL_PRESSURE => {
                    let (n, norm) = match e.kind {
                        ev::PITCH_BEND => (ControllerNumbers_::kPitchBend as usize, bend_14(e.value) as f64 / 16383.0),
                        ev::CC => (e.id as usize & 127, e.value),
                        _ => (ControllerNumbers_::kAfterTouch as usize, e.value),
                    };
                    let id = self.midi_map[e.channel as usize & 15][n];
                    if id != NO_PARAM {
                        self.in_changes.add(id, e.offset as i32, norm.clamp(0.0, 1.0));
                    }
                }
                ev::POLY_PRESSURE if list.len() < list.capacity() && e.key >= 0 => {
                    list.push(Event {
                        busIndex: 0,
                        sampleOffset: e.offset as i32,
                        ppqPosition: 0.0,
                        flags: Event_::EventFlags_::kIsLive as u16,
                        r#type: Event_::EventTypes_::kPolyPressureEvent as u16,
                        __field0: Event__type0 { polyPressure: PolyPressureEvent { channel: e.channel as i16, pitch: e.key, pressure: e.value as f32, noteId: e.note_id } },
                    });
                }
                // note expressions name the note by id; types the controller doesn't list are dropped
                ev::NOTE_EXPRESSION if list.len() < list.capacity() && e.note_id >= 0 && e.id < 32 && self.note_expr & (1 << e.id) != 0 => {
                    list.push(Event {
                        busIndex: 0,
                        sampleOffset: e.offset as i32,
                        ppqPosition: 0.0,
                        flags: Event_::EventFlags_::kIsLive as u16,
                        r#type: Event_::EventTypes_::kNoteExpressionValueEvent as u16,
                        __field0: Event__type0 { noteExpressionValue: NoteExpressionValueEvent { typeId: e.id, noteId: e.note_id, value: vst3_expression_norm(e.id, e.value) } },
                    });
                }
                _ => {}
            }
        }
        if let Ok(mut q) = self.shared.to_processor.try_lock() {
            for &(id, v) in q.iter() {
                self.in_changes.add(id, 0, v);
            }
            q.clear();
        }
        for &c in &self.out_channels {
            unsafe { std::slice::from_raw_parts_mut(c, frames).fill(0.0) };
        }
        for b in self.in_bufs.iter_mut() {
            b.silenceFlags = 0;
        }
        for b in self.out_bufs.iter_mut() {
            b.silenceFlags = 0;
        }
        use ProcessContext_::StatesAndFlags_::*;
        let c = &mut self.context;
        c.state = (kTempoValid | kTimeSigValid | kProjectTimeMusicValid | kBarPositionValid | kContTimeValid) as u32 | if t.playing != 0 { kPlaying as u32 } else { 0 };
        c.sampleRate = self.sr;
        c.projectTimeSamples = t.sample_pos;
        c.continousTimeSamples = self.continuous;
        c.projectTimeMusic = t.beat_pos;
        c.barPositionMusic = t.bar_start;
        c.tempo = t.tempo;
        c.timeSigNumerator = t.ts_num as i32;
        c.timeSigDenominator = t.ts_den as i32;
        self.continuous += frames as i64;
        let mut data = ProcessData {
            processMode: self.mode,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            numSamples: frames as i32,
            numInputs: self.in_bufs.len() as i32,
            numOutputs: self.out_bufs.len() as i32,
            inputs: if self.in_bufs.is_empty() { ptr::null_mut() } else { self.in_bufs.as_mut_ptr() },
            outputs: if self.out_bufs.is_empty() { ptr::null_mut() } else { self.out_bufs.as_mut_ptr() },
            inputParameterChanges: self.in_changes.as_com_ref::<IParameterChanges>().unwrap().as_ptr(),
            outputParameterChanges: self.out_changes.as_com_ref::<IParameterChanges>().unwrap().as_ptr(),
            inputEvents: self.events.as_com_ref::<IEventList>().unwrap().as_ptr(),
            outputEvents: self.out_events.as_com_ref::<IEventList>().unwrap().as_ptr(),
            processContext: &mut self.context,
        };
        let r = unsafe { self.processor.process(&mut data) };
        // a channel the plugin flags silent may hold anything
        let mut ch = 0usize;
        for (bi, b) in self.out_bufs.iter().enumerate() {
            if !self.out_active[bi] {
                continue;
            }
            for c in 0..b.numChannels as usize {
                if c < 64 && b.silenceFlags & (1u64 << c) != 0 && ch < self.out_channels.len() {
                    unsafe { std::slice::from_raw_parts_mut(self.out_channels[ch], frames).fill(0.0) };
                }
                ch += 1;
            }
        }
        // values the plugin changed itself
        let oc = &self.out_changes;
        for i in 0..oc.used.get() {
            let q = &oc.queues[i];
            if let Some(&(off, v)) = q.points().last() {
                self.shared.report_rt(shm, q.id.get(), off.max(0) as u32, v);
                if let Some(t) = to_ctl.as_mut() {
                    if t.len() < t.capacity() {
                        t.push((q.id.get(), v));
                    }
                }
            }
        }
        r == kResultOk
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plughost::shm::expr;

    #[test]
    fn note_expressions_use_the_standard_vst3_scales() {
        assert_eq!(vst3_expression_norm(expr::VOLUME, 1.0), 0.25);
        assert_eq!(vst3_expression_norm(expr::PAN, 0.0), 0.5);
        assert_eq!(vst3_expression_norm(expr::TUNING, 12.0), 0.55);
        assert_eq!(vst3_expression_norm(expr::TUNING, -120.0), 0.0);
        assert_eq!(vst3_expression_norm(expr::BRIGHTNESS, 0.3), 0.3);
        // bend as a mapped parameter: centre reads back as 8192
        let centre = bend_14(0.0) as f64 / 16383.0;
        assert_eq!((centre * 16383.0).round(), 8192.0);
    }
}
