//! Real plugins on this PC: Surge XT (VST3 and CLAP) and sfizz (VST3). Ignored by default
//! because they need the plugins installed; run with
//! `cargo test -p music-plughost --test real_plugins -- --ignored --test-threads 1`.
//! Paths come from `SURGE_VST3`, `SURGE_CLAP`, `SFIZZ_VST3` or the defaults below. WAVs and the
//! editor screenshots go to `reports/plughost/` (git-ignored). Covers src/host/vst3.rs and
//! src/host/clap.rs.

mod common;

use std::time::{Duration, Instant};

use common::*;
use plughost::*;

const SR: f64 = 48000.0;

#[path = "../../test_support/tools.rs"]
mod tools;

/// A plugin file in the tools folder, unless the variable names another.
fn in_tools(var: &str, rel: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| tools::tools_dir().join(rel).to_string_lossy().into_owned())
}

fn surge_vst3() -> String {
    in_tools("SURGE_VST3", r"surge-xt\Surge Synth Team\Surge XT.vst3")
}

fn surge_clap() -> String {
    in_tools("SURGE_CLAP", r"surge-xt\Surge Synth Team\Surge XT.clap")
}

fn surge(format: Format) -> PluginRef {
    match format {
        Format::Vst3 => PluginRef::vst3(surge_vst3()),
        _ => PluginRef::clap(surge_clap()),
    }
}

fn tag(format: Format) -> &'static str {
    format.as_str()
}

fn sfizz_vst3() -> String {
    in_tools("SFIZZ_VST3", r"sfizz_x\commoncf\VST3\sfizz.vst3")
}

fn launch(r: PluginRef, offline: bool) -> Plugin {
    let mut p = Plugin::launch(opts(), r).unwrap();
    p.prepare(ProcessSetup { sample_rate: SR, max_block: 256, offline, sidechain: false, multi_out: false }).unwrap();
    p
}

fn param_id(p: &mut Plugin, name: &str) -> u32 {
    p.params().unwrap().into_iter().find(|q| q.name == name).unwrap_or_else(|| panic!("no parameter {name}")).id
}

fn run_silence(p: &mut Plugin, seconds: f64) {
    let (_, oc) = p.channels().unwrap();
    let mut bufs = vec![vec![0f32; 256]; oc as usize];
    for _ in 0..(seconds * SR / 256.0).ceil() as usize {
        let mut s: Vec<&mut [f32]> = bufs.iter_mut().map(|b| &mut b[..]).collect();
        assert_eq!(p.process(&[], &mut s, &[], &Transport::default(), Deadline::Offline), Status::Ok);
    }
}

fn db(a: f64, b: f64) -> f64 {
    20.0 * (a / b).log10()
}

fn surge_note_renders_with_the_right_pitch(format: Format) {
    let t = Instant::now();
    let mut p = launch(surge(format), true);
    let loaded = t.elapsed();
    println!("surge {}: host start, load and prepare {loaded:?}, {} parameters", tag(format), p.params().unwrap().len());
    assert_eq!(p.info().name, "Surge XT");
    assert_eq!(p.info().kind, Kind::Instrument);
    assert_eq!(p.channels(), Some((0, 2)));
    let out = render_note(&mut p, SR, 256, 2.0, 69, 0.8, 1.5, &[]);
    write_wav(&reports().join(format!("surge_{}_a4.wav", tag(format))), &out, SR as u32);
    let r = rms(&out[0][..(1.5 * SR) as usize]);
    let f = pitch(&out[0][(0.2 * SR) as usize..], SR).expect("a pitch");
    println!("surge {}: rms {r:.4} peak {:.3} pitch {f:.2} Hz ({:+.2} cents)", tag(format), peak(&out[0]), cents(f, 440.0));
    assert!(r > 0.01, "not silent");
    assert!(cents(f, 440.0).abs() < 10.0);
    assert!(rms(&out[1][..(1.5 * SR) as usize]) > 0.01, "right channel");
}

fn surge_parameter_changes_the_sound(format: Format) {
    let mut p = launch(surge(format), true);
    let octave = param_id(&mut p, "A Osc 1 Octave");
    let (v0, t0) = p.get_param(octave).unwrap();
    // seven steps -3..+3: +1 octave
    p.set_param(octave, 4.0 / 6.0).unwrap();
    let (v1, t1) = p.get_param(octave).unwrap();
    println!("A Osc 1 Octave: {v0} {t0:?} -> {v1} {t1:?}");
    assert_eq!(t1, "1");
    let out = render_note(&mut p, SR, 256, 1.0, 69, 0.8, 1.0, &[]);
    let f = pitch(&out[0][(0.2 * SR) as usize..], SR).unwrap();
    println!("pitch after +1 octave: {f:.2} Hz");
    assert!(cents(f, 880.0).abs() < 10.0, "{f}");
    // automation in the block: volume to 0 halfway
    let vol = param_id(&mut p, "Global Volume");
    let out = render_note(&mut p, SR, 256, 1.0, 69, 0.8, 1.0, &[(24000, Event::param(0, vol, 0.0))]);
    let before = rms(&out[0][12000..24000]);
    let after = rms(&out[0][30000..]);
    println!("global volume 0 at 0.5 s: rms {before:.4} -> {after:.6}");
    assert!(after < before * 0.01);
}

fn surge_state_restores_the_sound(format: Format) {
    let mut a = launch(surge(format), true);
    let octave = param_id(&mut a, "A Osc 1 Octave");
    let cutoff = param_id(&mut a, "A Filter 1 Cutoff");
    a.set_param(octave, 2.0 / 6.0).unwrap(); // -1 octave
    a.set_param(cutoff, 0.35).unwrap();
    let state = a.save_state().unwrap();
    let ra = render_note(&mut a, SR, 256, 1.0, 69, 0.8, 1.0, &[]);

    let mut b = launch(surge(format), true);
    let rb0 = render_note(&mut b, SR, 256, 1.0, 69, 0.8, 1.0, &[]);
    b.load_state(&state).unwrap();
    // Surge applies a loaded patch in its next process calls: run a few blocks before the note
    run_silence(&mut b, 0.05);
    let rb = render_note(&mut b, SR, 256, 1.0, 69, 0.8, 1.0, &[]);
    let w = (0.2 * SR) as usize..;
    let (fa, fb0, fb) = (pitch(&ra[0][w.clone()], SR).unwrap(), pitch(&rb0[0][w.clone()], SR).unwrap(), pitch(&rb[0][w.clone()], SR).unwrap());
    let (la, lb0, lb) = (rms(&ra[0][w.clone()]), rms(&rb0[0][w.clone()]), rms(&rb[0][w.clone()]));
    println!("state {} bytes; saved {fa:.2} Hz {la:.4}, fresh {fb0:.2} Hz {lb0:.4}, restored {fb:.2} Hz {lb:.4}", state.len());
    // Surge applies the patch in the audio thread, then reports new values; for VST3 the host
    // re-syncs the controller (vst3.rs idle)
    let t = Instant::now();
    while b.get_param(octave).unwrap().1 != "-1" && t.elapsed() < Duration::from_secs(2) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let resaved = b.save_state().unwrap();
    assert!(resaved == state, "the restored instance saves the same state");
    println!("controller after load ({:?}): octave {:?} cutoff {:?}", t.elapsed(), b.get_param(octave).unwrap(), b.get_param(cutoff).unwrap());
    assert_eq!(b.get_param(octave).unwrap().1, "-1");
    assert!((b.get_param(cutoff).unwrap().0 - 0.35).abs() < 1e-3);
    assert!(cents(fa, 220.0).abs() < 10.0);
    assert!(cents(fb0, 440.0).abs() < 10.0, "a fresh instance sounds different");
    assert!(cents(fb, fa).abs() < 2.0);
    assert!(db(lb, la).abs() < 0.5, "level {:.2} dB off", db(lb, la));
    write_wav(&reports().join(format!("surge_{}_state_saved.wav", tag(format))), &ra, SR as u32);
    write_wav(&reports().join(format!("surge_{}_state_restored.wav", tag(format))), &rb, SR as u32);
}

/// A held note, then a reset: the sound stops within the release, and a new note plays again.
fn surge_reset_clears_the_sound(format: Format) {
    let mut p = launch(surge(format), true);
    let mut l = vec![0f32; 256];
    let mut r = vec![0f32; 256];
    let t = Transport::default();
    let mut block = |p: &mut Plugin, ev: &[Event]| -> f64 {
        assert_eq!(p.process(&[], &mut [&mut l, &mut r], ev, &t, Deadline::Offline), Status::Ok);
        rms(&l)
    };
    block(&mut p, &[Event::note_on(0, 69, 0.8)]);
    let mut held = 0.0;
    for _ in 0..40 {
        held = block(&mut p, &[]);
    }
    p.reset();
    // Surge keeps its voices through its own reset; the note-off from reset() releases them
    let mut after = 0f64;
    for i in 0..40 {
        let v = block(&mut p, &[]);
        if i >= 20 {
            after = after.max(v);
        }
    }
    block(&mut p, &[Event::note_on(0, 69, 0.8)]);
    let mut again = 0.0;
    for _ in 0..40 {
        again = block(&mut p, &[]);
    }
    println!("surge {} reset: held rms {held:.4}, 100-200 ms after reset {after:.6}, new note {again:.4}", tag(format));
    assert!(held > 0.01);
    assert!(after < held * 0.01, "the reset silenced the held note");
    assert!(again > 0.01);
}

#[test]
#[ignore = "needs Surge XT"]
fn surge_vst3_reset_clears_the_sound() {
    surge_reset_clears_the_sound(Format::Vst3);
}

#[test]
#[ignore = "needs Surge XT"]
fn surge_clap_reset_clears_the_sound() {
    surge_reset_clears_the_sound(Format::Clap);
}

#[test]
#[ignore = "needs Surge XT"]
fn surge_vst3_note_renders_with_the_right_pitch() {
    surge_note_renders_with_the_right_pitch(Format::Vst3);
}

#[test]
#[ignore = "needs Surge XT"]
fn surge_clap_note_renders_with_the_right_pitch() {
    surge_note_renders_with_the_right_pitch(Format::Clap);
}

#[test]
#[ignore = "needs Surge XT"]
fn surge_vst3_parameter_changes_the_sound() {
    surge_parameter_changes_the_sound(Format::Vst3);
}

#[test]
#[ignore = "needs Surge XT"]
fn surge_clap_parameter_changes_the_sound() {
    surge_parameter_changes_the_sound(Format::Clap);
}

#[test]
#[ignore = "needs Surge XT"]
fn surge_vst3_state_restores_the_sound() {
    surge_state_restores_the_sound(Format::Vst3);
}

#[test]
#[ignore = "needs Surge XT"]
fn surge_clap_state_restores_the_sound() {
    surge_state_restores_the_sound(Format::Clap);
}



/// sfizz with a test SFZ (built-in saw, transposed up an octave) spliced into its state.
fn sfizz_with(sfz_text: &str, name: &str) -> (Plugin, Vec<u8>) {
    let mut p = launch(PluginRef::vst3(sfizz_vst3()), true);
    let sfz = reports().join(name);
    std::fs::write(&sfz, sfz_text).unwrap();
    // our state: "MPV3", u32 len, component state, u32 len, controller state. sfizz's component
    // state: 8 header bytes, i32 path length, the path with a nul, the rest.
    let s = p.save_state().unwrap();
    assert_eq!(&s[..4], b"MPV3");
    let la = u32::from_le_bytes(s[4..8].try_into().unwrap()) as usize;
    let comp = &s[8..8 + la];
    let ctl = &s[8 + la..];
    let ln = i32::from_le_bytes(comp[8..12].try_into().unwrap()) as usize;
    let rest = &comp[12 + ln..];
    let path = format!("{}\0", sfz.display());
    let mut nc = comp[..8].to_vec();
    nc.extend_from_slice(&(path.len() as i32).to_le_bytes());
    nc.extend_from_slice(path.as_bytes());
    nc.extend_from_slice(rest);
    let mut ns = b"MPV3".to_vec();
    ns.extend_from_slice(&(nc.len() as u32).to_le_bytes());
    ns.extend_from_slice(&nc);
    ns.extend_from_slice(ctl);
    p.load_state(&ns).unwrap();
    // sfizz loads the file on a background thread
    std::thread::sleep(Duration::from_millis(500));
    (p, ns)
}

#[test]
#[ignore = "needs sfizz"]
fn sfizz_vst3_loads_an_sfz_renders_and_restores() {
    let (mut p, state) = sfizz_with("<region> sample=*saw transpose=12 ampeg_release=0.05\n", "plughost_test_saw.sfz");
    // A3 played, transposed up an octave by the SFZ: 440 Hz proves the file loaded
    let out = render_note(&mut p, SR, 256, 2.0, 57, 0.8, 1.5, &[]);
    write_wav(&reports().join("sfizz_vst3_saw.wav"), &out, SR as u32);
    let f = pitch(&out[0][(0.2 * SR) as usize..(1.4 * SR) as usize], SR).unwrap();
    let r = rms(&out[0][..(1.5 * SR) as usize]);
    println!("sfizz vst3: rms {r:.4} pitch {f:.2} Hz ({:+.2} cents)", cents(f, 440.0));
    assert!(r > 0.01);
    assert!(cents(f, 440.0).abs() < 10.0);

    // volume parameter (-60..6 dB): to the bottom
    let vol = param_id(&mut p, "Volume");
    p.set_param(vol, 0.0).unwrap();
    println!("volume text at 0: {:?}", p.get_param(vol).unwrap().1);
    let quiet = render_note(&mut p, SR, 256, 1.0, 57, 0.8, 1.0, &[]);
    let drop = db(rms(&quiet[0][(0.2 * SR) as usize..]), rms(&out[0][(0.2 * SR) as usize..(1.0 * SR) as usize]));
    println!("volume 0: {drop:.1} dB");
    assert!(drop < -40.0);

    // a fresh instance with the saved state plays the same file at the same level
    let mut q = launch(PluginRef::vst3(sfizz_vst3()), true);
    q.load_state(&state).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    let again = render_note(&mut q, SR, 256, 2.0, 57, 0.8, 1.5, &[]);
    let fq = pitch(&again[0][(0.2 * SR) as usize..(1.4 * SR) as usize], SR).unwrap();
    let d = db(rms(&again[0][..(1.5 * SR) as usize]), r);
    println!("restored: {fq:.2} Hz, level {d:+.2} dB, max sample diff {:.2e}", max_diff(&out[0], &again[0]));
    assert!(cents(fq, f).abs() < 1.0);
    assert!(d.abs() < 0.2);
}

// ------------------------------------------------------------------ editor window

mod window {
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Graphics::Gdi::*;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    unsafe extern "system" fn proc_(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        DefWindowProcW(h, m, w, l)
    }

    /// An app-owned window on the left monitor that never takes focus.
    pub fn create(x: i32, y: i32, w: i32, h: i32) -> HWND {
        unsafe {
            let class = wide("PlughostTestParent");
            let hinst = GetModuleHandleW(std::ptr::null());
            let wc = WNDCLASSW { lpfnWndProc: Some(proc_), hInstance: hinst, lpszClassName: class.as_ptr(), hbrBackground: GetStockObject(BLACK_BRUSH) as HBRUSH, ..std::mem::zeroed() };
            RegisterClassW(&wc);
            let title = wide("Plugin editor test");
            let hwnd = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP | WS_CLIPCHILDREN,
                x,
                y,
                w,
                h,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            );
            assert!(!hwnd.is_null());
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            hwnd
        }
    }

    pub fn resize(hwnd: HWND, w: i32, h: i32) {
        unsafe { SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE) };
    }

    pub fn pump_for(ms: u64) {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        while std::time::Instant::now() < end {
            plughost::win::pump_messages();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    pub fn foreground() -> HWND {
        unsafe { GetForegroundWindow() }
    }

    pub fn pid_of(hwnd: HWND) -> u32 {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        pid
    }

    /// Class, title and process of a window, for failure messages.
    pub fn describe(hwnd: HWND) -> String {
        unsafe {
            let mut class = [0u16; 128];
            let mut title = [0u16; 128];
            let n = GetClassNameW(hwnd, class.as_mut_ptr(), 128) as usize;
            let t = GetWindowTextW(hwnd, title.as_mut_ptr(), 128) as usize;
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            format!("{hwnd:?} class {:?} title {:?} pid {pid}", String::from_utf16_lossy(&class[..n]), String::from_utf16_lossy(&title[..t]))
        }
    }

    pub fn rect(hwnd: HWND) -> RECT {
        let mut r: RECT = unsafe { std::mem::zeroed() };
        unsafe { GetWindowRect(hwnd, &mut r) };
        r
    }

    /// The window's pixels (BGRA rows, top first), through DWM so child windows from other
    /// processes are included.
    pub fn capture(hwnd: HWND) -> (u32, u32, Vec<u8>) {
        unsafe {
            let r = rect(hwnd);
            let (w, h) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
            let wdc = GetDC(hwnd);
            let mdc = CreateCompatibleDC(wdc);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = w as i32;
            bi.bmiHeader.biHeight = -(h as i32);
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(mdc, &bi, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
            let old = SelectObject(mdc, bmp as HGDIOBJ);
            const PW_RENDERFULLCONTENT: u32 = 2;
            windows_sys::Win32::Storage::Xps::PrintWindow(hwnd, mdc, PW_RENDERFULLCONTENT);
            let data = std::slice::from_raw_parts(bits as *const u8, (w * h * 4) as usize).to_vec();
            SelectObject(mdc, old);
            DeleteObject(bmp as HGDIOBJ);
            DeleteDC(mdc);
            ReleaseDC(hwnd, wdc);
            (w, h, data)
        }
    }

    pub fn destroy(hwnd: HWND) {
        unsafe { DestroyWindow(hwnd) };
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
}

fn surge_editor_opens_in_an_app_window_without_focus(format: Format) {
    let mut p = launch(surge(format), false);
    let fg = window::foreground();
    let parent = window::create(-3840 + 80, 80, 400, 300);
    let t = Instant::now();
    let (w, h) = p.open_editor(parent as u64, EditorFit::default()).unwrap();
    println!("editor {w} x {h}, opened in {:?}", t.elapsed());
    assert!(w > 100 && h > 100);
    window::resize(parent, w as i32, h as i32);
    window::pump_for(2500);
    assert!(window::child_count(parent) >= 1, "the plugin's window is a child of ours");
    let r = window::rect(parent);
    assert!(r.left >= -3840 && r.right <= -1280, "on the left monitor: {} {}", r.left, r.right);
    let (cw, ch, px) = window::capture(parent);
    // BGRA -> RGBA PNG
    let mut rgba = px.clone();
    for c in rgba.chunks_mut(4) {
        c.swap(0, 2);
        c[3] = 255;
    }
    let path = reports().join(format!("surge_{}_editor.png", tag(format)));
    {
        let f = std::fs::File::create(&path).unwrap();
        let mut e = png::Encoder::new(std::io::BufWriter::new(f), cw, ch);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(&rgba).unwrap();
    }
    // not one flat color: the editor drew something
    let mut colors = std::collections::HashSet::new();
    for c in px.chunks(4).step_by(37) {
        colors.insert((c[0] >> 3, c[1] >> 3, c[2] >> 3));
    }
    println!("screenshot {cw} x {ch}, {} distinct colors, {}", colors.len(), path.display());
    assert!(colors.len() > 20);
    // the user may switch windows meanwhile: what matters is that neither process took focus
    let now = window::foreground();
    let owner = window::pid_of(now);
    assert!(
        owner != std::process::id() && owner != p.host().pid(),
        "focus moved from {} to {} (our parent {parent:?}, host pid {})",
        window::describe(fg),
        window::describe(now),
        p.host().pid()
    );
    p.close_editor().unwrap();
    window::pump_for(200);
    assert_eq!(window::child_count(parent), 0, "the editor window is gone");
    window::destroy(parent);
    // still processes after the editor closed
    let mut l = vec![0f32; 256];
    let mut r = vec![0f32; 256];
    assert_eq!(p.process(&[], &mut [&mut l, &mut r], &[], &Transport::default(), Deadline::Within(Duration::from_millis(100))), Status::Ok);
}

#[test]
#[ignore = "needs Surge XT and the left monitor"]
fn surge_vst3_editor_opens_in_an_app_window_without_focus() {
    surge_editor_opens_in_an_app_window_without_focus(Format::Vst3);
}

#[test]
#[ignore = "needs Surge XT and the left monitor"]
fn surge_clap_editor_opens_in_an_app_window_without_focus() {
    surge_editor_opens_in_an_app_window_without_focus(Format::Clap);
}

// ------------------------------------------------------------------ latency and CPU

fn thread_cycles() -> u64 {
    let mut c = 0u64;
    unsafe { windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime(windows_sys::Win32::System::Threading::GetCurrentThread(), &mut c) };
    c
}

fn process_cycles(pid: u32) -> u64 {
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::System::Threading::*;
    let mut c = 0u64;
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        windows_sys::Win32::System::WindowsProgramming::QueryProcessCycleTime(h, &mut c);
        CloseHandle(h);
    }
    c
}

/// CPU cycles per microsecond, measured against the wall clock with a busy loop.
fn cycles_per_us() -> f64 {
    let (t, c) = (Instant::now(), thread_cycles());
    while t.elapsed() < Duration::from_millis(200) {
        std::hint::spin_loop();
    }
    (thread_cycles() - c) as f64 / t.elapsed().as_secs_f64() / 1e6
}

struct Bench {
    name: String,
    blocks: usize,
    missed: u64,
    rt_median_us: f64,
    rt_p99_us: f64,
    rt_max_us: f64,
    plugin_median_us: f64,
    overhead_median_us: f64,
    client_cpu_us: f64,
    host_cpu_us: f64,
}

fn bench(name: &str, r: PluginRef, blocks: usize, cpu_mhz: f64) -> Bench {
    // like a real audio callback thread
    plughost::win::audio_thread_priority();
    let sr = 96000.0;
    let n = 256usize;
    let budget = Duration::from_secs_f64(n as f64 / sr);
    let mut p = Plugin::launch(opts(), r).unwrap();
    p.prepare(ProcessSetup { sample_rate: sr, max_block: n as u32, offline: false, sidechain: false, multi_out: false }).unwrap();
    let pid = p.host().pid();
    let (_, oc) = p.channels().unwrap();
    let mut bufs = vec![vec![0f32; n]; oc as usize];
    // warm up with a chord held
    let chord: Vec<Event> = [60u8, 64, 67].iter().map(|&k| Event::note_on(0, k, 0.7)).collect();
    let mut rts = Vec::with_capacity(blocks);
    let mut plug = Vec::with_capacity(blocks);
    let mut over = Vec::with_capacity(blocks);
    let mut transport = Transport { playing: 1, ..Transport::default() };
    for i in 0..200 {
        let mut s: Vec<&mut [f32]> = bufs.iter_mut().map(|b| &mut b[..]).collect();
        p.process(&[], &mut s, if i == 0 { &chord } else { &[] }, &transport, Deadline::Within(budget));
    }
    let missed0 = p.stats().missed;
    let mut client_cycles = 0u64;
    let h0 = process_cycles(pid);
    let t0 = Instant::now();
    for i in 0..blocks {
        transport.sample_pos = (i * n) as i64;
        let mut s: Vec<&mut [f32]> = bufs.iter_mut().map(|b| &mut b[..]).collect();
        let c = thread_cycles();
        let st = p.process(&[], &mut s, &[], &transport, Deadline::Within(budget));
        client_cycles += thread_cycles() - c;
        if st == Status::Ok {
            let s = p.stats();
            rts.push(s.last_round_trip_ns as f64 / 1000.0);
            plug.push(s.last_plugin_ns as f64 / 1000.0);
            over.push((s.last_round_trip_ns.saturating_sub(s.last_plugin_ns)) as f64 / 1000.0);
        }
        // pace like a real device: one block per block period
        let due = t0 + budget * (i as u32 + 1);
        while Instant::now() < due {
            std::thread::sleep(Duration::from_micros(200).min(due.saturating_duration_since(Instant::now())));
        }
    }
    let client_cpu = client_cycles as f64 / blocks as f64 / cpu_mhz;
    let host_cpu = (process_cycles(pid) - h0) as f64 / blocks as f64 / cpu_mhz;
    let missed = p.stats().missed - missed0;
    let pct = |v: &mut Vec<f64>, q: f64| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[((v.len() as f64 - 1.0) * q) as usize]
    };
    Bench {
        name: name.into(),
        blocks,
        missed,
        rt_median_us: pct(&mut rts, 0.5),
        rt_p99_us: pct(&mut rts, 0.99),
        rt_max_us: *rts.last().unwrap(),
        plugin_median_us: pct(&mut plug, 0.5),
        overhead_median_us: pct(&mut over, 0.5),
        client_cpu_us: client_cpu,
        host_cpu_us: host_cpu,
    }
}

/// The window's scale reaches the plugin, and a resizable editor comes back inside a size limit.
fn surge_editor_takes_the_scale_and_the_limit(format: Format) {
    let mut p = launch(surge(format), false);
    let parent = window::create(-3840 + 80, 80, 400, 300);
    let (w1, h1) = p.open_editor(parent as u64, EditorFit { scale: Some(1.0), max_size: None }).unwrap();
    window::pump_for(800);
    let (w2, h2) = p.fit_editor(EditorFit { scale: Some(1.5), max_size: None }).unwrap();
    window::pump_for(800);
    println!("editor {w1} x {h1} at 1.0, {w2} x {h2} at 1.5");
    assert!(w1 > 100 && h1 > 100, "{w1} x {h1}");
    assert!((w2 as f64 / w1 as f64 - 1.5).abs() < 0.05, "scale 1.5 makes it 1.5 times as wide: {w1} to {w2}");
    let limit = (w2 * 2 / 3, h2 * 2 / 3);
    let (w3, h3) = p.fit_editor(EditorFit { scale: Some(1.5), max_size: Some(limit) }).unwrap();
    window::pump_for(800);
    println!("limit {} x {}: editor {w3} x {h3}", limit.0, limit.1);
    assert!(w3 > 100 && w3 <= limit.0 && h3 <= limit.1, "{w3} x {h3} inside {limit:?}");
    p.close_editor().unwrap();
    window::pump_for(200);
    window::destroy(parent);
}

#[test]
#[ignore = "needs Surge XT and the left monitor"]
fn surge_vst3_editor_takes_the_scale_and_the_limit() {
    surge_editor_takes_the_scale_and_the_limit(Format::Vst3);
}

#[test]
#[ignore = "needs Surge XT and the left monitor"]
fn surge_clap_editor_takes_the_scale_and_the_limit() {
    surge_editor_takes_the_scale_and_the_limit(Format::Clap);
}

#[test]
#[ignore = "needs Surge XT; timing"]
fn latency_and_cpu_at_96k_256() {
    let mhz = cycles_per_us();
    let mut rows = Vec::new();
    rows.push(bench("internal sine", PluginRef::internal("sine"), 4000, mhz));
    rows.push(bench("Surge XT VST3", PluginRef::vst3(surge_vst3()), 4000, mhz));
    rows.push(bench("Surge XT CLAP", PluginRef::clap(surge_clap()), 4000, mhz));
    rows.push(bench("sfizz VST3", PluginRef::vst3(sfizz_vst3()), 4000, mhz));
    let mut report = format!("96 kHz, 256-sample blocks (2667 us budget), 4000 blocks each paced at the block rate, client thread at MMCSS Pro Audio; CPU from cycle counters at {mhz:.0} cycles/us\n");
    for b in &rows {
        let line = format!(
            "{}: missed {}/{}, round trip median {:.1} us p99 {:.1} us max {:.1} us, plugin median {:.1} us, round trip minus plugin median {:.1} us, client CPU in process() {:.1} us/block, host process CPU {:.1} us/block\n",
            b.name, b.missed, b.blocks, b.rt_median_us, b.rt_p99_us, b.rt_max_us, b.plugin_median_us, b.overhead_median_us, b.client_cpu_us, b.host_cpu_us
        );
        print!("{line}");
        report.push_str(&line);
    }
    std::fs::write(reports().join("latency.txt"), report).unwrap();
    let sine = &rows[0];
    assert_eq!(sine.missed, 0);
    assert!(sine.rt_median_us < 500.0, "round trip {} us", sine.rt_median_us);
}
