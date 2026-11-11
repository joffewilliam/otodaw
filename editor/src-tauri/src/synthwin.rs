// The synth's own window (docs/editor.md, "Synth windows"): one window per track that plays the
// built-in synth, with the synth's full screen. The window loads the same page as the main window
// (as panel windows do, panels.rs); the page asks `synth_window_track` which track it shows. The
// window's label is `synth-<n>` (a counter: track names can hold any character), and the
// label-to-track list is kept here.
//
// Where the last synth window was moved or sized by hand is kept in settings.toml
// ([windows.synth], editor_core::settings), for every synth window. Windows open at the same time
// each sit 40 px further down and right. The synth windows are hidden and shown as one set. Every
// window hears "synth-windows" (the tracks with a window) whenever that list changes or the set is
// hidden or shown again.
//
// The bend and mod wheels and the knobs are heard at once through the live engine:
// `audition_control` and `instrument_preview` (editor_core::playback::player).

use crate::App;
use editor_core::engine::DeviceEvent as Event;
use editor_core::settings::{self, Place};
use music_model::song::Song;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, Monitor, PhysicalPosition, PhysicalSize, State, WebviewWindow, Window, WindowEvent};

const PREFIX: &str = "synth-";
/// The window's inner size, in logical px, when no place is saved.
const DEFAULT_SIZE: (f64, f64) = (1180.0, 900.0);
const MIN_SIZE: (f64, f64) = (590.0, 450.0);
/// How far each further window that is open at the same time sits down and right, logical px.
const STEP: f64 = 40.0;
/// The frame around the inner size of a window with a title bar, logical px, until the real one
/// can be measured.
const FRAME_GUESS: (f64, f64) = (16.0, 39.0);
/// Moves and size changes this soon after a window opens are its own placing, not by hand.
const SETTLE: Duration = Duration::from_millis(1000);
/// A window moved or sized by hand saves its place after this long without a change.
const SAVE_AFTER: Duration = Duration::from_millis(600);
/// The synth's wavetables are drawn with at most this many cycles, each this many values.
const TABLE_FRAMES: usize = 16;
const TABLE_SAMPLES: usize = 96;

/// One synth window.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub label: String,
    pub track: String,
    /// Its place in the row of windows open together (0: no offset).
    pub step: u32,
    /// Made (false while it is being made).
    pub built: bool,
    pub opened: Instant,
}

/// The synth windows by label and track.
#[derive(Debug, Default)]
pub struct Registry {
    next: u64,
    entries: Vec<Entry>,
    /// Every synth window is hidden (`synth_windows_show`): one state for them all.
    hidden: bool,
}

impl Registry {
    /// A new window for `track`: its label, and its step (the first one no open window has).
    pub fn add(&mut self, track: &str) -> Entry {
        self.next += 1;
        let used: Vec<u32> = self.entries.iter().map(|e| e.step).collect();
        let step = (0..).find(|s| !used.contains(s)).unwrap_or(0);
        let e = Entry { label: format!("{PREFIX}{}", self.next), track: track.to_string(), step, built: false, opened: Instant::now() };
        self.entries.push(e.clone());
        e
    }

    pub fn by_track(&self, track: &str) -> Option<&Entry> {
        self.entries.iter().find(|e| e.track == track)
    }

    pub fn by_label_mut(&mut self, label: &str) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.label == label)
    }

    /// The track of the window labelled `label` (None: not a synth window).
    pub fn track_of(&self, label: &str) -> Option<String> {
        self.entries.iter().find(|e| e.label == label).map(|e| e.track.clone())
    }

    /// Forget the window; true when it was there. With the last one gone the windows count as
    /// shown again.
    pub fn remove(&mut self, label: &str) -> bool {
        let n = self.entries.len();
        self.entries.retain(|e| e.label != label);
        if self.entries.is_empty() {
            self.hidden = false;
        }
        self.entries.len() != n
    }

    /// Whether the synth windows are shown: true unless they are hidden, and true when there are
    /// none.
    pub fn shown(&self) -> bool {
        !self.hidden || self.built().is_empty()
    }

    /// Hide or show the set; true when that changed whether it is shown.
    pub fn set_shown(&mut self, on: bool) -> bool {
        let before = self.shown();
        self.hidden = !on;
        self.shown() != before
    }

    /// The window labelled `label` goes on with `track` (its track was renamed). False when there
    /// is no such window or another window has that track.
    pub fn retrack(&mut self, label: &str, track: &str) -> bool {
        if self.entries.iter().any(|e| e.track == track && e.label != label) {
            return false;
        }
        match self.by_label_mut(label) {
            Some(e) => {
                e.track = track.to_string();
                true
            }
            None => false,
        }
    }

    /// The tracks that have a window (open or hidden), in the order they opened.
    pub fn tracks(&self) -> Vec<String> {
        self.entries.iter().filter(|e| e.built).map(|e| e.track.clone()).collect()
    }

    /// The windows that are made.
    pub fn built(&self) -> Vec<Entry> {
        self.entries.iter().filter(|e| e.built).cloned().collect()
    }
}

static WINDOWS: Mutex<Registry> = Mutex::new(Registry { next: 0, entries: Vec::new(), hidden: false });
/// The last place a synth window was moved or sized to by hand, not saved yet.
static UNSAVED: Mutex<Option<Place>> = Mutex::new(None);
static CHANGES: AtomicU64 = AtomicU64::new(0);

fn windows() -> std::sync::MutexGuard<'static, Registry> {
    WINDOWS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A window `p` (outer top-left, inner size) with a frame of `frame` around its inner size,
/// made smaller to fit `work` (left, top, right, bottom) but never under `min`, then moved only as
/// far as it must to lie fully inside it.
pub fn fit_inside(p: Place, frame: (u32, u32), min: (u32, u32), work: (i32, i32, i32, i32)) -> Place {
    let room_w = (work.2 - work.0).max(0) as u32;
    let room_h = (work.3 - work.1).max(0) as u32;
    let w = p.w.min(room_w.saturating_sub(frame.0)).max(min.0);
    let h = p.h.min(room_h.saturating_sub(frame.1)).max(min.1);
    let (x, y) = crate::plugwin::fit_to_work_area(p.x, p.y, (w + frame.0) as i32, (h + frame.1) as i32, work);
    Place { x, y, w, h }
}

/// The monitor under the point, else the nearest one.
fn monitor_at(app: &AppHandle, x: i32, y: i32) -> Option<Monitor> {
    let ms = app.available_monitors().unwrap_or_default();
    let dist = |m: &Monitor| -> i64 {
        let (p, s) = (m.position(), m.size());
        let dx = (p.x - x).max(x - (p.x + s.width as i32 - 1)).max(0) as i64;
        let dy = (p.y - y).max(y - (p.y + s.height as i32 - 1)).max(0) as i64;
        dx * dx + dy * dy
    };
    let best = ms.iter().min_by_key(|m| dist(m)).cloned();
    best.or_else(|| app.primary_monitor().ok().flatten())
}

fn work_of(m: &Monitor) -> (i32, i32, i32, i32) {
    let w = m.work_area();
    (w.position.x, w.position.y, w.position.x + w.size.width as i32, w.position.y + w.size.height as i32)
}

fn scaled(v: (f64, f64), scale: f64) -> (u32, u32) {
    ((v.0 * scale).round() as u32, (v.1 * scale).round() as u32)
}

/// Where a new window at `step` goes: where the last synth window was moved or sized by hand,
/// else beside the main window (a test run: 40 px down and right of MUSIC_EDITOR_WINDOW's place),
/// then `step` steps further down and right, fitted inside the monitor's work area.
fn place_for(app: &AppHandle, step: u32) -> (Place, f64) {
    let saved = app.state::<App>().settings_now().and_then(|s| s.windows.get("synth").copied()).filter(|p| crate::panels::on_screen(app, p));
    let (x, y) = match (saved, crate::panels::test_run()) {
        (Some(p), _) => (p.x, p.y),
        (None, Some((x, y))) => (x + 40, y + 40),
        (None, None) => app
            .get_webview_window("main")
            .and_then(|m| m.outer_position().ok())
            .map(|p| (p.x + 60, p.y + 60))
            .unwrap_or((100, 100)),
    };
    let mon = monitor_at(app, x, y);
    let scale = mon.as_ref().map(|m| m.scale_factor()).unwrap_or(1.0);
    let (w, h) = match saved {
        Some(p) => (p.w, p.h),
        None => scaled(DEFAULT_SIZE, scale),
    };
    let off = (step as f64 * STEP * scale).round() as i32;
    let p = Place { x: x + off, y: y + off, w, h };
    let p = match &mon {
        Some(m) => fit_inside(p, scaled(FRAME_GUESS, scale), scaled(MIN_SIZE, scale), work_of(m)),
        None => p,
    };
    (p, scale)
}

/// Tell every window the tracks with a synth window ("synth-windows"): sent when that list
/// changes and when the windows are hidden or shown again.
fn emit_list(app: &AppHandle) {
    let list = windows().tracks();
    let _ = app.emit("synth-windows", list);
}

/// Show every synth window that is made, without activating any.
fn show_all(app: &AppHandle, all: &[Entry]) {
    for e in all {
        if let Some(w) = app.get_webview_window(&e.label) {
            native::show(&w);
        }
    }
}

#[cfg(windows)]
mod native {
    use tauri::WebviewWindow;
    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsIconic, SetWindowPos, ShowWindow, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOWNA, SW_SHOWNOACTIVATE};

    fn hwnd(w: &WebviewWindow) -> Option<HWND> {
        w.hwnd().ok().map(|h| h.0 as HWND)
    }

    // Hiding and showing go straight to Windows: Tauri's show activates the window, which a test
    // run must never do, and the toggle of every synth window leaves the focus where it is. The
    // window library keeps its own record as "shown" all the while; it only acts on that record
    // when the window's state changes through it, which a hidden window's doesn't.

    pub fn hide(w: &WebviewWindow) {
        if let Some(h) = hwnd(w) {
            unsafe { ShowWindow(h, SW_HIDE) };
        }
    }

    /// Show the window (restored when it was minimized) on top, without activating it.
    pub fn show(w: &WebviewWindow) {
        if let Some(h) = hwnd(w) {
            unsafe {
                ShowWindow(h, if IsIconic(h) != 0 { SW_SHOWNOACTIVATE } else { SW_SHOWNA });
                SetWindowPos(h, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        }
    }
}

#[cfg(not(windows))]
mod native {
    use tauri::WebviewWindow;
    pub fn hide(w: &WebviewWindow) {
        let _ = w.hide();
    }
    pub fn show(w: &WebviewWindow) {
        let _ = w.show();
        let _ = w.unminimize();
    }
}

/// Bring a window up: shown, restored, on top; focused unless this is a test run.
fn bring_up(w: &WebviewWindow) {
    native::show(w);
    if crate::panels::test_run().is_none() {
        let _ = w.set_focus();
    }
}

/// The open song's track plays the built-in synth, or why not.
fn check_track(song: &Song, track: &str) -> Result<(), String> {
    if !song.has_track(track) {
        return Err(format!("There is no track {track}."));
    }
    match song.instrument(track) {
        Some(p) if p.id == "builtin:synth" => Ok(()),
        _ => Err(format!("{track} doesn't play the built-in synth.")),
    }
}

/// Open the synth window of `track`, or bring it up when it is open. When the synth windows are
/// hidden, they are all shown again. A test run (MUSIC_EDITOR_WINDOW) opens it beside the app
/// without taking the focus.
#[tauri::command]
pub async fn synth_window(app: AppHandle, track: String) -> Result<(), String> {
    let path = app.state::<App>().open.lock().unwrap().clone().ok_or("No project is open.")?;
    let song = Song::load(&path)?;
    check_track(&song, &track)?;
    let quiet = crate::panels::test_run().is_some();
    let entry = {
        let mut reg = windows();
        let unhidden = reg.set_shown(true);
        let others = reg.built();
        let had = reg.by_track(&track).cloned();
        let entry = if had.is_none() { Some(reg.add(&track)) } else { None };
        drop(reg);
        if unhidden {
            show_all(&app, &others);
            emit_list(&app);
        }
        match (had, entry) {
            (Some(e), _) => {
                if let Some(w) = app.get_webview_window(&e.label) {
                    bring_up(&w);
                }
                // else it is being made by an earlier call
                return Ok(());
            }
            (None, Some(e)) => e,
            (None, None) => return Ok(()),
        }
    };
    let made = build(&app, &entry, &track, quiet);
    match made {
        Ok(()) => {
            if let Some(e) = windows().by_label_mut(&entry.label) {
                e.built = true;
                e.opened = Instant::now();
            }
            emit_list(&app);
            Ok(())
        }
        Err(e) => {
            windows().remove(&entry.label);
            Err(e)
        }
    }
}

fn build(app: &AppHandle, entry: &Entry, track: &str, quiet: bool) -> Result<(), String> {
    let (p, scale) = place_for(app, entry.step);
    let min = MIN_SIZE;
    let mut b = tauri::WebviewWindowBuilder::new(app, &entry.label, tauri::WebviewUrl::App("index.html".into()))
        .title(format!("{track} - Synth"))
        .resizable(true)
        .min_inner_size(min.0, min.1)
        .position(p.x as f64 / scale, p.y as f64 / scale)
        .inner_size(p.w as f64 / scale, p.h as f64 / scale);
    // above the main window, minimized and shown again with it, as plugin windows are
    if let Some(main) = app.get_webview_window("main") {
        b = b.parent(&main).map_err(|e| e.to_string())?;
    }
    if quiet {
        b = b.focused(false);
    }
    let win = b.build().map_err(|e| e.to_string())?;
    // once more in physical pixels, now the window is on its monitor, with its real frame
    let frame = match (win.outer_size(), win.inner_size()) {
        (Ok(o), Ok(i)) => (o.width.saturating_sub(i.width), o.height.saturating_sub(i.height)),
        _ => scaled(FRAME_GUESS, scale),
    };
    let s = win.scale_factor().unwrap_or(scale);
    let p = match monitor_at(app, p.x, p.y) {
        Some(m) => fit_inside(p, frame, scaled(MIN_SIZE, s), work_of(&m)),
        None => p,
    };
    let _ = win.set_position(PhysicalPosition::new(p.x, p.y));
    let _ = win.set_size(PhysicalSize::new(p.w, p.h));
    Ok(())
}

/// The track of the calling window: Some in a synth window, None in any other.
#[tauri::command]
pub fn synth_window_track(window: Window) -> Option<String> {
    windows().track_of(window.label())
}

/// The calling synth window's track has a new name: the window goes on with it. False when the
/// caller isn't a synth window or another window has that track already.
#[tauri::command]
pub fn synth_window_retrack(app: AppHandle, window: Window, track: String) -> bool {
    let done = windows().retrack(window.label(), &track);
    if done {
        let _ = window.set_title(&format!("{track} - Synth"));
        emit_list(&app);
    }
    done
}

/// Close the synth window of `track`, if it has one.
#[tauri::command]
pub fn synth_window_close(app: AppHandle, track: String) {
    let label = windows().by_track(&track).map(|e| e.label.clone());
    if let Some(w) = label.and_then(|l| app.get_webview_window(&l)) {
        let _ = w.destroy();
    }
}

/// The tracks that have a synth window now, shown or hidden.
#[tauri::command]
pub fn synth_windows() -> Vec<String> {
    windows().tracks()
}

/// Hide (`show` false) or show (true) every synth window without closing it; no value: hide
/// them when they are shown, else show them. Showing leaves the focus where it is. Returns
/// `synth_windows_shown` after the call (true when there are none); "synth-windows" is sent when
/// that changed.
#[tauri::command]
pub fn synth_windows_show(app: AppHandle, show: Option<bool>) -> bool {
    let mut reg = windows();
    let all = reg.built();
    if all.is_empty() {
        reg.set_shown(true);
        return true;
    }
    let on = show.unwrap_or(!reg.shown());
    let changed = reg.set_shown(on);
    drop(reg);
    if on {
        show_all(&app, &all);
    } else {
        for e in &all {
            if let Some(w) = app.get_webview_window(&e.label) {
                native::hide(&w);
            }
        }
    }
    if changed {
        emit_list(&app);
    }
    on
}

/// Whether the synth windows are shown: true unless they are hidden, and true when there are
/// none.
#[tauri::command]
pub fn synth_windows_shown() -> bool {
    windows().shown()
}

/// Close every synth window (the song was closed).
pub fn close_all(app: &AppHandle) {
    for e in windows().built() {
        if let Some(w) = app.get_webview_window(&e.label) {
            let _ = w.destroy();
        }
    }
}

/// A song was opened: close the windows of tracks that don't play the built-in synth in it (a
/// song saved under a new name keeps them all).
pub fn song_opened(app: &AppHandle, path: &std::path::Path) {
    let open = windows().built();
    if open.is_empty() {
        return;
    }
    let song = Song::load(path).ok();
    for e in open {
        if song.as_ref().is_none_or(|s| check_track(s, &e.track).is_err()) {
            if let Some(w) = app.get_webview_window(&e.label) {
                let _ = w.destroy();
            }
        }
    }
}

fn save_place(app: &AppHandle) {
    let Some(p) = UNSAVED.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
    let Some(s) = app.state::<App>().settings_now() else { return };
    let patch = json!({ "windows": { "synth": { "x": p.x, "y": p.y, "w": p.w, "h": p.h } } });
    if let Err(e) = settings::write_patch(&settings::settings_file(), &s.code, &patch) {
        eprintln!("synth window place not saved: {e}");
    }
}

/// Every window event of the app: a synth window moved or sized by hand keeps its place for the
/// next synth window, and its closing takes it off the list; the main window closing closes the
/// synth windows.
pub fn window_event(window: &Window, event: &WindowEvent) {
    let label = window.label().to_string();
    let app = window.app_handle().clone();
    if label == "main" {
        if let WindowEvent::Destroyed = event {
            close_all(&app);
        }
        return;
    }
    if !label.starts_with(PREFIX) {
        return;
    }
    match event {
        WindowEvent::Moved(_) | WindowEvent::Resized(_) => {
            let opened = windows().by_label_mut(&label).filter(|e| e.built).map(|e| e.opened);
            if opened.is_none_or(|t| t.elapsed() < SETTLE) {
                return;
            }
            if window.is_maximized().unwrap_or(false) || window.is_minimized().unwrap_or(false) {
                return;
            }
            let (Ok(pos), Ok(size)) = (window.outer_position(), window.inner_size()) else { return };
            // a minimized window reports a place far off screen
            if size.width < 200 || size.height < 200 || pos.x < -30000 || pos.y < -30000 {
                return;
            }
            *UNSAVED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Place { x: pos.x, y: pos.y, w: size.width, h: size.height });
            let n = CHANGES.fetch_add(1, Ordering::SeqCst) + 1;
            std::thread::spawn(move || {
                std::thread::sleep(SAVE_AFTER);
                if CHANGES.load(Ordering::SeqCst) == n {
                    save_place(&app);
                }
            });
        }
        WindowEvent::Destroyed => {
            save_place(&app);
            if windows().remove(&label) {
                emit_list(&app);
            }
        }
        _ => {}
    }
}

/// Set parameter `id` of the track's built-in instrument in the live engine now, without
/// changing the song, so a knob is heard while it is dragged (the window commits it to the song
/// on release). The value is clamped to the parameter's range. The song's value comes back when
/// the song changes. False when the track has no built-in instrument playing in the live engine.
#[tauri::command]
pub fn instrument_preview(app: State<App>, track: String, id: u32, value: f64) -> bool {
    match &app.engine {
        Some(e) => e.preview_param(&track, id, value),
        None => false,
    }
}

/// The event `audition_control` plays: "bend" (value -1..1, pitch bend) or "wheel" (value
/// 0..1, the mod wheel, controller 1). None for another kind or a value that is not a number.
pub fn control_event(kind: &str, value: f64) -> Option<Event> {
    if !value.is_finite() {
        return None;
    }
    match kind {
        "bend" => Some(Event::PitchBend { offset: 0, channel: 0, value: value.clamp(-1.0, 1.0) as f32 }),
        "wheel" => Some(Event::Cc { offset: 0, channel: 0, cc: 1, value: value.clamp(0.0, 1.0) as f32 }),
        _ => None,
    }
}

/// Move the pitch bend (`kind` "bend", -1..1) or the mod wheel ("wheel", 0..1) of the track's
/// instrument in the live engine, as `audition_key` plays a key. False when it can't be
/// delivered (no instrument playing there, or another kind).
#[tauri::command]
pub fn audition_control(app: State<App>, track: String, kind: String, value: f64) -> bool {
    let (Some(e), Some(ev)) = (&app.engine, control_event(&kind, value)) else { return false };
    e.play_control(&track, ev)
}

/// The synth's factory wavetables for drawing, in the order of the oscillators' "table" choices:
/// `[{ name, frames: [[96 values in -1..1], ...] }]`, at most 16 cycles evenly spaced over each
/// table, the first and last included.
#[tauri::command]
pub fn synth_tables() -> Value {
    static TABLES: OnceLock<Value> = OnceLock::new();
    TABLES.get_or_init(tables_json).clone()
}

fn tables_json() -> Value {
    Value::Array(music_model::builtin::synth_tables(TABLE_FRAMES, TABLE_SAMPLES).into_iter().map(|(name, frames)| json!({ "name": name, "frames": frames })).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_plain_and_name_their_track() {
        let mut r = Registry::default();
        let a = r.add("Lead: \"big\" / 2");
        let b = r.add("bass");
        assert_eq!(a.label, "synth-1");
        assert_eq!(b.label, "synth-2");
        assert!(a.label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
        assert_eq!(r.track_of("synth-1").as_deref(), Some("Lead: \"big\" / 2"));
        assert_eq!(r.track_of("main"), None);
        assert_eq!(r.track_of("pop-mixer"), None);
        // a window being made is not on the list yet
        assert!(r.tracks().is_empty());
        r.by_label_mut("synth-1").unwrap().built = true;
        r.by_label_mut("synth-2").unwrap().built = true;
        assert_eq!(r.tracks(), vec!["Lead: \"big\" / 2".to_string(), "bass".to_string()]);
        assert!(r.remove("synth-1"));
        assert!(!r.remove("synth-1"));
        assert_eq!(r.tracks(), vec!["bass".to_string()]);
        // a label is never given twice, even after its window closed
        assert_eq!(r.add("Lead").label, "synth-3");
    }

    #[test]
    fn a_window_goes_on_with_its_track_under_a_new_name() {
        let mut r = Registry::default();
        r.add("Lead");
        r.add("Bass");
        assert!(r.retrack("synth-1", "Solo"));
        assert_eq!(r.track_of("synth-1").as_deref(), Some("Solo"));
        assert!(r.by_track("Lead").is_none());
        assert!(!r.retrack("synth-1", "Bass"), "another window has that track");
        assert!(r.retrack("synth-1", "Solo"), "its own name again is fine");
        assert!(!r.retrack("synth-9", "Pad"));
    }

    #[test]
    fn the_windows_are_shown_or_hidden_together() {
        let mut r = Registry::default();
        assert!(r.shown(), "no windows count as shown");
        assert!(!r.set_shown(false), "hiding no windows changes nothing");
        assert!(r.shown());
        r.set_shown(true);
        r.add("a");
        r.by_label_mut("synth-1").unwrap().built = true;
        assert!(r.shown());
        assert!(r.set_shown(false), "hiding them is a change");
        assert!(!r.shown());
        assert!(!r.set_shown(false), "hiding them again is not");
        r.add("b");
        r.by_label_mut("synth-2").unwrap().built = true;
        assert!(!r.shown(), "one state for the set");
        assert!(r.set_shown(true));
        r.set_shown(false);
        r.remove("synth-1");
        r.remove("synth-2");
        assert!(r.shown(), "with the last window gone they count as shown again");
        r.add("c");
        r.by_label_mut("synth-3").unwrap().built = true;
        assert!(r.shown(), "a new window after that is shown");
    }

    #[test]
    fn windows_open_together_take_the_first_free_step() {
        let mut r = Registry::default();
        let steps: Vec<u32> = ["a", "b", "c"].iter().map(|t| r.add(t).step).collect();
        assert_eq!(steps, vec![0, 1, 2]);
        r.remove("synth-2");
        assert_eq!(r.add("d").step, 1);
        assert_eq!(r.add("e").step, 3);
        let mut r = Registry::default();
        r.add("a");
        r.remove("synth-1");
        assert_eq!(r.add("b").step, 0, "alone again: no offset");
    }

    const WORK: (i32, i32, i32, i32) = (-3840, 0, -1280, 1400);

    #[test]
    fn a_window_that_fits_stays_as_asked() {
        let p = Place { x: -3700, y: 60, w: 1180, h: 900 };
        assert_eq!(fit_inside(p, (16, 39), (590, 450), WORK), p);
    }

    #[test]
    fn a_window_moves_back_inside_the_work_area() {
        let p = Place { x: -2000, y: 700, w: 1180, h: 900 };
        assert_eq!(fit_inside(p, (16, 39), (590, 450), WORK), Place { x: -1280 - 1196, y: 1400 - 939, w: 1180, h: 900 });
    }

    #[test]
    fn a_small_work_area_opens_a_smaller_window_fully_on_it() {
        let small = (0, 0, 1024, 728);
        let p = fit_inside(Place { x: 60, y: 60, w: 1180, h: 900 }, (16, 39), (590, 450), small);
        assert_eq!(p, Place { x: 0, y: 0, w: 1008, h: 689 });
        // never under the minimum size: then its top-left corner stays on the work area
        let tiny = (0, 0, 500, 400);
        assert_eq!(fit_inside(Place { x: 60, y: 60, w: 1180, h: 900 }, (16, 39), (590, 450), tiny), Place { x: 0, y: 0, w: 590, h: 450 });
    }

    #[test]
    fn only_a_synth_track_opens_a_synth_window() {
        let song = Song::loads(
            r#"[song]
name = "w"
bpm = 120.0
key = "C minor"
bars = 4

[plugins.i1]
name = "Synth"
id = "builtin:synth"
format = "builtin"

[plugins.i2]
name = "Drum sampler"
id = "builtin:drums"
format = "builtin"

[[tracks]]
name = "lead"
instrument = "i1"

[[tracks]]
name = "drums"
instrument = "i2"

[[tracks]]
name = "audio"
"#,
            None,
        )
        .unwrap();
        assert!(check_track(&song, "lead").is_ok());
        assert_eq!(check_track(&song, "drums").unwrap_err(), "drums doesn't play the built-in synth.");
        assert_eq!(check_track(&song, "audio").unwrap_err(), "audio doesn't play the built-in synth.");
        assert_eq!(check_track(&song, "nope").unwrap_err(), "There is no track nope.");
    }

    #[test]
    fn bend_and_wheel_become_engine_events() {
        assert_eq!(control_event("bend", -0.5), Some(Event::PitchBend { offset: 0, channel: 0, value: -0.5 }));
        assert_eq!(control_event("bend", 3.0), Some(Event::PitchBend { offset: 0, channel: 0, value: 1.0 }));
        assert_eq!(control_event("wheel", 0.25), Some(Event::Cc { offset: 0, channel: 0, cc: 1, value: 0.25 }));
        assert_eq!(control_event("wheel", -1.0), Some(Event::Cc { offset: 0, channel: 0, cc: 1, value: 0.0 }));
        assert_eq!(control_event("wheel", f64::NAN), None);
        assert_eq!(control_event("pressure", 0.5), None);
    }

    #[test]
    fn the_tables_come_in_the_synth_order_with_frames_to_draw() {
        let v = synth_tables();
        let tables = v.as_array().unwrap();
        let names: Vec<&str> = tables.iter().map(|t| t["name"].as_str().unwrap()).collect();
        let choices = music_model::builtin::params("synth").into_iter().find(|q| q.name.ends_with(" table")).unwrap().unit;
        assert_eq!(names.join(", "), choices);
        for t in tables {
            let frames = t["frames"].as_array().unwrap();
            assert!((2..=TABLE_FRAMES).contains(&frames.len()), "{}", t["name"]);
            for f in frames {
                let f = f.as_array().unwrap();
                assert_eq!(f.len(), TABLE_SAMPLES);
                assert!(f.iter().all(|x| x.as_f64().is_some_and(|x| (-1.0..=1.0).contains(&x))));
            }
        }
        // cached: the same value again
        assert_eq!(synth_tables(), v);
    }
}
