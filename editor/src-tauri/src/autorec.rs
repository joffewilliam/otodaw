// Recording knob moves into automation lanes (editor_core::autorec; docs/editor.md,
// "Recording knob moves"): the transport's automation record switch, and the touch, move and
// release of a control in the window. A MIDI-learned control goes through the same recorder
// (midi.rs). The position is the live player's, so it needs playback = "rust".
use crate::App;
use editor_core::autorec::{Lane, Recorder};
use editor_core::midi::Live;
use editor_core::playback::player::SR;
use music_model::song::Song;
use music_model::timing::Timing;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use tauri::State;

struct AutoRec {
    on: AtomicBool,
    rec: Mutex<Recorder>,
    /// Bar lengths and tempos of the song the pass started in.
    timing: Mutex<Timing>,
}

fn state() -> &'static AutoRec {
    static S: OnceLock<AutoRec> = OnceLock::new();
    S.get_or_init(|| AutoRec { on: AtomicBool::new(false), rec: Mutex::new(Recorder::new()), timing: Mutex::new(Timing::new(120.0, &[], &[]).unwrap()) })
}

/// Is automation record on?
pub fn on() -> bool {
    state().on.load(Ordering::Relaxed)
}

/// The bar the player is at, while it plays.
fn bar_now(app: &App) -> Option<f64> {
    let p = app.engine.as_ref()?.player_live.clone()?;
    if !p.playing() {
        return None;
    }
    Some(state().timing.lock().unwrap().time_bar(p.position() as f64 / SR))
}

fn song_now(app: &App) -> Result<Song, String> {
    let p = app.open.lock().unwrap().clone().ok_or("No project is open.")?;
    Song::load(&p)
}

/// The control was touched: a pass starts when record is on and the song plays. True: it is
/// recording (release it with `release`; the window then leaves the control's own value alone).
pub fn touch_lane(app: &App, lane: Lane, value: f64, tol: f64) -> bool {
    if !on() {
        return false;
    }
    if !state().rec.lock().unwrap().holding(&lane) {
        let Ok(song) = song_now(app) else { return false };
        *state().timing.lock().unwrap() = song.timing();
    }
    let Some(bar) = bar_now(app) else { return false };
    state().rec.lock().unwrap().touch(lane, bar, value, tol.max(0.0));
    true
}

pub fn move_lane(app: &App, lane: &Lane, value: f64) {
    if let Some(bar) = bar_now(app) {
        state().rec.lock().unwrap().moved(lane, bar, value);
    }
}

/// The `automate` line of the pass that ends now, if the lane was held.
pub fn release_lane(app: &App, lane: &Lane) -> Option<Result<String, String>> {
    if !state().rec.lock().unwrap().holding(lane) {
        return None;
    }
    let song = match song_now(app) {
        Ok(s) => s,
        Err(e) => {
            state().rec.lock().unwrap().cancel(lane);
            return Some(Err(e));
        }
    };
    let bar = bar_now(app).unwrap_or(f64::NEG_INFINITY);
    state().rec.lock().unwrap().release(lane, &song, bar)
}

/// Switch automation record on or off.
#[tauri::command]
pub fn autorec_set(on: bool) {
    state().on.store(on, Ordering::Relaxed);
}

#[tauri::command]
pub fn autorec_state() -> bool {
    on()
}

/// A control was pressed: true when its moves are being recorded.
#[tauri::command]
pub fn autorec_touch(app: State<App>, lane: Lane, value: f64, tol: f64) -> bool {
    touch_lane(&app, lane, value, tol)
}

#[tauri::command]
pub fn autorec_move(app: State<App>, lane: Lane, value: f64) {
    move_lane(&app, &lane, value);
}

/// A control was let go: its pass goes into the song as one change. True when one was written.
#[tauri::command]
pub async fn autorec_release(app: State<'_, App>, lane: Lane) -> Result<bool, String> {
    let Some(line) = release_lane(&app, &lane) else { return Ok(false) };
    let line = line?;
    let e = crate::projects::edit_lines(&app, &[line]).await;
    if !e.ok {
        return Err(e.error_line());
    }
    Ok(true)
}
