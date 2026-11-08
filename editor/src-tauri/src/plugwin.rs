// A hosted plugin's own window (docs/editor.md, "Plugin windows"): the plugin's editor in a plain
// Win32 window of the app, one per plugin of the song. The plugin host process puts the editor
// inside the window it is given (`PluginHandle::open_editor(parent)`, an app-owned HWND), so each
// window has its own thread that made it and handles its messages; the host's open and close calls
// run on that thread, which keeps handling messages while it waits for them.
//
// The window follows the plugin: when the live player launches it again (a song change) or starts
// it again after a crash, the editor opens again in the same window; a plugin that keeps crashing
// and isn't started again closes its window. When the window closes, what was changed in the editor
// goes into the song as one `fx ... set` command (one undo step): the changed values, and a new
// state file when the plugin's state changed (songrender::plugins::editor_changes).
use crate::App;
use music_model::song::{plugin_key_of, Song, INSTRUMENT_FX};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

/// The `[plugins]` key of the plugin at `fx` ("instrument", or the effect's place from 1) on
/// `track`.
pub fn plugin_key(song: &Song, track: &str, fx: &str) -> Result<String, String> {
    let t = song.track(track)?;
    if fx == INSTRUMENT_FX {
        if t.instrument.is_empty() {
            return Err(format!("{track} has no plugin instrument"));
        }
        return Ok(t.instrument.clone());
    }
    let n: usize = fx.parse().map_err(|_| format!("effect '{fx}': use its place in the chain"))?;
    let spec = t.fx.get(n.wrapping_sub(1)).ok_or_else(|| format!("{track} has no effect {fx}"))?;
    plugin_key_of(spec).map(|k| k.to_string()).ok_or_else(|| format!("effect {fx} on {track} is not a plugin"))
}

/// Open the plugin's window (or bring it up when it is open already).
#[tauri::command]
pub async fn plugin_window(app: AppHandle, track: String, fx: String) -> Result<(), String> {
    let path = app.state::<App>().open.lock().unwrap().clone().ok_or("No project is open.")?;
    let song = Song::load(&path)?;
    let key = plugin_key(&song, &track, &fx)?;
    let p = &song.plugins[&key];
    if p.is_builtin() {
        return Err("A built-in instrument has no plugin window.".into());
    }
    let title = format!("{track}: {}", p.name);
    tauri::async_runtime::spawn_blocking(move || win::open(app, key, title)).await.map_err(|e| e.to_string())?
}

/// Close the plugin's window, if it is open; its changes go into the song.
#[tauri::command]
pub fn plugin_window_close(key: String) {
    win::close(&key);
}

/// The plugins whose windows are open, by `[plugins]` key.
#[tauri::command]
pub fn plugin_windows() -> Vec<String> {
    win::open_keys()
}

/// Where a window `w` x `h` at `(x, y)` goes so that all of it lies inside `work` (left, top,
/// right, bottom): it moves only as far as it must. A window bigger than `work` goes to the work
/// area's top-left corner, so its title bar and close button stay on screen.
pub fn fit_to_work_area(x: i32, y: i32, w: i32, h: i32, work: (i32, i32, i32, i32)) -> (i32, i32) {
    let (left, top, right, bottom) = work;
    if w > right - left || h > bottom - top {
        return (left, top);
    }
    (x.clamp(left, right - w), y.clamp(top, bottom - h))
}

/// The biggest editor (the window's client area) that fits `work` around a frame of `frame_w` x
/// `frame_h`.
pub fn max_editor_size(work: (i32, i32, i32, i32), frame_w: i32, frame_h: i32) -> (u32, u32) {
    ((work.2 - work.0 - frame_w).max(1) as u32, (work.3 - work.1 - frame_h).max(1) as u32)
}

/// Put a closed window's changes into the song, and tell the page how it went.
fn write_changes(app: AppHandle, key: String, line: Result<Option<String>, String>) {
    let line = match line {
        Ok(Some(l)) => l,
        Ok(None) => return,
        Err(e) => {
            let _ = app.emit("plugin-window", json!({ "key": key, "ok": false, "error": e }));
            return;
        }
    };
    tauri::async_runtime::spawn(async move {
        let e = crate::projects::edit_lines(&app.state::<App>(), &[line]).await;
        let _ = app.emit("plugin-window", json!({ "key": key, "ok": e.ok, "error": if e.ok { String::new() } else { e.error_line() } }));
    });
}

#[cfg(windows)]
mod win {
    use super::*;
    use plughost::EditorFit;
    use songrender::plugins::{editor_changes, editor_start, live, EditorStart, Live};
    use std::cell::{Cell, RefCell};
    use std::path::PathBuf;
    use std::sync::{mpsc, Mutex};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, GetStockObject, MonitorFromWindow, HBRUSH, BLACK_BRUSH, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    /// Open windows by plugin key; 0 while one is being made.
    static OPEN: Mutex<Vec<(String, isize)>> = Mutex::new(Vec::new());
    const CLASS: &str = "MusicEditorPluginWindow";
    const STYLE: u32 = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    /// How long a window waits for its plugin to be launched again before it closes.
    const GONE_AFTER: Duration = Duration::from_secs(10);

    thread_local! {
        static CLOSING: Cell<bool> = const { Cell::new(false) };
        /// The plugin in this thread's window, for the window procedure.
        static CURRENT: RefCell<Option<Live>> = const { RefCell::new(None) };
        /// A new scale couldn't reach the plugin yet (its handle was busy): the timer retries.
        static RESCALE: Cell<bool> = const { Cell::new(false) };
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn open_keys() -> Vec<String> {
        OPEN.lock().unwrap().iter().filter(|x| x.1 != 0).map(|x| x.0.clone()).collect()
    }

    fn forget(key: &str) {
        OPEN.lock().unwrap().retain(|x| x.0 != key);
    }

    pub fn close(key: &str) {
        let h = OPEN.lock().unwrap().iter().find(|x| x.0 == key).map(|x| x.1);
        if let Some(h) = h.filter(|h| *h != 0) {
            unsafe { PostMessageW(h as HWND, WM_CLOSE, 0, 0) };
        }
    }

    /// Opened by a test run of the app (MUSIC_EDITOR_WINDOW): beside the app's window, without
    /// taking focus.
    fn test_place() -> Option<(i32, i32)> {
        let v = std::env::var("MUSIC_EDITOR_WINDOW").ok()?;
        let n: Vec<i32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
        (n.len() >= 2).then(|| (n[0] + 40, n[1] + 40))
    }

    pub fn open(app: AppHandle, key: String, title: String) -> Result<(), String> {
        {
            let mut o = OPEN.lock().unwrap();
            if let Some(&(_, h)) = o.iter().find(|x| x.0 == key) {
                if h != 0 {
                    unsafe {
                        ShowWindow(h as HWND, SW_SHOWNOACTIVATE);
                        SetWindowPos(h as HWND, HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                }
                return Ok(());
            }
            o.push((key.clone(), 0));
        }
        let owner = app.webview_windows().get("main").and_then(|w| w.hwnd().ok()).map(|h| h.0 as isize).unwrap_or(0);
        let (tx, rx) = mpsc::channel();
        let k = key.clone();
        let spawned = std::thread::Builder::new().name(format!("plugin window {key}")).spawn(move || run(app, k, title, owner, tx));
        if let Err(e) = spawned {
            forget(&key);
            return Err(e.to_string());
        }
        rx.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|_| Err("The plugin window didn't open.".into()))
    }

    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == WM_CLOSE {
            // closed in the message loop: the plugin's editor goes first
            CLOSING.with(|c| c.set(true));
            return 0;
        }
        if msg == WM_DPICHANGED {
            // moved to a monitor with another scale: Windows suggests a rect there
            let r = *(l as *const RECT);
            SetWindowPos(hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            rescale(hwnd);
            return 0;
        }
        DefWindowProcW(hwnd, msg, w, l)
    }

    unsafe fn make_window(title: &str, owner: isize) -> Result<HWND, String> {
        let inst = GetModuleHandleW(std::ptr::null());
        let class = wide(CLASS);
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: inst,
            hIcon: std::ptr::null_mut(),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH,
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        // a second registration fails harmlessly: the class is there
        RegisterClassW(&wc);
        let (x, y) = test_place().unwrap_or((CW_USEDEFAULT, CW_USEDEFAULT));
        let t = wide(title);
        let ex = if test_place().is_some() { WS_EX_NOACTIVATE } else { 0 };
        let h = CreateWindowExW(ex, class.as_ptr(), t.as_ptr(), STYLE, x, y, 400, 300, owner as HWND, std::ptr::null_mut(), inst, std::ptr::null());
        if h.is_null() {
            return Err("The plugin window couldn't be made.".into());
        }
        Ok(h)
    }

    /// The outer size of a window with a client area of `w` x `h`, at the window's own DPI.
    unsafe fn outer_size(hwnd: HWND, w: i32, h: i32) -> (i32, i32) {
        let mut r = RECT { left: 0, top: 0, right: w, bottom: h };
        AdjustWindowRectExForDpi(&mut r, STYLE, 0, GetWindowLongW(hwnd, GWL_EXSTYLE) as u32, GetDpiForWindow(hwnd));
        (r.right - r.left, r.bottom - r.top)
    }

    /// The work area (left, top, right, bottom) of the monitor the window is on.
    unsafe fn work_area(hwnd: HWND) -> (i32, i32, i32, i32) {
        let mut m: MONITORINFO = std::mem::zeroed();
        m.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut m);
        let w = m.rcWork;
        (w.left, w.top, w.right, w.bottom)
    }

    /// What the plugin's editor gets to know about this window.
    unsafe fn editor_fit(hwnd: HWND) -> EditorFit {
        let (fw, fh) = outer_size(hwnd, 0, 0);
        EditorFit { scale: Some(GetDpiForWindow(hwnd) as f64 / 96.0), max_size: Some(max_editor_size(work_area(hwnd), fw, fh)) }
    }

    /// Size the window so the editor (`w` x `h`) fills its client area exactly, and keep the whole
    /// window inside the monitor's work area.
    unsafe fn fit(hwnd: HWND, w: u32, h: u32) {
        let (ww, wh) = outer_size(hwnd, w as i32, h as i32);
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        GetWindowRect(hwnd, &mut r);
        let (x, y) = fit_to_work_area(r.left, r.top, ww, wh, work_area(hwnd));
        SetWindowPos(hwnd, std::ptr::null_mut(), x, y, ww, wh, SWP_NOZORDER | SWP_NOACTIVATE);
    }

    /// Pass the window's new scale and monitor limit to the plugin, and fit the window to what it
    /// answers. The handle may be busy (the window opening): the timer retries.
    unsafe fn rescale(hwnd: HWND) {
        let Some(live) = CURRENT.with(|c| c.borrow().clone()) else { return };
        let Ok(h) = live.try_lock() else {
            RESCALE.with(|r| r.set(true));
            return;
        };
        if let Ok((w, hgt)) = h.fit_editor(editor_fit(hwnd)) {
            if w > 0 && hgt > 0 {
                fit(hwnd, w, hgt);
            }
        }
    }

    /// The window follows the editor's size when the plugin resizes it.
    unsafe fn follow_child(hwnd: HWND) {
        let child = GetWindow(hwnd, GW_CHILD);
        if child.is_null() {
            return;
        }
        let (mut c, mut k) = (RECT { left: 0, top: 0, right: 0, bottom: 0 }, RECT { left: 0, top: 0, right: 0, bottom: 0 });
        GetClientRect(hwnd, &mut c);
        GetWindowRect(child, &mut k);
        let (w, h) = (k.right - k.left, k.bottom - k.top);
        if w > 0 && h > 0 && (w != c.right || h != c.bottom) {
            fit(hwnd, w as u32, h as u32);
        }
    }

    fn open_editor(live: &Live, hwnd: HWND) -> Result<(EditorStart, (u32, u32)), String> {
        let h = live.lock().unwrap();
        let size = h.open_editor(hwnd as u64, unsafe { editor_fit(hwnd) }).map_err(|e| e.to_string())?;
        // read after the editor opens: a plugin may rewrite its state while opening (window size,
        // scale), and that isn't an edit
        Ok((editor_start(&h), size))
    }

    fn song_path(app: &AppHandle) -> Option<PathBuf> {
        app.state::<App>().open.lock().unwrap().clone()
    }

    fn run(app: AppHandle, key: String, title: String, owner: isize, tx: mpsc::Sender<Result<(), String>>) {
        let Some((mut cur, mut gen)) = live(&key) else {
            forget(&key);
            let _ = tx.send(Err("The plugin isn't running.".into()));
            return;
        };
        let opened_in = song_path(&app);
        unsafe {
            let hwnd = match make_window(&title, owner) {
                Ok(h) => h,
                Err(e) => {
                    forget(&key);
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            CURRENT.with(|c| *c.borrow_mut() = Some(cur.clone()));
            let (mut start, (w, h)) = match open_editor(&cur, hwnd) {
                Ok(x) => x,
                Err(e) => {
                    DestroyWindow(hwnd);
                    forget(&key);
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            fit(hwnd, w, h);
            ShowWindow(hwnd, if test_place().is_some() { SW_SHOWNOACTIVATE } else { SW_SHOW });
            if let Some(o) = OPEN.lock().unwrap().iter_mut().find(|x| x.0 == key) {
                o.1 = hwnd as isize;
            }
            SetTimer(hwnd, 1, 250, None);
            let _ = tx.send(Ok(()));
            let mut lost: Option<Instant> = None;
            let mut gone = false;
            let mut msg: MSG = std::mem::zeroed();
            loop {
                if CLOSING.with(|c| c.get()) {
                    break;
                }
                if GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) <= 0 {
                    break;
                }
                if msg.message == WM_TIMER && msg.hwnd == hwnd {
                    match live(&key) {
                        Some((h, g)) if g != gen => {
                            // launched again: the editor opens in the same window
                            cur = h;
                            gen = g;
                            lost = None;
                            CURRENT.with(|c| *c.borrow_mut() = Some(cur.clone()));
                            if let Ok((s, (w, h))) = open_editor(&cur, hwnd) {
                                start = s;
                                fit(hwnd, w, h);
                            }
                        }
                        Some(_) => {
                            lost = None;
                            if RESCALE.with(|r| r.replace(false)) {
                                rescale(hwnd);
                            }
                            follow_child(hwnd);
                        }
                        None => {
                            // a plugin that crashed and isn't started again: closed at once
                            let given_up = cur.try_lock().map(|h| h.crashed()).unwrap_or(false);
                            let t = *lost.get_or_insert_with(Instant::now);
                            if given_up || t.elapsed() > GONE_AFTER {
                                gone = true;
                                break;
                            }
                        }
                    }
                    continue;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            KillTimer(hwnd, 1);
            OPEN.lock().unwrap().iter_mut().filter(|x| x.0 == key).for_each(|x| x.1 = 0);
            let line = {
                let h = cur.lock().unwrap();
                let path = song_path(&app);
                let line = if gone || path.is_none() || path != opened_in {
                    Ok(None)
                } else {
                    let p = path.unwrap();
                    Song::load(&p).and_then(|song| editor_changes(&song, Some(&p), &key, &h, &start))
                };
                if !gone {
                    let _ = h.close_editor();
                }
                line
            };
            DestroyWindow(hwnd);
            forget(&key);
            write_changes(app, key, line);
        }
    }
}

#[cfg(not(windows))]
mod win {
    use super::*;
    pub fn open(_: AppHandle, _: String, _: String) -> Result<(), String> {
        Err("Plugin windows need Windows.".into())
    }
    pub fn close(_: &str) {}
    pub fn open_keys() -> Vec<String> {
        vec![]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mixer::knob_values;
    use music_model::seams::{PluginDesc, PluginParamDesc, Plugins, SR};

    const SONG: &str = r#"[song]
name = "w"
bpm = 120.0
key = "C minor"
bars = 4

[plugins.s1]
name = "Test sine"
id = "vst3:internal:sine"
format = "vst3"
params = [
  { id = 1, name = "Pitch", value = 3.0 },
]

[plugins.d1]
name = "Test delay"
id = "vst3:internal:delay"
format = "vst3"

[[tracks]]
name = "keys"
instrument = "s1"
fx = ["eq bell 2kHz -3dB", "plugin d1", "filter hp 300Hz bypass"]

[[tracks]]
name = "dry"
"#;

    /// The test sine's values as the plugin list gives them.
    struct Sine;
    impl Plugins for Sine {
        fn list(&mut self) -> SR<Vec<PluginDesc>> {
            Ok(vec![])
        }
        fn params(&mut self, _: &str) -> SR<Vec<PluginParamDesc>> {
            let p = |id: u32, name: &str, min: f64, max: f64, default: f64, read_only: bool| PluginParamDesc {
                id,
                name: name.into(),
                unit: String::new(),
                min,
                max,
                default,
                steps: 0,
                read_only,
                group: String::new(),
            };
            Ok(vec![p(0, "Gain", 0.0, 1.0, 0.5, false), p(1, "Pitch", -12.0, 12.0, 0.0, false), p(2, "Meter", 0.0, 1.0, 0.0, true)])
        }
        fn presets(&mut self, _: &str) -> SR<Vec<String>> {
            Ok(vec![])
        }
        fn preset_state(&mut self, _: &str, _: &str) -> SR<Vec<u8>> {
            Ok(vec![])
        }
    }

    fn song() -> Song {
        Song::loads(SONG, None).unwrap()
    }

    #[test]
    fn the_window_finds_the_plugin_by_instrument_or_chain_place() {
        let s = song();
        assert_eq!(plugin_key(&s, "keys", "instrument").unwrap(), "s1");
        assert_eq!(plugin_key(&s, "keys", "2").unwrap(), "d1");
        assert!(plugin_key(&s, "keys", "1").unwrap_err().contains("not a plugin"));
        assert!(plugin_key(&s, "keys", "4").unwrap_err().contains("no effect 4"));
        assert!(plugin_key(&s, "keys", "0").is_err());
        assert!(plugin_key(&s, "dry", "instrument").unwrap_err().contains("no plugin instrument"));
        assert!(plugin_key(&s, "nope", "instrument").is_err());
    }

    const WORK: (i32, i32, i32, i32) = (-3840, 0, 0, 2088);

    #[test]
    fn a_window_inside_the_work_area_stays_where_it_is() {
        assert_eq!(fit_to_work_area(-3800, 40, 2412, 1532, WORK), (-3800, 40));
    }

    #[test]
    fn a_window_past_the_work_area_moves_back_in() {
        // past the bottom and the right edge
        assert_eq!(fit_to_work_area(-3800, 800, 2400, 1500, WORK), (-3800, 588));
        assert_eq!(fit_to_work_area(-1000, 40, 2400, 1500, WORK), (-2400, 40));
        // above and left of it
        assert_eq!(fit_to_work_area(-3900, -20, 2400, 1500, WORK), (-3840, 0));
    }

    #[test]
    fn a_window_bigger_than_the_work_area_goes_to_its_top_left() {
        assert_eq!(fit_to_work_area(-3800, 40, 4000, 1000, WORK), (-3840, 0));
        assert_eq!(fit_to_work_area(-3800, 40, 1000, 2200, WORK), (-3840, 0));
    }

    #[test]
    fn the_biggest_editor_leaves_room_for_the_frame() {
        assert_eq!(max_editor_size(WORK, 22, 56), (3818, 2032));
    }

    #[test]
    fn no_window_is_open_until_one_is_asked_for() {
        assert!(plugin_windows().is_empty());
        // closing a window that isn't open does nothing
        plugin_window_close("s1".into());
    }

    #[test]
    fn an_effect_shows_its_values_with_choices() {
        let v = knob_values(&song(), "keys", "1", &mut Sine).unwrap();
        assert_eq!(v["kind"], "effect");
        assert_eq!(v["name"], "eq");
        let ps = v["params"].as_array().unwrap();
        let get = |n: &str| ps.iter().find(|p| p["name"] == n).unwrap().clone();
        assert_eq!(get("mode")["value"], "bell");
        assert_eq!(get("mode")["choices"].as_array().unwrap().len(), 5);
        assert_eq!(get("freq")["value"], 2000.0);
        assert_eq!(get("freq")["auto"], true);
        assert_eq!(get("freq")["whole"], false);
        assert_eq!(get("gain")["value"], -3.0);
        assert_eq!(get("q")["default"], 0.7071);
        // a bypassed effect still shows its values
        let f = knob_values(&song(), "keys", "3", &mut Sine).unwrap();
        assert_eq!(f["params"].as_array().unwrap().iter().find(|p| p["name"] == "cutoff").unwrap()["value"], 300.0);
    }

    #[test]
    fn a_plugin_shows_the_song_values_then_its_defaults_without_read_only_ones() {
        let v = knob_values(&song(), "keys", "instrument", &mut Sine).unwrap();
        assert_eq!(v["kind"], "plugin");
        assert_eq!(v["key"], "s1");
        assert_eq!(v["open"], false);
        let ps = v["params"].as_array().unwrap();
        assert_eq!(ps.iter().map(|p| p["id"].as_u64().unwrap()).collect::<Vec<_>>(), vec![0, 1]);
        assert_eq!(ps[0]["value"], 0.5);
        assert_eq!(ps[0]["set"], false);
        assert_eq!(ps[1]["value"], 3.0);
        assert_eq!(ps[1]["set"], true);
        let d = knob_values(&song(), "keys", "2", &mut Sine).unwrap();
        assert_eq!(d["key"], "d1");
        assert!(knob_values(&song(), "keys", "9", &mut Sine).is_err());
    }

    /// A plugin that lists presets.
    struct Presets(Vec<String>);
    impl Plugins for Presets {
        fn list(&mut self) -> SR<Vec<PluginDesc>> {
            Ok(vec![])
        }
        fn params(&mut self, _: &str) -> SR<Vec<PluginParamDesc>> {
            Ok(vec![])
        }
        fn presets(&mut self, _: &str) -> SR<Vec<String>> {
            Ok(self.0.clone())
        }
        fn preset_state(&mut self, _: &str, _: &str) -> SR<Vec<u8>> {
            Ok(vec![])
        }
    }

    #[test]
    fn a_plugin_lists_its_presets_with_the_ones_starred() {
        let f = std::env::temp_dir().join(format!("preset-list-{}.toml", std::process::id()));
        let _ = std::fs::remove_file(&f);
        let mut ps = Presets(vec!["Pad/Warm".into(), "Lead".into()]);
        let v = crate::mixer::preset_list(&song(), "keys", "instrument", &mut ps, &f);
        assert_eq!(v["names"], serde_json::json!(["Pad/Warm", "Lead"]));
        assert_eq!(v["favourites"], serde_json::json!([]));
        editor_core::settings::set_favourite(&f, std::path::Path::new("C:/code"), "vst3:internal:sine", "Lead", true).unwrap();
        editor_core::settings::set_favourite(&f, std::path::Path::new("C:/code"), "vst3:internal:sine", "Gone", true).unwrap();
        let v = crate::mixer::preset_list(&song(), "keys", "instrument", &mut ps, &f);
        assert_eq!(v["favourites"], serde_json::json!(["Lead"]));
        // stars are per plugin: the delay has none
        assert_eq!(crate::mixer::preset_list(&song(), "keys", "2", &mut ps, &f)["favourites"], serde_json::json!([]));
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn no_presets_means_nothing_to_show() {
        let f = std::env::temp_dir().join("preset-none.toml");
        let none = serde_json::json!({ "names": [], "favourites": [], "state": "" });
        assert_eq!(crate::mixer::preset_list(&song(), "keys", "instrument", &mut Presets(vec![]), &f), none);
        // a built-in effect, a missing place and a missing track
        assert_eq!(crate::mixer::preset_list(&song(), "keys", "1", &mut Presets(vec!["A".into()]), &f), none);
        assert_eq!(crate::mixer::preset_list(&song(), "keys", "9", &mut Presets(vec!["A".into()]), &f), none);
        assert_eq!(crate::mixer::preset_list(&song(), "nope", "instrument", &mut Presets(vec!["A".into()]), &f), none);
    }
}
