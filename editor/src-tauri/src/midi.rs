//! MIDI from the window (docs/recording.md, "In the app"): the input port, thru to the armed
//! track, MIDI takes, MIDI learn and MIDI file import. The work is in `editor_core::midi`; this
//! file holds the commands, the saved choices (`midi.toml` beside settings.toml) and the thread
//! that polls the port every 2 ms.

use crate::App;
use editor_core::midi::{self, Event, MidiController, MidiFile, Request, Target};
use editor_core::playback::Player;
use editor_core::recording::{self as rec, METRO_DEV};
use music_model::song::Song;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;

const RATE: u32 = 48000;
const BLOCK: usize = editor_core::playback::player::BLOCK;
/// How often the port list is read to find a port that went away.
const LIST_EVERY: Duration = Duration::from_secs(1);

pub struct Midi {
    ctl: Mutex<MidiController>,
    /// The MIDI clock for the output callback, until the player takes it.
    hook: Mutex<Option<rec::HookItem>>,
    file: Mutex<MidiFile>,
    message: Mutex<String>,
}

impl Midi {
    /// A MIDI take session is going.
    pub fn is_recording(&self) -> bool {
        self.ctl.lock().unwrap().recording()
    }

    pub fn new() -> Midi {
        let (ctl, hook) = MidiController::new(RATE, BLOCK);
        let file = MidiFile::load(&MidiFile::path());
        let message = file.as_ref().err().cloned().unwrap_or_default();
        Midi { ctl: Mutex::new(ctl), hook: Mutex::new(Some(hook)), file: Mutex::new(file.unwrap_or_default()), message: Mutex::new(message) }
    }

    fn save(&self) {
        let mut f = self.file.lock().unwrap();
        f.mappings = self.ctl.lock().unwrap().mappings();
        if let Err(e) = f.save(&MidiFile::path()) {
            *self.message.lock().unwrap() = format!("The MIDI settings were not saved: {e}");
        }
    }

    fn say(&self, m: impl Into<String>) {
        *self.message.lock().unwrap() = m.into();
    }
}

fn player(app: &App) -> Result<Arc<Player>, String> {
    app.engine.as_ref().and_then(|e| e.player_live.clone()).ok_or_else(|| "MIDI needs the live engine (playback = \"rust\").".to_string())
}

/// The automation lane a learned control records into: the track's volume or pan, an effect's or
/// plugin's parameter (`automate <track> <param> ... fx=<n>|instrument`), or the built-in
/// instrument's value by id.
fn rec_lane(t: &Target) -> editor_core::autorec::Lane {
    let lane = |param: String, fx: Option<String>| editor_core::autorec::Lane { track: t.track.clone(), param, fx };
    if t.is_volume() {
        lane("volume".into(), None)
    } else if t.is_pan() {
        lane("pan".into(), None)
    } else if let Some(place) = &t.fx {
        lane(t.control.clone(), Some(place.clone()))
    } else {
        lane(t.param.to_string(), Some("instrument".into()))
    }
}

fn song_now(app: &App) -> Result<(PathBuf, Song), String> {
    let p = app.open.lock().unwrap().clone().ok_or("No project is open.")?;
    let s = Song::load(&p).map_err(|e| e.to_string())?;
    Ok((p, s))
}

/// The track plays an instrument (built-in or plugin): its note clips need no sample.
fn note_track(song: &Song, track: &str) -> Result<(), String> {
    let t = song.tracks.iter().find(|t| t.name == track).ok_or_else(|| format!("There is no track {track}."))?;
    if t.instrument.is_empty() {
        return Err(format!("{track} has no instrument. Pick one in its rack first."));
    }
    Ok(())
}

/// The metronome as the panel's switch has it once a MIDI take is over; with no sound input
/// open it leaves the graph.
fn click_off(p: &Player, r: &crate::record::Rec) {
    p.click_after_take(crate::record::metronome_on(r));
    p.set_take_click(false);
}

/// Give the player the MIDI clock once (the metronome comes with it).
fn hook_up(p: &Player, m: &Midi) {
    if let Some(h) = m.hook.lock().unwrap().take() {
        p.rec_hook.set_midi(Some(h));
    }
}

/// `invoke('midi_state')`: the ports, the open one, thru, a take, learning, the mappings and the
/// last message.
#[tauri::command]
pub fn midi_state(m: State<Midi>) -> Value {
    let st = m.ctl.lock().unwrap().status();
    json!({ "status": st, "saved": m.file.lock().unwrap().input, "message": m.message.lock().unwrap().clone() })
}

/// `invoke('midi_ports')` lives in appsettings.rs; this opens one. `name: null` closes the input.
/// The choice is saved, so the next start opens the same port.
#[tauri::command]
pub fn midi_input(app: State<App>, m: State<Midi>, name: Option<String>) -> Result<Value, String> {
    let p = player(&app)?;
    hook_up(&p, &m);
    if m.ctl.lock().unwrap().recording() {
        return Err("Stop recording first.".into());
    }
    let parts = match name.as_deref() {
        None => None,
        Some(n) => match midi::open_port(n) {
            Ok(x) => Some(x),
            Err(e) => {
                m.ctl.lock().unwrap().attach(&*p, None);
                m.say(e.clone());
                return Err(e);
            }
        },
    };
    let opened = parts.as_ref().map(|x| x.name.clone());
    m.ctl.lock().unwrap().attach(&*p, parts);
    m.file.lock().unwrap().input = opened.clone();
    m.save();
    m.say("");
    Ok(json!({ "input": opened }))
}

/// `invoke('midi_arm', { track })`: the keyboard plays this track's instrument (null: nothing).
#[tauri::command]
pub fn midi_arm(app: State<App>, m: State<Midi>, track: Option<String>) -> Result<(), String> {
    let p = player(&app)?;
    hook_up(&p, &m);
    if let Some(t) = track.as_deref() {
        let (_, song) = song_now(&app)?;
        note_track(&song, t)?;
    }
    m.ctl.lock().unwrap().arm(&*p, track);
    Ok(())
}

/// `invoke('midi_start', { track, fromBar, punch, loopBars, countIn })`: record MIDI on a track
/// that plays an instrument. Bars as `rec_start` takes them.
#[tauri::command]
pub fn midi_start(app: State<App>, m: State<Midi>, r: State<crate::record::Rec>, track: String, from_bar: i64, punch: Option<(i64, i64)>, loop_bars: Option<(i64, i64)>, count_in: u32) -> Result<(), String> {
    let p = player(&app)?;
    hook_up(&p, &m);
    let (_, song) = song_now(&app)?;
    note_track(&song, &track)?;
    for (a, b) in [punch, loop_bars].into_iter().flatten() {
        if a < 1 || b < a {
            return Err("A bar range is first-last, from bar 1.".into());
        }
    }
    let tempo = song.tempo_map(RATE as f64);
    let req = Request {
        track: track.clone(),
        tempo: tempo.clone(),
        play_from: tempo.frame_of_bar(from_bar.max(1) - 1),
        punch: punch.map(|(a, b)| rec::bar_range(&tempo, a, b)),
        loop_range: loop_bars.map(|(a, b)| rec::bar_range(&tempo, a, b)),
        count_in_bars: count_in.min(4),
        metronome: Some(METRO_DEV),
    };
    let mut ctl = m.ctl.lock().unwrap();
    // the keyboard plays the track it records on
    ctl.arm(&*p, Some(track));
    // the metronome and the count-in, as an audio take has them (no sound input is needed)
    p.set_take_click(true);
    p.click_for_take(crate::record::metronome_on(&r), count_in);
    if let Err(e) = p.with_engine(|e| ctl.start(e, req)) {
        drop(ctl);
        click_off(&p, &r);
        return Err(e);
    }
    drop(ctl);
    m.say("");
    Ok(())
}

#[tauri::command]
pub fn midi_stop(app: State<App>, m: State<Midi>) -> Result<(), String> {
    let p = player(&app)?;
    let mut ctl = m.ctl.lock().unwrap();
    p.with_engine(|e| ctl.stop(e));
    Ok(())
}

#[tauri::command]
pub fn midi_cancel(app: State<App>, m: State<Midi>, r: State<crate::record::Rec>) -> Result<(), String> {
    let p = player(&app)?;
    let mut ctl = m.ctl.lock().unwrap();
    p.with_engine(|e| ctl.cancel(e));
    drop(ctl);
    click_off(&p, &r);
    p.restore_loop();
    Ok(())
}

/// What a learn button points at: "volume", "pan", a built-in instrument value by name, or (with
/// `fx`) an effect's parameter (`fx` = its place in the chain) or a hosted plugin's parameter
/// (`fx` = its place or "instrument"; `control` = the parameter's id or name).
fn target(song: &Song, track: &str, control: &str, fx: Option<&str>) -> Result<Target, String> {
    let tr = song.tracks.iter().find(|t| t.name == track).ok_or_else(|| format!("There is no track {track}."))?;
    let fx = fx.filter(|f| !f.is_empty());
    if fx.is_none() && control == "volume" {
        return Ok(Target { track: track.into(), control: "volume".into(), param: 0, min: midi::VOLUME_RANGE.0, max: midi::VOLUME_RANGE.1, fx: None });
    }
    if fx.is_none() && control == "pan" {
        return Ok(Target { track: track.into(), control: "pan".into(), param: 0, min: midi::PAN_RANGE.0, max: midi::PAN_RANGE.1, fx: None });
    }
    let builtin_instrument = song.instrument(track).map(|p| p.is_builtin()).unwrap_or(false);
    if fx.is_none() || (fx == Some("instrument") && builtin_instrument) {
        let p = song.instrument(track).ok_or_else(|| format!("{track} has no instrument."))?;
        if !p.is_builtin() {
            return Err("Pick one of the instrument plugin's values.".into());
        }
        let kind = p.id.trim_start_matches("builtin:");
        let q = music_model::builtin::params(kind).into_iter().find(|q| q.name == control).ok_or_else(|| format!("The {kind} has no value {control}."))?;
        return Ok(Target { track: track.into(), control: q.name.to_string(), param: q.id, min: q.min, max: q.max, fx: None });
    }
    let place = fx.unwrap_or_default();
    // a built-in effect in the chain
    if let Ok(n) = place.parse::<usize>() {
        let spec = n.checked_sub(1).and_then(|i| tr.fx.get(i)).ok_or_else(|| format!("{track} has no effect {n}."))?;
        if music_model::song::plugin_key_of(spec).is_none() {
            let eff = music_model::fx::parse(spec)?;
            let p = eff.kind.params.iter().find(|p| p.auto && p.name.eq_ignore_ascii_case(control)).ok_or_else(|| format!("The {} has no value {control} that can move.", eff.kind.name))?;
            let (Some(lo), Some(hi)) = (p.lo_f(), p.hi_f()) else { return Err(format!("{} has no range to learn.", p.name)) };
            return Ok(Target { track: track.into(), control: p.name.to_string(), param: 0, min: lo, max: hi, fx: Some(place.to_string()) });
        }
    }
    // a hosted plugin's parameter, in the chain or as the instrument
    let mut plugins = music_model::seams::make_plugins();
    let (ps, errors) = music_model::commands::lane_params(song, plugins.as_mut(), track)?;
    let here = |f: &music_model::song::FxRef| match f {
        music_model::song::FxRef::N(n) => n.to_string() == place,
        music_model::song::FxRef::Name(s) => s == place,
    };
    let q = ps
        .iter()
        .find(|q| here(&q.fx) && (q.param.id.to_string() == control || q.param.name.eq_ignore_ascii_case(control)))
        .ok_or_else(|| errors.first().cloned().unwrap_or_else(|| format!("{track} has no parameter {control} on {place}.")))?;
    Ok(Target { track: track.into(), control: q.param.id.to_string(), param: q.param.id, min: q.param.min, max: q.param.max, fx: Some(place.to_string()) })
}

/// A target's value in the song now (for soft takeover).
fn value_of(song: &Song, t: &Target) -> Option<f64> {
    if t.is_volume() {
        return song.tracks.iter().find(|x| x.name == t.track).map(|x| x.volume_db.v);
    }
    if t.is_pan() {
        return song.tracks.iter().find(|x| x.name == t.track).map(|x| x.pan.v);
    }
    if let Some(place) = t.fx.as_deref() {
        let tr = song.tracks.iter().find(|x| x.name == t.track)?;
        let key = if let Ok(n) = place.parse::<usize>() {
            let spec = tr.fx.get(n.checked_sub(1)?)?;
            match music_model::song::plugin_key_of(spec) {
                None => {
                    let eff = music_model::fx::parse(spec).ok()?;
                    return match eff.get(&t.control) {
                        music_model::fx::Val::F(v) => Some(*v),
                        music_model::fx::Val::S(_) => None,
                    };
                }
                Some(k) => k.to_string(),
            }
        } else {
            tr.instrument.clone()
        };
        return song.plugins.get(&key)?.params.iter().find(|q| q.id == t.param).map(|q| q.value.v);
    }
    let p = song.instrument(&t.track)?;
    if let Some(v) = p.params.iter().find(|q| q.id == t.param) {
        return Some(v.value.v);
    }
    let kind = p.id.trim_start_matches("builtin:");
    let i = music_model::builtin::params(kind).iter().position(|q| q.id == t.param)?;
    music_model::builtin::preset_values(kind, &p.preset).get(i).copied().or_else(|| music_model::builtin::params(kind).get(i).map(|q| q.default))
}

/// `invoke('midi_learn', { track, control, fx })`: the next knob or fader moved binds to it. `fx`
/// is an effect's or plugin's place for their parameters; leave it out for volume, pan and the
/// built-in instrument's values.
#[tauri::command]
pub fn midi_learn(app: State<App>, m: State<Midi>, track: String, control: String, fx: Option<String>) -> Result<(), String> {
    let (_, song) = song_now(&app)?;
    let t = target(&song, &track, &control, fx.as_deref())?;
    let mut ctl = m.ctl.lock().unwrap();
    if ctl.port_name().is_none() {
        return Err("Pick a MIDI input first.".into());
    }
    ctl.learn(t);
    Ok(())
}

#[tauri::command]
pub fn midi_learn_cancel(m: State<Midi>) {
    m.ctl.lock().unwrap().cancel_learn();
}

/// `invoke('midi_forget', { index })`: remove a mapping.
#[tauri::command]
pub fn midi_forget(m: State<Midi>, index: usize) {
    m.ctl.lock().unwrap().forget(index);
    m.save();
}

/// `invoke('midi_import', { track, atBar })`: pick a .mid file and add its notes to the track
/// as one note clip from that bar.
#[tauri::command]
pub async fn midi_import(handle: AppHandle, track: String, at_bar: i64) -> Result<bool, String> {
    let h = handle.clone();
    let file = tauri::async_runtime::spawn_blocking(move || h.dialog().file().set_title("Import MIDI").add_filter("MIDI", &["mid", "midi"]).blocking_pick_file())
        .await
        .map_err(|e| e.to_string())?;
    let Some(file) = file.and_then(|f| f.into_path().ok()) else { return Ok(false) };
    midi_import_file(handle, track, file.to_string_lossy().to_string(), at_bar).await?;
    Ok(true)
}

/// `invoke('midi_import_file', { track, path, atBar })`: the same with the file given.
#[tauri::command]
pub async fn midi_import_file(handle: AppHandle, track: String, path: String, at_bar: i64) -> Result<(), String> {
    let app = handle.state::<App>();
    let (_, song) = song_now(&app)?;
    note_track(&song, &track)?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{path}: {e}"))?;
    let notes = midi::read_mid(&bytes)?;
    let line = midi::import_line(&track, &song.info.key, &notes, at_bar)?;
    let e = crate::projects::edit_lines(&app, &[line]).await;
    if e.ok {
        Ok(())
    } else {
        Err(format!("The MIDI file was not added: {}", e.error_line()))
    }
}

/// Open the saved port at start. A port that isn't there leaves the input closed and says so.
fn open_saved(app: &App, m: &Midi) {
    let Ok(p) = player(app) else { return };
    hook_up(&p, m);
    let (name, maps) = {
        let f = m.file.lock().unwrap();
        (f.input.clone(), f.mappings.clone())
    };
    m.ctl.lock().unwrap().set_mappings(&maps);
    if let Some(n) = name {
        match midi::open_port(&n) {
            Ok(parts) => m.ctl.lock().unwrap().attach(&*p, Some(parts)),
            Err(e) => m.say(e),
        }
    }
}

/// Poll the port every 2 ms: thru, learn and takes. Finished takes go into the song through the
/// hand-edit command path, one command per take.
pub fn start_poll(handle: AppHandle) {
    let _ = std::thread::Builder::new().name("midi".into()).spawn(move || {
        let app = handle.state::<App>();
        let m = handle.state::<Midi>();
        open_saved(&app, &m);
        let mut listed = Instant::now();
        let mut song: Option<(PathBuf, std::time::SystemTime, Song)> = None;
        loop {
            std::thread::sleep(Duration::from_millis(2));
            let Ok(p) = player(&app) else { continue };
            let ports = if listed.elapsed() >= LIST_EVERY && m.ctl.lock().unwrap().port_name().is_some() {
                listed = Instant::now();
                midi::ports().ok()
            } else {
                None
            };
            // the song as on disk, read again when it changes (soft takeover compares with it)
            let path = app.open.lock().unwrap().clone();
            if let Some(path) = path {
                let t = std::fs::metadata(&path).and_then(|x| x.modified()).ok();
                let stale = song.as_ref().map(|(p0, t0, _)| *p0 != path || Some(*t0) != t).unwrap_or(true);
                if stale {
                    song = Song::load(&path).ok().zip(t).map(|(s, t)| (path.clone(), t, s));
                }
            }
            let value = |t: &Target| song.as_ref().and_then(|(_, _, s)| value_of(s, t));
            let events = m.ctl.lock().unwrap().poll(Instant::now(), &*p, ports.as_deref(), &value);
            for e in events {
                match e {
                    Event::TakeDone { .. } => {}
                    Event::Finished { track, takes } => {
                        p.restore_loop();
                        click_off(&p, &handle.state::<crate::record::Rec>());
                        let msg = if takes.iter().all(|t| t.clip.notes.is_empty()) { "No notes were played.".to_string() } else { add_takes(&app, &track, &takes).err().unwrap_or_default() };
                        m.say(msg);
                    }
                    Event::PortLost(s) => {
                        click_off(&p, &handle.state::<crate::record::Rec>());
                        m.say(s);
                    }
                    Event::Learned(_) => m.save(),
                    Event::Moved { target, value } => {
                        if target.is_volume() {
                            p.set_preview(&target.track, Some(value), None);
                        } else if target.is_pan() {
                            p.set_preview(&target.track, None, Some(value));
                        } else if target.fx.as_deref().map(|f| f == "instrument").unwrap_or(true) {
                            if let Some(d) = p.instrument_device(&target.track) {
                                p.set_device_param(d, target.param, value);
                            }
                        }
                        // an effect in the chain is heard once the value rests (Commit below)
                        // automation record: the move goes into the lane until the knob rests
                        crate::autorec::touch_lane(&app, rec_lane(&target), value, (target.max - target.min).abs() * 0.005);
                    }
                    Event::Commit { target, value } => {
                        // a recorded pass goes in instead of the resting value
                        let line = match crate::autorec::release_lane(&app, &rec_lane(&target)) {
                            Some(l) => l,
                            None => Ok(target.line(value)),
                        };
                        let e = match line {
                            Ok(l) => tauri::async_runtime::block_on(crate::projects::edit_lines(&app, &[l])),
                            Err(msg) => editor_core::session::Edit::refused(msg),
                        };
                        if target.is_volume() || target.is_pan() {
                            p.clear_preview();
                        }
                        if !e.ok {
                            m.say(e.error_line());
                        }
                    }
                }
                let _ = handle.emit("midi-changed", ());
            }
            p.rec_hook.collect();
        }
    });
}

fn add_takes(app: &App, track: &str, takes: &[::recording::MidiTake]) -> Result<(), String> {
    let (_, song) = song_now(app)?;
    let tempo = song.tempo_map(RATE as f64);
    // a group name the song has not used on this track: `<track>_midi<n>`
    let base: String = track.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let group = (1..)
        .map(|n| format!("{}_midi{n}", base.trim_matches('_')))
        .find(|g| !song.clips.iter().any(|c| c.track == track && &c.take_group == g))
        .unwrap();
    let lines = midi::take_lines(track, &song.info.key, &tempo, takes, song.clips.len(), &group)?;
    if lines.is_empty() {
        return Err("No notes were played.".into());
    }
    let e = tauri::async_runtime::block_on(crate::projects::edit_lines(app, &lines));
    if e.ok {
        Ok(())
    } else {
        Err(format!("The take was not added: {}", e.error_line()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song() -> Song {
        Song::loads("[song]\nname = \"t\"\nbpm = 120.0\nbars = 8\n\n[[tracks]]\nname = \"lead\"\npan = -0.5\nfx = [\n  \"filter lp 2kHz\",\n]\n", None).unwrap()
    }

    #[test]
    fn pan_and_effect_values_can_be_learned() {
        let s = song();
        let pan = target(&s, "lead", "pan", None).unwrap();
        assert!(pan.is_pan());
        assert_eq!(value_of(&s, &pan), Some(-0.5));
        let cut = target(&s, "lead", "cutoff", Some("1")).unwrap();
        assert_eq!((cut.control.as_str(), cut.fx.as_deref(), cut.min, cut.max), ("cutoff", Some("1"), 20.0, 20000.0));
        assert_eq!(value_of(&s, &cut), Some(2000.0));
        let lane = rec_lane(&cut);
        assert_eq!((lane.param.as_str(), lane.fx.as_deref()), ("cutoff", Some("1")));
        let lane = rec_lane(&pan);
        assert_eq!((lane.param.as_str(), lane.fx), ("pan", None));
    }

    #[test]
    fn a_value_that_is_not_there_is_refused() {
        let s = song();
        assert!(target(&s, "lead", "cutoff", Some("2")).is_err());
        assert!(target(&s, "lead", "nope", Some("1")).is_err());
        assert!(target(&s, "nobody", "pan", None).is_err());
        // a choice cannot be swept by a knob
        assert!(target(&s, "lead", "mode", Some("1")).is_err());
    }
}
