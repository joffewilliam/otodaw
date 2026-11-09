//! Surge XT renders for the synth recipes: `engine.plugin_render` with the Surge part of
//! `plugins.load_surge`, through the plugin host (`editor/plugdev`, `PluginDevice` offline).
//!
//! The patch goes in as the plugin's component state (the patch body after the 60-byte fxp
//! header, as Pedalboard's `raw_state` takes it), then every "... Retrigger" parameter is turned
//! on so each note starts its oscillators at phase 0. Then 0.5 s of silence (Pedalboard's patch
//! warm-up call) and the notes, in 512-frame blocks, int(seconds * 48000) frames.
//!
//! Renders are cached in `<tools>/cache/stems/<key>.npy`, with `engine.stem_path`'s key, so Python
//! and Rust share them.

use crate::edits::key::sha24;
use music_model::py::PyVal;
use std::path::{Path, PathBuf};

pub const STEM_VERSION: i64 = 2;
pub const SR: f64 = 48000.0;
pub const BLOCK: usize = 512;

/// One MIDI event: the three bytes and its time in seconds.
#[derive(Clone, Copy, Debug)]
pub struct Midi {
    pub bytes: [u8; 3],
    pub t: f64,
}

/// `_notes_events(keys, hold)`: velocity-100 note-ons at 0, note-offs at `hold`.
pub fn notes_events(keys: &[i64], hold: f64) -> Vec<Midi> {
    let mut v: Vec<Midi> = keys.iter().map(|k| Midi { bytes: [0x90, *k as u8, 100], t: 0.0 }).collect();
    v.extend(keys.iter().map(|k| Midi { bytes: [0x80, *k as u8, 0], t: hold }));
    v
}

/// Where Surge XT and its files are.
#[derive(Clone, Debug)]
pub struct SurgePaths {
    /// The `Surge XT.vst3` bundle.
    pub vst3: PathBuf,
    /// `patches_factory` (holds Templates/Init Saw.fxp).
    pub patches: PathBuf,
    /// `music-plughost.exe`.
    pub host_exe: PathBuf,
}

/// settings.find_bundle: `name` in a folder or one level below it.
pub fn find_bundle(name: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    for f in folders {
        let c = f.join(name);
        if c.exists() {
            return Some(c);
        }
        let mut subs: Vec<PathBuf> = std::fs::read_dir(f).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        subs.sort();
        for s in subs {
            if s.join(name).exists() {
                return Some(s.join(name));
            }
        }
    }
    None
}

/// The plug-in host exe: MUSIC_PLUGHOST_EXE, beside this program, or one folder up (examples and
/// tests run from a subfolder of the build folder).
pub fn host_exe() -> PathBuf {
    if let Some(p) = std::env::var_os("MUSIC_PLUGHOST_EXE") {
        return PathBuf::from(p);
    }
    if let Ok(me) = std::env::current_exe() {
        let mut d = me.parent().map(|p| p.to_path_buf());
        for _ in 0..3 {
            let Some(dir) = d else { break };
            let c = dir.join("music-plughost.exe");
            if c.is_file() {
                return c;
            }
            d = dir.parent().map(|p| p.to_path_buf());
        }
    }
    PathBuf::from("music-plughost.exe")
}

impl SurgePaths {
    /// paths.py: plugin folders first, then the copy in `<tools>/surge-xt/Surge Synth Team`;
    /// factory patches beside the bundle or in an installed Surge's data folder.
    pub fn find(tools: &Path, plugin_folders: &[PathBuf]) -> SurgePaths {
        let own = tools.join("surge-xt").join("Surge Synth Team");
        let mut folders = plugin_folders.to_vec();
        folders.push(own.clone());
        let bundle = find_bundle("Surge XT.vst3", &folders);
        let vst3 = bundle.clone().unwrap_or_else(|| own.join("Surge XT.vst3"));
        let data = [
            bundle.as_ref().and_then(|b| b.parent().map(|p| p.to_path_buf())).unwrap_or(own.clone()).join("SurgeXTData"),
            PathBuf::from(std::env::var("PROGRAMDATA").unwrap_or_else(|_| "C:/ProgramData".into())).join("Surge XT"),
        ];
        let patches = data.iter().map(|d| d.join("patches_factory")).find(|d| d.is_dir()).unwrap_or_else(|| data[0].join("patches_factory"));
        SurgePaths { vst3, patches, host_exe: host_exe() }
    }
}

/// `engine.stem_path(spec, events, dur_s)` for a Surge spec with no params and no fine tune.
pub fn stem_key(source: &str, dur_s: f64, events: &[Midi]) -> String {
    let ev: Vec<PyVal> = events
        .iter()
        .map(|e| PyVal::List(vec![PyVal::Str(e.bytes.iter().map(|b| format!("{b:02x}")).collect()), PyVal::Float(music_model::py::round(e.t, 6))]))
        .collect();
    let parts = PyVal::List(vec![
        PyVal::Int(STEM_VERSION),
        PyVal::Str("surge".into()),
        PyVal::Str(source.into()),
        PyVal::Dict(Default::default()),
        PyVal::Float(0.0),
        PyVal::Float(dur_s),
        PyVal::Int(48000),
        PyVal::List(ev),
    ]);
    sha24(&parts.json(true))
}

/// Read a cached stem (`np.save` of float32 (2, n)).
pub fn read_npy(path: &Path) -> Result<[Vec<f32>; 2], String> {
    let b = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    crate::edits::npz::stereo_from_npy(&b).map_err(|e| format!("{}: {e}", path.display()))
}

/// Render `events` through Surge XT with the patch `fxp`, `dur_s` seconds (no cache).
#[cfg(windows)]
pub fn render_surge(paths: &SurgePaths, fxp: &Path, events: &[Midi], dur_s: f64) -> Result<[Vec<f32>; 2], String> {
    use engine::Device;
    use plugdev::{DeviceOptions, PluginDevice};
    use plughost::{HostOptions, PluginRef};

    let data = std::fs::read(fxp).map_err(|e| format!("Surge patch {}: {e}", fxp.display()))?;
    if data.len() < 60 || &data[..4] != b"CcnK" || &data[8..12] != b"FPCh" {
        return Err(format!("not a Surge chunk patch: {}", fxp.display()));
    }
    if !paths.vst3.exists() {
        return Err(format!("Surge XT plugin not found: {}; install it (setup.py) or add its VST3 folder to plugin_folders in the settings", paths.vst3.display()));
    }
    if !paths.host_exe.is_file() {
        return Err(format!("the plug-in host is missing: {} (build music-plughost, or set MUSIC_PLUGHOST_EXE)", paths.host_exe.display()));
    }
    let opts = HostOptions { exe: paths.host_exe.clone(), ..HostOptions::default() };
    let (mut dev, handle) = PluginDevice::launch(opts, PluginRef::vst3(paths.vst3.to_string_lossy().to_string()), DeviceOptions::offline())
        .map_err(|e| format!("Surge XT: {e}"))?;
    let body = &data[60..];
    let mut state = Vec::with_capacity(body.len() + 12);
    state.extend_from_slice(b"MPV3");
    state.extend_from_slice(&(body.len() as u32).to_le_bytes());
    state.extend_from_slice(body);
    state.extend_from_slice(&0u32.to_le_bytes());
    dev.load_state(&state)?;
    // repeatable renders: every oscillator restarts its phase on each note (plugins.load_surge)
    for p in dev.params() {
        if p.name.ends_with("Retrigger") {
            dev.set_param(p.id, p.max);
        }
    }
    render_device(dev, handle, events, dur_s, "Surge XT")
}

#[cfg(windows)]
pub(super) fn render_device(mut dev: plugdev::PluginDevice, handle: plugdev::PluginHandle, events: &[Midi], dur_s: f64, label: &str) -> Result<[Vec<f32>; 2], String> {
    use engine::{Device, Event, ProcessCtx, Transport};
    dev.prepare(SR, BLOCK);
    if let Some(e) = handle.last_error() {
        return Err(format!("{label}: {e}"));
    }
    let zero = vec![0f32; BLOCK];
    let mut tr = Transport { playing: false, frame: 0, sample_rate: SR, bpm: 120.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
    let mut run = |n: usize, evs: &[(usize, Event)], dev: &mut plugdev::PluginDevice, out: Option<&mut [Vec<f32>; 2]>| {
        let mut out = out;
        let mut done = 0;
        let mut l = vec![0f32; BLOCK];
        let mut r = vec![0f32; BLOCK];
        let mut block_ev: Vec<Event> = Vec::with_capacity(16);
        let mut ei = 0;
        while done < n {
            let m = BLOCK.min(n - done);
            block_ev.clear();
            while ei < evs.len() && evs[ei].0 < done + m {
                let mut e = evs[ei].1;
                let off = (evs[ei].0 - done) as u32;
                match &mut e {
                    Event::NoteOn { offset, .. } | Event::NoteOff { offset, .. } => *offset = off,
                    _ => {}
                }
                block_ev.push(e);
                ei += 1;
            }
            tr.frame = done as i64;
            dev.process(ProcessCtx {
                frames: m,
                input: [&zero[..m], &zero[..m]],
                output: [&mut l[..m], &mut r[..m]],
                sidechain: None,
                events: &block_ev,
                automation: &[],
                transport: &tr,
            });
            if let Some(o) = out.as_deref_mut() {
                o[0].extend_from_slice(&l[..m]);
                o[1].extend_from_slice(&r[..m]);
            }
            done += m;
        }
    };
    // Pedalboard's warm-up call: 0.5 s with no notes
    run((0.5 * SR) as usize, &[], &mut dev, None);
    let n = (dur_s * SR) as usize;
    let mut evs: Vec<(usize, Event)> = vec![];
    for (i, e) in events.iter().enumerate() {
        let at = ((e.t * SR) as usize).min(n.saturating_sub(1));
        let (st, key, vel) = (e.bytes[0] & 0xf0, e.bytes[1], e.bytes[2]);
        let ev = if st == 0x90 && vel > 0 {
            Event::NoteOn { offset: 0, key, velocity: vel as f32 / 127.0, channel: 0, id: i as u32 }
        } else {
            Event::NoteOff { offset: 0, key, channel: 0, id: i as u32, velocity: 0.0 }
        };
        evs.push((at, ev));
    }
    // at one frame: offs first (the engine's order)
    evs.sort_by_key(|(at, e)| (*at, matches!(e, Event::NoteOn { .. }) as u8));
    let mut out = [Vec::with_capacity(n), Vec::with_capacity(n)];
    run(n, &evs, &mut dev, Some(&mut out));
    let st = handle.stats();
    if st.missed > 0 || st.dead > 0 {
        return Err(format!("{label} render lost blocks (missed {}, dead {})", st.missed, st.dead));
    }
    Ok(out)
}

#[cfg(not(windows))]
pub fn render_surge(_: &SurgePaths, _: &Path, _: &[Midi], _: f64) -> Result<[Vec<f32>; 2], String> {
    Err("Surge XT renders need the Windows plug-in host".into())
}

/// `engine.plugin_render(spec, events, dur_s)` for a Surge patch: from the stem cache, else rendered
/// and cached. `no_cache` skips reading it (MUSIC_NO_CACHE).
pub fn plugin_render(paths: &SurgePaths, cache: &Path, fxp: &Path, events: &[Midi], dur_s: f64, no_cache: bool) -> Result<[Vec<f32>; 2], String> {
    let key = stem_key(&fxp.to_string_lossy(), dur_s, events);
    let f = cache.join("stems").join(format!("{key}.npy"));
    if f.is_file() && !no_cache {
        return read_npy(&f);
    }
    let y = render_surge(paths, fxp, events, dur_s)?;
    let tmp = cache.join("stems").join(format!("{key}.{}.tmp.npy", std::process::id()));
    crate::edits::npz::write_npy_stereo(&tmp, &y[0], &y[1])?;
    std::fs::rename(&tmp, &f).map_err(|e| format!("{}: {e}", f.display()))?;
    Ok(y)
}
