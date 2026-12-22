//! Audio recording from the window (docs/editor.md, "Recording"): the input picker, monitor,
//! metronome, count-in, punch and loop, and the Record, Stop and Cancel actions. The work is in
//! `editor_core::recording`; this file holds the commands and the thread that polls the takes
//! and adds finished ones to the song through the same command path as every hand edit.

use crate::App;
use editor_core::playback::Player;
use editor_core::project::Layout;
use editor_core::recording::{self as rec, Controller, Event, Request, METRO_DEV, MONITOR_DEV};
use ::recording::ChannelMap;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager, State};

const RATE: u32 = 48000;
const BLOCK: usize = editor_core::playback::player::BLOCK;

/// The panel's settings, as the window last set them.
#[derive(Clone, Debug, Default)]
struct Cfg {
    device: Option<String>,
    channels: String,
    monitor: bool,
    metronome: bool,
}

pub struct Rec {
    ctl: Mutex<Controller>,
    cfg: Mutex<Cfg>,
    /// The last thing that happened, for the panel (empty: nothing to say).
    message: Mutex<String>,
    /// The take session's track, while one runs.
    take_song: Mutex<Option<std::path::PathBuf>>,
}

impl Rec {
    pub fn new() -> Rec {
        Rec { ctl: Mutex::new(Controller::new(RATE)), cfg: Mutex::new(Cfg { channels: "1".into(), ..Cfg::default() }), message: Mutex::new(String::new()), take_song: Mutex::new(None) }
    }
}

fn player(app: &App) -> Result<Arc<Player>, String> {
    app.engine.as_ref().and_then(|e| e.player_live.clone()).ok_or_else(|| "Recording needs the live engine (playback = \"rust\").".to_string())
}

fn song_path(app: &App) -> Result<std::path::PathBuf, String> {
    app.open.lock().unwrap().clone().ok_or_else(|| "No project is open.".into())
}

/// "1" is channel 1 alone, "1-2" a stereo pair (1-based, as the panel shows them).
pub fn parse_channels(s: &str) -> Result<ChannelMap, String> {
    let bad = || format!("Channels \"{s}\" are not 1, 2, ... or a pair like 1-2.");
    let n = |x: &str| x.trim().parse::<usize>().ok().filter(|v| *v >= 1).map(|v| v - 1).ok_or_else(bad);
    match s.split_once('-') {
        Some((a, b)) => Ok(ChannelMap::Stereo { left: n(a)?, right: n(b)? }),
        None => Ok(ChannelMap::Mono(n(s)?)),
    }
}

/// `invoke('rec_inputs')`: the sound inputs, the default first.
#[tauri::command]
pub fn rec_inputs() -> Result<Vec<rec::InputDevice>, String> {
    rec::input_devices()
}

/// `invoke('rec_state')`: the input, latency, level, whether a take runs, and the last message.
#[tauri::command]
pub fn rec_state(r: State<Rec>) -> Value {
    let st = r.ctl.lock().unwrap().status();
    let cfg = r.cfg.lock().unwrap().clone();
    json!({
        "status": st,
        "device": cfg.device,
        "channels": cfg.channels,
        "monitor": cfg.monitor,
        "metronome": cfg.metronome,
        "message": r.message.lock().unwrap().clone(),
    })
}

/// `invoke('rec_input', { device, channels })`: open this input (None: the Windows default) on
/// these channels. A device that can't open (blocked, gone) keeps the old one closed and says why.
#[tauri::command]
pub fn rec_input(app: State<App>, r: State<Rec>, device: Option<String>, channels: String) -> Result<Value, String> {
    let p = player(&app)?;
    let mut ctl = r.ctl.lock().unwrap();
    open_in(&p, &r, &mut ctl, device, channels)
}

/// Open an input for `ctl`. A device that can't open leaves the controller with no input.
fn open_in(p: &Player, r: &Rec, ctl: &mut Controller, device: Option<String>, channels: String) -> Result<Value, String> {
    let map = parse_channels(&channels)?;
    if ctl.recording() {
        return Err("Stop recording first.".into());
    }
    let manual = ctl.latency().map(|l| l.get().manual_frames).unwrap_or(0);
    ctl.detach()?;
    p.rec_hook.set(None);
    let (parts, monitor, hook) = rec::open_input(device.clone(), map, RATE, BLOCK)?;
    parts.latency.set_manual_frames(manual);
    let info = json!({ "device": parts.device, "rate": parts.device_rate });
    ctl.attach(parts)?;
    p.rec_hook.set(Some(hook));
    p.set_record_parts(true, Some(monitor));
    let mut cfg = r.cfg.lock().unwrap();
    cfg.device = device;
    cfg.channels = channels;
    p.set_device_param(MONITOR_DEV, rec::PARAM_MONITOR, if cfg.monitor { 1.0 } else { 0.0 });
    p.set_device_param(METRO_DEV, rec::METRO_ON, if cfg.metronome { 1.0 } else { 0.0 });
    r.message.lock().unwrap().clear();
    Ok(info)
}

/// Whether the panel's metronome switch is on (a MIDI take follows it too).
pub fn metronome_on(r: &Rec) -> bool {
    r.cfg.lock().unwrap().metronome
}

/// `invoke('rec_close')`: close the input.
#[tauri::command]
pub fn rec_close(app: State<App>, r: State<Rec>) -> Result<(), String> {
    let p = player(&app)?;
    r.ctl.lock().unwrap().detach()?;
    p.rec_hook.set(None);
    p.set_record_parts(false, None);
    Ok(())
}

/// `invoke('rec_set', { monitor, metronome, offsetMs })`: input monitoring, the metronome, and the
/// manual latency offset in milliseconds.
#[tauri::command]
pub fn rec_set(app: State<App>, r: State<Rec>, monitor: Option<bool>, metronome: Option<bool>, offset_ms: Option<f64>) -> Result<(), String> {
    let p = player(&app)?;
    {
        let mut cfg = r.cfg.lock().unwrap();
        if let Some(m) = monitor {
            cfg.monitor = m;
            p.set_device_param(MONITOR_DEV, rec::PARAM_MONITOR, if m { 1.0 } else { 0.0 });
        }
        if let Some(m) = metronome {
            cfg.metronome = m;
            p.set_device_param(METRO_DEV, rec::PARAM_COUNT_IN_ONLY, 0.0);
            p.set_device_param(METRO_DEV, rec::METRO_ON, if m { 1.0 } else { 0.0 });
        }
    }
    if let Some(ms) = offset_ms {
        if !ms.is_finite() || ms.abs() > 500.0 {
            return Err("The offset is between -500 and 500 ms.".into());
        }
        if let Some(l) = r.ctl.lock().unwrap().latency() {
            l.set_manual_ms(ms);
        }
    }
    Ok(())
}

/// `invoke('rec_start', { track, fromBar, punch, loopBars, countIn })`: record on `track` from
/// bar `fromBar`; `punch` and `loopBars` are first and last bar, both included.
#[tauri::command]
pub fn rec_start(app: State<App>, r: State<Rec>, track: String, from_bar: i64, punch: Option<(i64, i64)>, loop_bars: Option<(i64, i64)>, count_in: u32) -> Result<(), String> {
    start_pass(&app, &r, track, from_bar, punch, loop_bars, count_in)
}

/// The record panel's Record, and the agent's `record` tool. With no input open, or one that has
/// stopped sending, it opens the last one set (at first the default input, channel 1). A track
/// that is not in the song yet is added with the take, in the same undo step (`add_takes`).
pub fn start_pass(app: &App, r: &Rec, track: String, from_bar: i64, punch: Option<(i64, i64)>, loop_bars: Option<(i64, i64)>, count_in: u32) -> Result<(), String> {
    let p = player(app)?;
    let song_file = song_path(app)?;
    let settings = app.settings_now().ok_or_else(|| app.problem.lock().unwrap().clone())?;
    let folder = Layout::of(&song_file, &settings).samples.ok_or("Only a project folder takes recordings. Save as makes one.")?;
    let song = music_model::song::Song::load(&song_file).map_err(|e| e.to_string())?;
    if track.trim().is_empty() {
        return Err("Pick a track to record on.".into());
    }
    if let Some(t) = song.tracks.iter().find(|t| t.name == track) {
        if t.kind != "track" && !t.kind.is_empty() {
            return Err(format!("{track} is a {} track. Record on a plain track.", t.kind));
        }
        if !t.instrument.is_empty() {
            return Err(format!("{track} plays an instrument. Record on a plain track."));
        }
    }
    for (a, b) in [punch, loop_bars].into_iter().flatten() {
        if a < 1 || b < a {
            return Err("A bar range is first-last, from bar 1.".into());
        }
    }
    let tempo = song.tempo_map(RATE as f64);
    let req = Request {
        track: track.clone(),
        folder,
        tempo: tempo.clone(),
        play_from: tempo.frame_of_bar(from_bar.max(1) - 1),
        punch: punch.map(|(a, b)| rec::bar_range(&tempo, a, b)),
        loop_range: loop_bars.map(|(a, b)| rec::bar_range(&tempo, a, b)),
        count_in_bars: count_in.min(4),
        metronome: Some(METRO_DEV),
    };
    let mut ctl = r.ctl.lock().unwrap();
    if !ctl.recording() && !ctl.input_ready() {
        let cfg = r.cfg.lock().unwrap().clone();
        open_in(&p, r, &mut ctl, cfg.device, cfg.channels)?;
    }
    // the count-in clicks even with the metronome off
    let metronome = r.cfg.lock().unwrap().metronome;
    p.click_for_take(metronome, count_in);
    if let Err(e) = p.with_engine(|e| ctl.start(e, req)) {
        p.restore_loop();
        p.click_after_take(metronome);
        return Err(e);
    }
    *r.take_song.lock().unwrap() = Some(song_file);
    r.message.lock().unwrap().clear();
    Ok(())
}

/// `invoke('rec_stop')`: stop; the takes go into the song once their files are complete.
#[tauri::command]
pub fn rec_stop(app: State<App>, r: State<Rec>) -> Result<(), String> {
    stop_pass(&app, &r)
}

pub fn stop_pass(app: &App, r: &Rec) -> Result<(), String> {
    let p = player(app)?;
    let mut ctl = r.ctl.lock().unwrap();
    p.with_engine(|e| ctl.stop(e));
    Ok(())
}

/// `invoke('rec_cancel')`: stop and keep nothing.
#[tauri::command]
pub fn rec_cancel(app: State<App>, r: State<Rec>) -> Result<(), String> {
    cancel_pass(&app, &r)
}

pub fn cancel_pass(app: &App, r: &Rec) -> Result<(), String> {
    let p = player(app)?;
    let mut ctl = r.ctl.lock().unwrap();
    p.with_engine(|e| ctl.cancel(e));
    Ok(())
}

/// A take session is going (the panel's Record is pressed).
pub fn is_recording(r: &Rec) -> bool {
    r.ctl.lock().unwrap().recording()
}

/// Poll the takes every 20 ms; add finished sessions to the song and tell the window.
pub fn start_poll(handle: tauri::AppHandle) {
    let _ = std::thread::Builder::new().name("recording".into()).spawn(move || loop {
        std::thread::sleep(Duration::from_millis(20));
        let app = handle.state::<App>();
        let r = handle.state::<Rec>();
        let (events, take_song) = {
            let mut ctl = r.ctl.lock().unwrap();
            let events = ctl.poll(Instant::now());
            let take_song = if ctl.recording() { None } else { r.take_song.lock().unwrap().take() };
            (events, take_song)
        };
        for e in events {
            let msg = match e {
                Event::TakeStarted { .. } | Event::TakeDone(_) => {
                    let _ = handle.emit("rec-changed", ());
                    continue;
                }
                Event::Finished { track, takes } => {
                    after_session(&app, &r);
                    if takes.is_empty() {
                        "Nothing was recorded.".to_string()
                    } else {
                        match take_song.as_deref().ok_or_else(|| "Recording project unavailable.".to_string())
                            .and_then(|song| add_takes(&app, song, &track, &takes)) {
                            Ok(()) => format!("Recorded on {track}."),
                            Err(e) => e,
                        }
                    }
                }
                Event::Canceled => {
                    after_session(&app, &r);
                    String::new()
                }
                Event::Failed(m) => {
                    after_session(&app, &r);
                    if let Ok(p) = player(&app) {
                        if !r.ctl.lock().unwrap().has_input() {
                            p.rec_hook.set(None);
                        }
                    }
                    m
                }
                Event::InputLost(m) => m,
            };
            *r.message.lock().unwrap() = msg;
            let _ = handle.emit("rec-changed", ());
        }
        if let Ok(p) = player(&app) {
            p.rec_hook.collect();
        }
    });
}

/// The song's loop and the metronome as they were before the take.
fn after_session(app: &App, r: &Rec) {
    if let Ok(p) = player(app) {
        p.restore_loop();
        p.click_after_take(r.cfg.lock().unwrap().metronome);
    }
}

/// One batch: the take files as song samples and their clips.
fn add_takes(app: &App, song_file: &std::path::Path, track: &str, takes: &[::recording::Take]) -> Result<(), String> {
    let song = music_model::song::Song::load(song_file).map_err(|e| e.to_string())?;
    let timing = song.timing();
    let lines = rec::take_edit_lines(&song, track, RATE, takes);
    let e = tauri::async_runtime::block_on(async {
        let _change = app.ops.read().await;
        match &app.sessions {
            Some(sessions) => sessions.edit(song_file, &lines).await,
            None => editor_core::session::Edit::refused(app.problem.lock().unwrap().clone()),
        }
    });
    if e.ok {
        if let Some(settings) = app.settings_now() {
            rec::log_takes(&Layout::of(song_file, &settings).logs, track, &timing, RATE, takes, &lines);
        }
        Ok(())
    } else {
        Err(format!("Couldn’t add the take: {}. Audio saved at {}.", e.error_line(), takes[0].path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_read_as_one_channel_or_a_pair() {
        assert_eq!(parse_channels("1").unwrap(), ChannelMap::Mono(0));
        assert_eq!(parse_channels("3-4").unwrap(), ChannelMap::Stereo { left: 2, right: 3 });
        assert!(parse_channels("0").is_err());
        assert!(parse_channels("x").is_err());
    }
}
