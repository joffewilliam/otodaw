// The settings window and the first-run wizard (docs/app_shell.md, parts 7 and 8): reading and
// writing settings.toml, the sound device, MIDI ports, the sample rescan, the projects folder as a
// Git repository, and whether the wizard was finished. The page is editor/src/settings and
// editor/src/onboarding; the file logic is editor/core/src/settings.rs.

use crate::{audio, App};
use editor_core::settings::{self, Settings};
use editor_core::{onboarding, repo};
use serde_json::{json, Value};
use std::process::Stdio;
use tauri::{AppHandle, Emitter, Manager, State};

fn load(app: &App) -> Result<Settings, String> {
    app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())
}

/// Every setting, as `Settings::to_json` gives them, plus the file's path.
#[tauri::command]
pub fn settings_get(app: State<App>) -> Result<Value, String> {
    let s = load(&app)?;
    Ok(s.to_json(&settings::settings_file()))
}

/// Which settings need the app to start again before the running parts use them.
fn needs_restart(patch: &Value, old: &Settings, new: &Settings) -> Vec<&'static str> {
    let mut v = vec![];
    if patch.get("tools").is_some() && old.tools != new.tools {
        v.push("tools");
    }
    if patch.get("mcp_port").is_some() && old.mcp_port != new.mcp_port {
        v.push("mcp_port");
    }
    v
}

/// Write the window's changes. An audio change restarts the output stream; if the new device or
/// buffer fails, the audio settings go back to what they were and the error says why.
#[tauri::command]
pub async fn settings_set(handle: AppHandle, patch: Value) -> Result<Value, String> {
    let app = handle.state::<App>();
    let old = load(&app)?;
    let file = settings::settings_file();
    let code = old.code.clone();
    let p = patch.clone();
    let f = file.clone();
    tauri::async_runtime::spawn_blocking(move || settings::write_patch(&f, &code, &p)).await.map_err(|e| e.to_string())??;
    let new = load(&app)?;
    if patch.get("audio").is_some() && old.audio != new.audio {
        let opts = audio::Options { device: new.audio.output.clone(), buffer: new.audio.buffer };
        let r = tauri::async_runtime::spawn_blocking(move || audio::restart(opts)).await.map_err(|e| e.to_string())?;
        if let Err(e) = r {
            let back = json!({ "audio": { "output": old.audio.output, "buffer": old.audio.buffer } });
            let (f, c) = (file.clone(), old.code.clone());
            let _ = tauri::async_runtime::spawn_blocking(move || settings::write_patch(&f, &c, &back)).await;
            return Err(e);
        }
    }
    if patch.get("shortcuts").is_some() || patch.get("theme").is_some() {
        // every window shows the new keys and colours
        let _ = handle.emit("ui-changed", ());
    }
    if patch.get("projects").is_some() {
        let _ = handle.emit("project", crate::projects::state_json(&app));
    }
    Ok(json!({ "settings": new.to_json(&file), "restart": needs_restart(&patch, &old, &new) }))
}

// ------------------------------------------------------------------ sound and MIDI

/// The output devices, the open stream and the player's own rate.
#[tauri::command]
pub async fn audio_state(app: State<'_, App>) -> Result<Value, String> {
    let problem = app.problem.lock().unwrap().clone();
    let devices = tauri::async_runtime::spawn_blocking(audio::devices).await.map_err(|e| e.to_string())?;
    Ok(json!({ "devices": devices, "open": audio::info(), "engine_rate": editor_core::engine::SR, "problem": problem }))
}

/// The input ports MIDI keyboards show up as. Listing only; recording opens them.
#[tauri::command]
pub async fn midi_ports() -> Result<Value, String> {
    let ports = tauri::async_runtime::spawn_blocking(recording::midi::list_input_ports).await.map_err(|e| e.to_string())??;
    Ok(json!(ports.into_iter().map(|p| json!({ "index": p.index, "name": p.name })).collect::<Vec<_>>()))
}

/// A short two-note chime, as a 16-bit mono 48 kHz WAV.
pub fn chime_wav() -> Vec<u8> {
    let rate = 48000u32;
    let notes = [(659.25f32, 0.0f32), (880.0, 0.22)];
    let len = (rate as f32 * 1.0) as usize;
    let mut pcm: Vec<i16> = vec![0; len];
    for (f, start) in notes {
        let s0 = (start * rate as f32) as usize;
        for i in 0..(len - s0) {
            let t = i as f32 / rate as f32;
            // a soft attack, then a bell-like fade
            let env = (-5.5 * t).exp() * (i as f32 / 240.0).min(1.0);
            let v = (t * f * std::f32::consts::TAU).sin() * env * 0.5;
            pcm[s0 + i] = (pcm[s0 + i] as f32 + v * 20000.0).clamp(-32000.0, 32000.0) as i16;
        }
    }
    let data_len = (pcm.len() * 2) as u32;
    let mut w = Vec::with_capacity(44 + data_len as usize);
    w.extend_from_slice(b"RIFF");
    w.extend_from_slice(&(36 + data_len).to_le_bytes());
    w.extend_from_slice(b"WAVEfmt ");
    w.extend_from_slice(&16u32.to_le_bytes());
    w.extend_from_slice(&1u16.to_le_bytes()); // PCM
    w.extend_from_slice(&1u16.to_le_bytes()); // mono
    w.extend_from_slice(&rate.to_le_bytes());
    w.extend_from_slice(&(rate * 2).to_le_bytes());
    w.extend_from_slice(&2u16.to_le_bytes());
    w.extend_from_slice(&16u16.to_le_bytes());
    w.extend_from_slice(b"data");
    w.extend_from_slice(&data_len.to_le_bytes());
    for s in pcm {
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// **Test sound**: a chime through the open output, at the browser preview's level.
#[tauri::command]
pub fn audio_test(b: State<crate::browser::Browser>) -> Result<(), String> {
    if audio::info().is_none() {
        return Err("There is no sound output.".into());
    }
    let path = std::env::temp_dir().join(format!("music_editor_test_sound_{}.wav", std::process::id()));
    std::fs::write(&path, chime_wav()).map_err(|e| format!("{}: {e}", path.display()))?;
    b.play_file(path);
    Ok(())
}

// ------------------------------------------------------------------ sample folders

/// **Rescan**: the library indexer (`library.py index`) over the library folders and the sample
/// folders of the settings. It measures only files that changed. Lines arrive as `samples-scan`
/// events; the last one has `done`. The browser reads the new index afterwards.
#[tauri::command]
pub fn samples_rescan(handle: AppHandle) -> Result<(), String> {
    rescan_in(&handle)
}

static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How the last scan ended: (ok, the error line).
static LAST: std::sync::Mutex<Option<(bool, String)>> = std::sync::Mutex::new(None);

/// Where the scan is: running, the last one's end, or never run.
pub fn scan_state() -> editor_core::mcp::Scan {
    use editor_core::mcp::Scan;
    if RUNNING.load(std::sync::atomic::Ordering::SeqCst) {
        return Scan::Running;
    }
    match LAST.lock().unwrap().clone() {
        Some((ok, error)) => Scan::Done { ok, error },
        None => Scan::Idle,
    }
}

/// Start the scan, the page's Rescan and the agent's `rescan_samples`.
pub fn rescan_in(handle: &AppHandle) -> Result<(), String> {
    use std::io::{BufRead, BufReader};
    let handle = handle.clone();
    let app = handle.state::<App>();
    let s = load(&app)?;
    let python = s.python();
    if !python.exists() {
        return Err(editor_core::session::no_python_text(&python));
    }
    if RUNNING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return Err("A scan is running.".into());
    }
    let script = s.code.join("tools").join("music").join("daw").join("library.py");
    let mut cmd = std::process::Command::new(&python);
    cmd.arg(&script)
        .arg("index")
        .current_dir(&s.code)
        .env("MUSIC_SETTINGS", settings::settings_file())
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::acp::CREATE_NO_WINDOW);
    }
    *LAST.lock().unwrap() = None;
    let mut child = cmd.spawn().map_err(|e| {
        RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
        format!("{}: {e}", python.display())
    })?;
    let job = crate::acp::Job::new();
    job.add(child.id());
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let h = handle.clone();
    let tail = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let t2 = tail.clone();
    let h2 = handle.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            let mut t = t2.lock().unwrap();
            t.push(line.clone());
            let n = t.len();
            if n > 12 {
                t.drain(..n - 12);
            }
            let _ = h2.emit("samples-scan", json!({ "line": line }));
        }
    });
    std::thread::spawn(move || {
        let _keep = job;
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let _ = h.emit("samples-scan", json!({ "line": line }));
        }
        let ok = child.wait().map(|s| s.success()).unwrap_or(false);
        if ok {
            h.state::<crate::browser::Browser>().forget_library();
        }
        let error = if ok { String::new() } else { tail.lock().unwrap().iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_else(|| "The scan failed.".into()) };
        *LAST.lock().unwrap() = Some((ok, error.clone()));
        RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
        let _ = h.emit("samples-scan", json!({ "done": true, "ok": ok, "error": error }));
    });
    Ok(())
}

// ------------------------------------------------------------------ projects folder and Git

/// The projects folder as a repository or a plain folder, the line to run yourself, and the
/// prompt for the agent.
#[tauri::command]
pub async fn repo_status(app: State<'_, App>) -> Result<Value, String> {
    let s = load(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut v = repo::status(&s.projects);
        v["folder"] = json!(settings::posix(&s.projects));
        v["command"] = json!(repo::command_line(&s.projects));
        v["git"] = json!(s.versions.git);
        v
    })
    .await
    .map_err(|e| e.to_string())
}

/// Is the GitHub CLI signed in to GitHub? Asked on its own because it takes a moment.
#[tauri::command]
pub async fn github_connected() -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(repo::github_connected).await.map_err(|e| e.to_string())
}

/// Make the projects folder a repository, and with `github` also a private GitHub copy. Returns
/// the status again.
#[tauri::command]
pub async fn repo_setup(app: State<'_, App>, github: bool) -> Result<Value, String> {
    let s = load(&app)?;
    let folder = s.projects.clone();
    let url = tauri::async_runtime::spawn_blocking(move || if github { repo::make_with_github(&folder).map(Some) } else { repo::make_local(&folder).map(|_| None) })
        .await
        .map_err(|e| e.to_string())??;
    let mut v = repo::status(&s.projects);
    v["created"] = json!(url);
    Ok(v)
}

/// What the agent is asked to do to make the repository.
#[tauri::command]
pub fn repo_prompt(app: State<App>) -> Result<String, String> {
    Ok(repo::agent_prompt(&load(&app)?.projects))
}

/// The plugin folders the scanner always looks in (the Windows standard ones). They show in the
/// list as folders that can't be removed.
#[tauri::command]
pub fn plugin_default_folders() -> Vec<String> {
    let mut v: Vec<String> = plughost::scan::default_folders().into_iter().map(|(p, _)| settings::posix(&p)).collect();
    v.dedup();
    v.sort();
    v.dedup();
    v
}

// ------------------------------------------------------------------ the wizard, links

#[tauri::command]
pub fn onboarding_done() -> bool {
    onboarding::is_done(&onboarding::file())
}

#[tauri::command]
pub fn onboarding_set(done: bool) -> Result<(), String> {
    onboarding::set_done(&onboarding::file(), done)
}

/// The pages the setup screens link to.
#[tauri::command]
pub fn open_page(which: String) -> Result<(), String> {
    let url = match which.as_str() {
        "node" => "https://nodejs.org/en/download",
        "surge" => "https://surge-synthesizer.github.io/",
        "claude" => "https://github.com/anthropics/claude-code",
        "codex" => "https://github.com/openai/codex",
        _ => return Err("No such page.".into()),
    };
    crate::projects::open_target(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_chime_is_a_valid_quiet_wav() {
        let w = chime_wav();
        assert_eq!(&w[..4], b"RIFF");
        assert_eq!(&w[8..16], b"WAVEfmt ");
        let n = u32::from_le_bytes(w[40..44].try_into().unwrap()) as usize;
        assert_eq!(w.len(), 44 + n);
        let peak = w[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]).unsigned_abs()).max().unwrap();
        assert!(peak > 3000 && peak < 20000, "peak {peak}");
        assert_eq!(u16::from_le_bytes([w[22], w[23]]), 1);
        assert_eq!(u32::from_le_bytes(w[24..28].try_into().unwrap()), 48000);
    }
}
