//! The shared memory block one plugin instance processes through.
//!
//! The client owns it (creates it at prepare and passes the name to the host). One block of audio
//! is one round trip:
//!
//! 1. The client writes input audio, events, frame count and transport, then bumps `req_seq`
//!    (release) and sets the request event.
//! 2. The host's audio thread wakes, processes, writes output audio, stores `done_seq = req_seq`
//!    (release) and sets the done event.
//! 3. The client waits for `done_seq` up to its deadline. When the deadline passes first it
//!    outputs silence, counts a missed block, and doesn't touch the block again until the host
//!    has caught up (`done_seq == req_seq`).
//!
//! Parameter changes made by the plugin (its editor or its own processing) come back through
//! a single-producer, single-consumer ring the client drains while processing.

use std::io;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

pub const MAGIC: u32 = 0x3148_504D; // "MPH1"
pub const VERSION: u32 = crate::protocol::PROTOCOL_VERSION;
pub const MAX_EVENTS: usize = 2048;
/// Power of two.
pub const RING_LEN: usize = 4096;
const HEADER_BYTES: usize = 4096;

pub mod ev {
    pub const NOTE_ON: u32 = 1;
    pub const NOTE_OFF: u32 = 2;
    /// Set a parameter (normalized value) at a sample offset.
    pub const PARAM: u32 = 3;
    /// Before this block, clear the plugin's sound state (voices, delay lines, envelopes) and keep
    /// its parameters. Always the first event of a block.
    pub const RESET: u32 = 4;
    /// Channel pitch bend, `value` -1..1.
    pub const PITCH_BEND: u32 = 5;
    /// Control change, `id` = controller number 0..127, `value` 0..1.
    pub const CC: u32 = 6;
    /// Channel pressure (aftertouch), `value` 0..1.
    pub const CHANNEL_PRESSURE: u32 = 7;
    /// Poly pressure of one note (`channel`, `key`, `note_id`), `value` 0..1.
    pub const POLY_PRESSURE: u32 = 8;
    /// Per-note expression, `id` = `expr::*`; `value` in that expression's units.
    pub const NOTE_EXPRESSION: u32 = 9;
}

/// Note expression kinds (the CLAP and VST3 numbering) and their value units.
pub mod expr {
    /// Linear gain 0..4 (1 = no change).
    pub const VOLUME: u32 = 0;
    /// -1 (left) to 1 (right).
    pub const PAN: u32 = 1;
    /// Semitones, -120..120.
    pub const TUNING: u32 = 2;
    /// 0..1.
    pub const VIBRATO: u32 = 3;
    /// 0..1.
    pub const EXPRESSION: u32 = 4;
    /// 0..1.
    pub const BRIGHTNESS: u32 = 5;
}

/// True when the block starts with a reset.
pub fn has_reset(events: &[ShmEvent]) -> bool {
    events.iter().any(|e| e.kind == ev::RESET)
}

/// One event in a block, as stored in shared memory.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShmEvent {
    pub kind: u32,
    pub offset: u32,
    /// Parameter id for PARAM, controller number for CC, `expr::*` for NOTE_EXPRESSION.
    pub id: u32,
    pub channel: u16,
    pub key: i16,
    /// -1 when not used.
    pub note_id: i32,
    pub _pad: u32,
    /// Velocity 0..1 for notes, normalized value for PARAM; see `ev` for the others.
    pub value: f64,
}

pub mod pc {
    pub const VALUE: u32 = 0;
    pub const BEGIN: u32 = 1;
    pub const END: u32 = 2;
}

/// A parameter change made by the plugin, reported to the client for automation recording.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShmParamChange {
    pub id: u32,
    /// `pc::VALUE`, `pc::BEGIN` (gesture start), `pc::END` (gesture end).
    pub kind: u32,
    /// Sample offset in the block it was reported in (0 for editor edits).
    pub offset: u32,
    pub _pad: u32,
    pub value: f64,
}

/// Transport state for one block.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Transport {
    pub playing: u32,
    pub ts_num: u32,
    pub ts_den: u32,
    pub _pad: u32,
    pub tempo: f64,
    /// Song position of the block's first sample, in samples and in quarter notes.
    pub sample_pos: i64,
    pub beat_pos: f64,
    /// Quarter-note position of the bar the block starts in.
    pub bar_start: f64,
}

impl Default for Transport {
    fn default() -> Self {
        Transport { playing: 0, ts_num: 4, ts_den: 4, _pad: 0, tempo: 120.0, sample_pos: 0, beat_pos: 0.0, bar_start: 0.0 }
    }
}

#[repr(C)]
pub struct Header {
    pub magic: u32,
    pub version: u32,
    pub max_frames: u32,
    pub in_channels: u32,
    pub out_channels: u32,
    pub max_events: u32,
    pub ring_len: u32,
    pub _pad0: u32,

    // block request, written by the client
    pub req_seq: AtomicU64,
    pub frames: AtomicU32,
    pub n_events: AtomicU32,
    pub transport: std::cell::UnsafeCell<Transport>,

    // block result, written by the host
    pub done_seq: AtomicU64,
    /// Nanoseconds the host spent in the plugin's process call for the last block.
    pub host_ns: AtomicU64,
    /// Non-zero when the plugin's process call returned an error for the last block.
    pub plugin_error: AtomicU32,
    pub latency: AtomicU32,
    pub tail: AtomicU32,

    // plugin -> client parameter changes
    pub ring_write: AtomicU32,
    pub ring_read: AtomicU32,
    pub ring_dropped: AtomicU32,
}

/// Byte offsets of each part of the block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub max_frames: u32,
    pub in_channels: u32,
    pub out_channels: u32,
    pub events: usize,
    pub ring: usize,
    pub inputs: usize,
    pub outputs: usize,
    pub total: usize,
}

impl Layout {
    pub fn new(max_frames: u32, in_channels: u32, out_channels: u32) -> Layout {
        let align = |x: usize| (x + 63) & !63;
        let events = HEADER_BYTES;
        let ring = align(events + MAX_EVENTS * std::mem::size_of::<ShmEvent>());
        let inputs = align(ring + RING_LEN * std::mem::size_of::<ShmParamChange>());
        let outputs = align(inputs + in_channels as usize * max_frames as usize * 4);
        let total = align(outputs + out_channels as usize * max_frames as usize * 4);
        Layout { max_frames, in_channels, out_channels, events, ring, inputs, outputs, total }
    }
}

const _: () = assert!(std::mem::size_of::<Header>() <= HEADER_BYTES);

/// A mapped view of the block. Both sides map the same block; which side writes which field is
/// fixed by the protocol above, so the raw accessors are sound as long as each side keeps to its
/// fields.
pub struct Shm {
    base: *mut u8,
    layout: Layout,
    #[cfg(windows)]
    _mapping: std::os::windows::io::OwnedHandle,
}

unsafe impl Send for Shm {}
// Shared between the host's audio thread and its main thread: the header is atomics, the ring
// has one writer at a time (the host serializes pushes), audio buffers belong to one side at a
// time by the request/done handshake.
unsafe impl Sync for Shm {}

impl Shm {
    /// Client side: creates and initializes a new block.
    #[cfg(windows)]
    pub fn create(name: &str, layout: Layout) -> io::Result<Shm> {
        use windows_sys::Win32::Foundation::*;
        use windows_sys::Win32::System::Memory::*;
        let w = crate::win::wide(name);
        let size = layout.total as u64;
        let h = unsafe {
            CreateFileMappingW(INVALID_HANDLE_VALUE, std::ptr::null(), PAGE_READWRITE, (size >> 32) as u32, size as u32, w.as_ptr())
        };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe { CloseHandle(h) };
            return Err(io::Error::new(io::ErrorKind::AlreadyExists, "shared memory name in use"));
        }
        let mapping = unsafe { <std::os::windows::io::OwnedHandle as std::os::windows::io::FromRawHandle>::from_raw_handle(h as _) };
        let view = unsafe { MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, layout.total) };
        if view.Value.is_null() {
            return Err(io::Error::last_os_error());
        }
        let shm = Shm { base: view.Value as *mut u8, layout, _mapping: mapping };
        // fresh pages are zeroed; fill in the fixed fields
        unsafe {
            let hd = shm.base as *mut Header;
            (*hd).max_frames = layout.max_frames;
            (*hd).in_channels = layout.in_channels;
            (*hd).out_channels = layout.out_channels;
            (*hd).max_events = MAX_EVENTS as u32;
            (*hd).ring_len = RING_LEN as u32;
            (*hd).version = VERSION;
            *(*hd).transport.get() = Transport::default();
            std::sync::atomic::fence(Ordering::Release);
            std::ptr::write_volatile(&mut (*hd).magic, MAGIC);
        }
        Ok(shm)
    }

    /// Host side: opens a block the client created.
    #[cfg(windows)]
    pub fn open(name: &str) -> io::Result<Shm> {
        use windows_sys::Win32::System::Memory::*;
        let w = crate::win::wide(name);
        let h = unsafe { OpenFileMappingW(FILE_MAP_ALL_ACCESS, 0, w.as_ptr()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mapping = unsafe { <std::os::windows::io::OwnedHandle as std::os::windows::io::FromRawHandle>::from_raw_handle(h as _) };
        let head = unsafe { MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, HEADER_BYTES) };
        if head.Value.is_null() {
            return Err(io::Error::last_os_error());
        }
        let (magic, version, mf, ic, oc) = unsafe {
            let hd = head.Value as *const Header;
            ((*hd).magic, (*hd).version, (*hd).max_frames, (*hd).in_channels, (*hd).out_channels)
        };
        unsafe { UnmapViewOfFile(head) };
        if magic != MAGIC || version != VERSION {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "shared memory block has the wrong version"));
        }
        let layout = Layout::new(mf, ic, oc);
        let view = unsafe { MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, layout.total) };
        if view.Value.is_null() {
            return Err(io::Error::last_os_error());
        }
        Ok(Shm { base: view.Value as *mut u8, layout, _mapping: mapping })
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    #[inline]
    pub fn header(&self) -> &Header {
        unsafe { &*(self.base as *const Header) }
    }

    /// The transport for the current block (client writes before `req_seq`, host reads after).
    #[inline]
    pub fn transport(&self) -> *mut Transport {
        self.header().transport.get()
    }

    #[inline]
    pub fn events_ptr(&self) -> *mut ShmEvent {
        unsafe { self.base.add(self.layout.events) as *mut ShmEvent }
    }

    /// Events of the current block (host side, after acquiring `req_seq`).
    #[inline]
    pub fn events(&self) -> &[ShmEvent] {
        let n = (self.header().n_events.load(Ordering::Acquire) as usize).min(MAX_EVENTS);
        unsafe { std::slice::from_raw_parts(self.events_ptr(), n) }
    }

    #[inline]
    pub fn input_ptr(&self, ch: u32) -> *mut f32 {
        debug_assert!(ch < self.layout.in_channels);
        unsafe { (self.base.add(self.layout.inputs) as *mut f32).add(ch as usize * self.layout.max_frames as usize) }
    }

    #[inline]
    pub fn output_ptr(&self, ch: u32) -> *mut f32 {
        debug_assert!(ch < self.layout.out_channels);
        unsafe { (self.base.add(self.layout.outputs) as *mut f32).add(ch as usize * self.layout.max_frames as usize) }
    }

    #[inline]
    fn ring_ptr(&self) -> *mut ShmParamChange {
        unsafe { self.base.add(self.layout.ring) as *mut ShmParamChange }
    }

    /// Host side (single producer). False when the ring is full; the change is dropped and counted.
    pub fn ring_push(&self, c: ShmParamChange) -> bool {
        let h = self.header();
        let w = h.ring_write.load(Ordering::Relaxed);
        let r = h.ring_read.load(Ordering::Acquire);
        if w.wrapping_sub(r) as usize >= RING_LEN {
            h.ring_dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        unsafe { self.ring_ptr().add(w as usize & (RING_LEN - 1)).write_volatile(c) };
        h.ring_write.store(w.wrapping_add(1), Ordering::Release);
        true
    }

    /// Client side (single consumer).
    pub fn ring_pop(&self) -> Option<ShmParamChange> {
        let h = self.header();
        let r = h.ring_read.load(Ordering::Relaxed);
        let w = h.ring_write.load(Ordering::Acquire);
        if r == w {
            return None;
        }
        let c = unsafe { self.ring_ptr().add(r as usize & (RING_LEN - 1)).read_volatile() };
        h.ring_read.store(r.wrapping_add(1), Ordering::Release);
        Some(c)
    }
}

impl Drop for Shm {
    fn drop(&mut self) {
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Memory::*;
            UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.base as *mut _ });
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn pair(frames: u32, i: u32, o: u32) -> (Shm, Shm) {
        let name = format!("Local\\{}", crate::win::unique_name("shm-test"));
        let a = Shm::create(&name, Layout::new(frames, i, o)).unwrap();
        let b = Shm::open(&name).unwrap();
        (a, b)
    }

    #[test]
    fn both_views_see_the_same_memory() {
        let (client, host) = pair(256, 2, 2);
        assert_eq!(client.layout(), host.layout());
        unsafe {
            for ch in 0..2 {
                for i in 0..256 {
                    *client.input_ptr(ch).add(i) = (ch * 1000 + i as u32) as f32;
                }
            }
            assert_eq!(*host.input_ptr(1).add(255), 1255.0);
            *host.output_ptr(1).add(3) = 0.5;
            assert_eq!(*client.output_ptr(1).add(3), 0.5);
        }
        let ev = ShmEvent { kind: ev::NOTE_ON, offset: 12, key: 60, note_id: -1, value: 0.8, ..Default::default() };
        unsafe { client.events_ptr().write(ev) };
        client.header().n_events.store(1, Ordering::Release);
        assert_eq!(host.events(), &[ev]);
        client.header().req_seq.store(5, Ordering::Release);
        assert_eq!(host.header().req_seq.load(Ordering::Acquire), 5);
    }

    #[test]
    fn regions_do_not_overlap() {
        let l = Layout::new(8192, 16, 16);
        assert!(l.events >= std::mem::size_of::<Header>());
        assert!(l.ring >= l.events + MAX_EVENTS * std::mem::size_of::<ShmEvent>());
        assert!(l.inputs >= l.ring + RING_LEN * std::mem::size_of::<ShmParamChange>());
        assert!(l.outputs >= l.inputs + 16 * 8192 * 4);
        assert!(l.total >= l.outputs + 16 * 8192 * 4);
        assert_eq!(l.inputs % 64, 0);
        assert_eq!(l.outputs % 64, 0);
    }

    #[test]
    fn ring_keeps_order_wraps_and_counts_drops() {
        let (client, host) = pair(64, 0, 2);
        // several laps around the ring
        let mut next_pop = 0u32;
        for i in 0..(RING_LEN as u32 * 3) {
            assert!(host.ring_push(ShmParamChange { id: i, value: i as f64, ..Default::default() }));
            if i % 3 == 0 {
                let c = client.ring_pop().unwrap();
                assert_eq!(c.id, next_pop);
                next_pop += 1;
            }
            // keep the ring from filling in this part
            while host.header().ring_write.load(Ordering::Relaxed).wrapping_sub(host.header().ring_read.load(Ordering::Relaxed)) as usize > RING_LEN / 2 {
                assert_eq!(client.ring_pop().unwrap().id, next_pop);
                next_pop += 1;
            }
        }
        while let Some(c) = client.ring_pop() {
            assert_eq!(c.id, next_pop);
            next_pop += 1;
        }
        assert_eq!(next_pop, RING_LEN as u32 * 3);
        // fill it: the extra one is dropped and counted
        for i in 0..RING_LEN as u32 {
            assert!(host.ring_push(ShmParamChange { id: i, ..Default::default() }));
        }
        assert!(!host.ring_push(ShmParamChange::default()));
        assert_eq!(client.header().ring_dropped.load(Ordering::Relaxed), 1);
        assert_eq!(client.ring_pop().unwrap().id, 0);
    }

    #[test]
    fn open_refuses_a_missing_block() {
        assert!(Shm::open("Local\\music-plughost-does-not-exist").is_err());
    }

    #[test]
    fn create_refuses_a_name_in_use() {
        let name = format!("Local\\{}", crate::win::unique_name("shm-dup"));
        let _a = Shm::create(&name, Layout::new(64, 1, 1)).unwrap();
        assert!(Shm::create(&name, Layout::new(64, 1, 1)).is_err());
    }
}
