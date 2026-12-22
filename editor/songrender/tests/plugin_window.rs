//! A plugin's own window, with the plugin host's built-in test sine (no installed plugins needed;
//! build `music-plughost` first: `cargo build -p music-plughost`). Covers the window parts of
//! src/plugins.rs: the live device of each plugin key (`live`, a new launch number when it is
//! launched again, gone once the engine frees it), the editor call's error for a plugin with no
//! editor, and what was changed in the plugin's window going into the song as one `fx ... set`
//! command (`editor_start`, `editor_changes`): the changed values and the new state file.
//!
//! The test sine has no editor, so its values are changed from the control side, the way the
//! host passes on a knob turned in a plugin's editor.
//!
//! Run: cargo test -p music-songrender --test plugin_window

#![cfg(windows)]

#[path = "../../test_support/tools.rs"]
mod tools;
use music_model::commands::{tokenize, Env, Session};
use music_model::seams::Backends;
use music_model::settings::{Settings, MCP_PORT};
use music_model::song::Song;
use plughost::{Format, Kind};
use songrender::plugins::{add_plugins, catalog, editor_changes, editor_start, live, scan_cache_path};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Mutex, Once};

/// The live device list and the registry are process-wide; these tests run one at a time.
static SERIAL: Mutex<()> = Mutex::new(());

fn sine() -> plugdev::PluginEntry {
    plugdev::PluginEntry {
        id: "vst3:internal:sine".into(),
        name: "Test sine".into(),
        vendor: "music-plughost".into(),
        version: "1".into(),
        kind: Kind::Instrument,
        category: String::new(),
        format: Format::Internal,
        path: "internal:sine".into(),
        class_id: "internal.sine".into(),
        inputs: 0,
        outputs: 2,
        aux_input: false,
    }
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("music-plugwin-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn setup() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // the parameter lists are cached under LOCALAPPDATA: a scratch one, the plugin list read
        // where it is
        let scan = scan_cache_path();
        std::env::set_var("MUSIC_PLUGIN_SCAN", scan);
        std::env::set_var("LOCALAPPDATA", scratch("cache"));
        music_model::seams::set_plugins(catalog);
        add_plugins(vec![sine()]).unwrap();
    });
}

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
  { id = 1, name = "Pitch", value = 0.0 },
]

[[tracks]]
name = "keys"
instrument = "s1"
"#;

fn song_file(name: &str) -> PathBuf {
    let d = scratch(name);
    let p = d.join("w.song.toml");
    std::fs::write(&p, SONG).unwrap();
    p
}

/// The live device of the song's plugin `s1`, as the live player launches it.
fn launch(song: &Song) -> Box<dyn engine::Device> {
    let p = &song.plugins["s1"];
    let (dev, ids, _) = songrender::plugins::device(song, "keys", p, engine::DeviceKind::Instrument, false);
    assert_eq!(ids, vec![0, 1, 2], "the test sine launched: {:?}", songrender::plugins::take_notes());
    dev
}

/// Run a command line on the song file, as the app's `edit` does.
fn run(path: &Path, line: &str) -> Vec<String> {
    let dir = path.parent().unwrap().to_path_buf();
    let st = Settings {
        tools: dir.join("tools"),
        projects: dir.join("projects"),
        sample_folders: vec![],
        instrument_folders: vec![],
        plugin_folders: vec![],
        song_folders: vec![dir.clone()],
        reports: dir.join("reports"),
        mcp_port: MCP_PORT,
        file: None,
        code: dir.clone(),
    };
    let mut s = Session::new(path, Some("user"), Rc::new(Env::new(st)), Rc::new(RefCell::new(Backends::none()))).unwrap();
    s.run(&tokenize(line).unwrap()).unwrap_or_else(|e| panic!("'{line}' failed: {e}"))
}

#[test]
fn the_live_device_is_found_by_key_and_follows_a_new_launch() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let song = Song::loads(SONG, None).unwrap();
    let dev = launch(&song);
    let (_, first) = live("s1").expect("the live device is kept by its key");
    assert!(live("nope").is_none());
    let dev2 = launch(&song);
    let (_, second) = live("s1").unwrap();
    assert!(second > first, "a new launch has a new number");
    drop(dev);
    assert_eq!(live("s1").unwrap().1, second, "the old device going leaves the new one");
    drop(dev2);
    assert!(live("s1").is_none(), "a device the engine freed is not offered");
}

#[test]
fn a_plugin_with_no_editor_says_so_and_stays_usable() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let song = Song::loads(SONG, None).unwrap();
    let _dev = launch(&song);
    let (h, _) = live("s1").unwrap();
    let h = h.lock().unwrap();
    let e = h.open_editor(0, plughost::EditorFit::default()).expect_err("the test sine has no editor");
    assert!(e.to_string().contains("no editor"), "{e}");
    h.close_editor().unwrap();
    assert!(h.is_alive());
    assert!(h.remote().values().unwrap().len() == 3);
}

#[test]
fn changes_in_the_plugin_window_go_into_the_song_as_one_command() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let path = song_file("changes");
    let song = Song::load(&path).unwrap();
    let _dev = launch(&song);
    let (h, _) = live("s1").unwrap();
    let h = h.lock().unwrap();
    let start = editor_start(&h);
    // nothing changed: no command
    assert_eq!(editor_changes(&song, Some(&path), "s1", &h, &start).unwrap(), None);
    // the gain knob turned in the plugin's window (normalized 0.8 = plain 0.8), the read-only
    // meter left out
    h.remote().set_param(0, 0.8).unwrap();
    let line = editor_changes(&song, Some(&path), "s1", &h, &start).unwrap().expect("a change");
    let state = h.save_state().unwrap();
    let file = music_model::song::state_file_name("s1", &state);
    assert_eq!(line, format!("fx keys set instrument state={file} 0=0.8"));
    assert_eq!(std::fs::read(music_model::song::plugins_dir(&path).join(&file)).unwrap(), state, "the state file is beside the song");
    // one command: one undo step
    run(&path, &line);
    let after = Song::load(&path).unwrap();
    let p = &after.plugins["s1"];
    assert_eq!(p.state, file);
    assert_eq!(p.param(0).map(|q| q.value.v), Some(0.8));
    assert_eq!(p.param(0).map(|q| q.name.as_str()), Some("Gain"));
    assert_eq!(p.param(1).map(|q| q.value.v), Some(0.0), "the song's other values stay");
    run(&path, "undo");
    let back = Song::load(&path).unwrap();
    assert_eq!(back.plugins["s1"].state, "");
    assert!(back.plugins["s1"].param(0).is_none());
}

#[test]
fn a_changed_value_is_written_as_its_plain_value() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let path = song_file("plain");
    let song = Song::load(&path).unwrap();
    let _dev = launch(&song);
    let (h, _) = live("s1").unwrap();
    let h = h.lock().unwrap();
    let start = editor_start(&h);
    // pitch is -12..12 semitones: normalized 0.75 is +6
    h.remote().set_param(1, 0.75).unwrap();
    let line = editor_changes(&song, Some(&path), "s1", &h, &start).unwrap().unwrap();
    assert!(line.ends_with(" 1=6"), "{line}");
    // without a song path the state can't be written; the values still go
    let line = editor_changes(&song, None, "s1", &h, &start).unwrap().unwrap();
    assert_eq!(line, "fx keys set instrument 1=6");
}

// ------------------------------------------------------------------ a real plugin's editor

/// Surge XT's VST3 bundle: `SURGE_VST3`, or where the tools folder has it.
fn surge_vst3() -> String {
    std::env::var("SURGE_VST3").unwrap_or_else(|_| tools::tools_dir().join(r"surge-xt\Surge Synth Team\Surge XT.vst3").to_string_lossy().into_owned())
}

mod window {
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    unsafe extern "system" fn proc_(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }

    /// A window of this process at (x, y) that never takes focus, as the app's plugin window
    /// opens in a test run.
    pub fn create(x: i32, y: i32, w: i32, h: i32) -> HWND {
        unsafe {
            let class = wide("SongrenderPluginWindowTest");
            let hinst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: hinst, lpszClassName: class.as_ptr(), hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH, ..std::mem::zeroed() };
            RegisterClassW(&wc);
            let title = wide("Plugin window test");
            let hwnd = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, class.as_ptr(), title.as_ptr(), WS_POPUP | WS_CLIPCHILDREN, x, y, w, h, std::ptr::null_mut(), std::ptr::null_mut(), hinst, std::ptr::null());
            assert!(!hwnd.is_null());
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            hwnd
        }
    }

    pub fn fit(hwnd: HWND, w: u32, h: u32) {
        unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, w as i32, h as i32, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
    }

    pub fn pump_for(ms: u64) {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < end {
            plughost::win::pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    pub fn foreground_pid() -> u32 {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
        pid
    }

    pub fn rect(hwnd: HWND) -> RECT {
        let mut r: RECT = unsafe { std::mem::zeroed() };
        unsafe { GetWindowRect(hwnd, &mut r) };
        r
    }

    pub fn child_count(hwnd: HWND) -> usize {
        unsafe extern "system" fn count(_h: HWND, l: LPARAM) -> windows_sys::core::BOOL {
            *(l as *mut usize) += 1;
            1
        }
        let mut n = 0usize;
        unsafe { EnumChildWindows(hwnd, Some(count), &mut n as *mut usize as LPARAM) };
        n
    }

    pub fn destroy(hwnd: HWND) {
        unsafe { DestroyWindow(hwnd) };
    }
}

/// The window path of the app with a real plugin: Surge XT (VST3) as a song's instrument,
/// launched as the live player launches it, its editor opened through the live device's handle
/// in a window on the left monitor that never takes focus, then closed. Nothing plays.
///
/// Run: cargo test -p music-songrender --test plugin_window -- --ignored --nocapture
#[test]
#[ignore = "needs Surge XT and the left monitor"]
fn a_real_plugin_editor_opens_in_a_window_and_closes() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let opts = plughost::scan::ScanOptions { exe: songrender::plugins::host_exe(), ..Default::default() };
    let report = plughost::scan::scan(&scratch("surge-scan").join("scan.json"), &[], &[(surge_vst3(), Format::Vst3)], &opts).expect("the scan runs");
    let reg = plugdev::PluginRegistry::from_scan(&report.entries);
    let entry = reg.entries.iter().find(|e| e.name == "Surge XT" && e.format == Format::Vst3).cloned().unwrap_or_else(|| panic!("no Surge XT VST3 at {}: {:?}", surge_vst3(), reg.entries));
    let id = entry.id.clone();
    add_plugins(vec![entry]).unwrap();
    let text = format!("[song]\nname = \"w\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 4\n\n[plugins.sx]\nname = \"Surge XT\"\nid = \"{id}\"\nformat = \"vst3\"\n\n[[tracks]]\nname = \"keys\"\ninstrument = \"sx\"\n");
    let song = Song::loads(&text, None).unwrap();
    let (mut dev, ids, _) = songrender::plugins::device(&song, "keys", &song.plugins["sx"], engine::DeviceKind::Instrument, false);
    assert!(!ids.is_empty(), "Surge XT launched: {:?}", songrender::plugins::take_notes());
    dev.prepare(48000.0, 256);
    let (h, _) = live("sx").expect("the live device is kept by its key");
    let h = h.lock().unwrap();
    let parent = window::create(-3840 + 80, 80, 400, 300);
    let t = std::time::Instant::now();
    let (w, hgt) = h.open_editor(parent as u64, plughost::EditorFit::default()).expect("the editor opens");
    println!("Surge XT editor {w} x {hgt}, opened in {:?}", t.elapsed());
    assert!(w > 0 && hgt > 0, "the editor has a size: {w} x {hgt}");
    window::fit(parent, w, hgt);
    window::pump_for(1500);
    assert!(window::child_count(parent) >= 1, "the editor is a child of the window");
    let r = window::rect(parent);
    println!("window at {} {} to {} {}", r.left, r.top, r.right, r.bottom);
    assert!(r.left >= -3840 && r.right <= -1280, "on the left monitor: {} to {}", r.left, r.right);
    let fg = window::foreground_pid();
    assert!(fg != std::process::id() && fg != h.remote().host().pid(), "the window or the plugin took focus (pid {fg})");
    h.close_editor().expect("the editor closes");
    window::pump_for(200);
    assert_eq!(window::child_count(parent), 0, "the editor is gone from the window");
    window::destroy(parent);
    assert!(h.is_alive(), "the plugin runs on after its editor closed");
    drop(h);
    drop(dev);
}

/// Opening a plugin's window and closing it with no edit must not change the song. Plugins may
/// rewrite their state while the editor opens (window size, scale), so this shows what moves when.
/// Run: cargo test -p music-songrender --test plugin_window -- --ignored --nocapture no_edit
#[test]
#[ignore = "needs Surge XT and the left monitor"]
fn a_real_editor_closed_with_no_edit_changes_nothing() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    setup();
    let vst3 = surge_vst3();
    let clap = vst3.replace(".vst3", ".clap");
    for (bundle, format, word) in [(vst3, Format::Vst3, "vst3"), (clap, Format::Clap, "clap")] {
        let opts = plughost::scan::ScanOptions { exe: songrender::plugins::host_exe(), ..Default::default() };
        let report = plughost::scan::scan(&scratch(&format!("surge-scan-{word}")).join("scan.json"), &[], &[(bundle.clone(), format)], &opts).expect("the scan runs");
        let reg = plugdev::PluginRegistry::from_scan(&report.entries);
        let entry = reg.entries.iter().find(|e| e.name == "Surge XT" && e.format == format).cloned().unwrap_or_else(|| panic!("no Surge XT at {bundle}: {:?}", reg.entries));
        let id = entry.id.clone();
        add_plugins(vec![entry]).unwrap();
        let path = scratch(&format!("no-edit-{word}")).join("w.song.toml");
        let text = format!("[song]\nname = \"w\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 4\n\n[plugins.sx]\nname = \"Surge XT\"\nid = \"{id}\"\nformat = \"{word}\"\n\n[[tracks]]\nname = \"keys\"\ninstrument = \"sx\"\n");
        std::fs::write(&path, &text).unwrap();
        let song = Song::load(&path).unwrap();
        let (mut dev, ids, _) = songrender::plugins::device(&song, "keys", &song.plugins["sx"], engine::DeviceKind::Instrument, false);
        assert!(!ids.is_empty(), "Surge XT launched: {:?}", songrender::plugins::take_notes());
        dev.prepare(48000.0, 256);
        let (h, _) = live("sx").expect("the live device is kept by its key");
        let h = h.lock().unwrap();
        let parent = window::create(-3840 + 80, 80, 400, 300);
        let before_open = editor_start(&h);
        let (w, hgt) = h.open_editor(parent as u64, plughost::EditorFit::default()).expect("the editor opens");
        window::fit(parent, w, hgt);
        let after_open = editor_start(&h);
        println!("{word}: opened {w} x {hgt}, after-open state {:?} bytes, alive {}", after_open.state.as_ref().map(|s| s.len()), h.is_alive());
        window::pump_for(1500);
        println!("{word}: pumped, alive {}", h.is_alive());
        let after_pump = match h.save_state() { Ok(x) => x, Err(e) => panic!("{word}: state: {e:?}; host log: {:#?}", h.remote().host().log_tail()) };
        println!(
            "{word}: state before open {:?} bytes, after open same: {}, after 1.5 s same as after open: {}",
            before_open.state.as_ref().map(|s| s.len()),
            before_open.state == after_open.state,
            after_open.state.as_deref() == Some(&after_pump[..]),
        );
        let from_before = editor_changes(&song, Some(&path), "sx", &h, &before_open).unwrap();
        let from_after = editor_changes(&song, Some(&path), "sx", &h, &after_open).unwrap();
        println!("{word}: baseline before open: {from_before:?}");
        println!("{word}: baseline after open: {from_after:?}");
        h.close_editor().expect("the editor closes");
        window::pump_for(200);
        window::destroy(parent);
        assert_eq!(from_after, None, "{word}: no edit, so no change");
        drop(h);
        drop(dev);
    }
}
