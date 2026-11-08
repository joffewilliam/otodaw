// The sound options panel (docs/editor.md part 6; src/options): the song's offers, playing an
// option in place in the live engine, and picking through the `pick` command. Playing makes the
// option's song on a dry copy in the window's command queue (Sessions::option_song), so it sees
// the song between two lines of an agent batch; the song file does not change until a pick.

use crate::projects::{edit_lines, open_song_path};
use crate::App;
use editor_core::options::{self, OfferView};
use editor_core::playback::samples::PreState;
use editor_core::session::Edit;
use serde::Serialize;
use std::sync::Mutex;
use tauri::State;

/// The option playing now: (offer, option number, the song version it was made from).
static PLAYING: Mutex<Option<(String, i64, u64)>> = Mutex::new(None);

#[derive(Serialize)]
pub struct OptionsState {
    pub offers: Vec<OfferView>,
    /// The options file's stamp, so the page redraws only after a change.
    pub stamp: String,
    pub song_version: u64,
    /// The option playing: offer and number, the song version it was made from, and
    /// `waiting` (its samples build) or `playing`.
    pub playing: Option<Playing>,
    pub error: String,
    /// Options whose background build failed: offer, option number, one short line.
    pub failed: Vec<BuildFailure>,
}

#[derive(Serialize)]
pub struct BuildFailure {
    pub offer: String,
    pub n: i64,
    pub why: String,
}

#[derive(Serialize)]
pub struct Playing {
    pub offer: String,
    pub n: i64,
    pub version: u64,
    pub state: &'static str,
}

/// `invoke('options_state')`: the open song's offers and the option playing.
#[tauri::command]
pub fn options_state(app: State<App>) -> OptionsState {
    let song_version = app.engine.as_ref().map(|e| e.view().song_version).unwrap_or(0);
    let Ok(song) = open_song_path(&app) else {
        return OptionsState { offers: vec![], stamp: String::new(), song_version, playing: None, error: String::new(), failed: vec![] };
    };
    let stamp = options::stamp(&song).map(|(t, n)| format!("{t}:{n}")).unwrap_or_default();
    let (offers, error) = match options::offers(&song) {
        Ok(o) => (o, String::new()),
        Err(e) => (vec![], e),
    };
    let engine_state = app.engine.as_ref().and_then(|e| e.audition_state());
    let mut p = PLAYING.lock().unwrap();
    if engine_state.is_none() {
        // the song closed or opened again: nothing plays
        *p = None;
    }
    let playing = p.as_ref().zip(engine_state).map(|((offer, n, version), state)| Playing { offer: offer.clone(), n: *n, version: *version, state });
    let failed = app
        .engine
        .as_ref()
        .map(|e| e.prebuild_states())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(offer, n, st)| match st {
            PreState::Failed(why) => Some(BuildFailure { offer, n, why }),
            _ => None,
        })
        .collect();
    OptionsState { offers, stamp, song_version, playing, error, failed }
}

/// `invoke('options_play', { offer, n })`: play option `n` of `offer` in the song, looping the
/// offer's bars. Another option playing switches at a bar line.
#[tauri::command]
pub async fn options_play(app: State<'_, App>, offer: String, n: i64) -> Result<(), String> {
    let song = open_song_path(&app)?;
    let (Some(ss), Some(engine)) = (app.sessions.as_ref(), app.engine.as_ref()) else {
        return Err(app.problem.lock().unwrap().clone());
    };
    let version = engine.view().song_version;
    let o = ss.option_song(&song, &offer, n).await?;
    engine.audition(o.song, o.first, o.last)?;
    *PLAYING.lock().unwrap() = Some((offer, n, version));
    Ok(())
}

/// `invoke('options_stop')`: stop the option and go back to the song as it is.
#[tauri::command]
pub fn options_stop(app: State<App>) {
    *PLAYING.lock().unwrap() = None;
    if let Some(e) = &app.engine {
        e.audition_stop();
    }
}

/// `invoke('options_pick', { offer, n })` -> `{ ok, output }`: `pick <offer> <n>` (n null:
/// `pick <offer> none`) as the user, through the window's edit path. Stops an option playing first.
#[tauri::command]
pub async fn options_pick(app: State<'_, App>, offer: String, n: Option<i64>) -> Result<Edit, String> {
    options_stop(app.clone());
    // the offer's other options stop building; the pick makes the song they were made from
    if let Some(e) = &app.engine {
        e.prebuild(vec![]);
    }
    let which = n.map(|n| n.to_string()).unwrap_or_else(|| "none".into());
    Ok(edit_lines(&app, &[format!("pick {offer} {which}")]).await)
}

/// Build the options of the open offers in the background, from the moment an offer is made
/// (docs/editor.md part 6, "Play"). A thread looks at the options file and the song version; once
/// they have stayed the same for one look, it hands the live engine every option of every open
/// offer, which builds them one sample at a time when nothing else waits. A pick, a taken-back
/// offer or a new offer changes the file, and the engine gets the new set (the ones left out
/// stop). Starts nothing without the live engine.
pub fn start_prebuild(app: tauri::AppHandle) {
    use tauri::Manager;
    let _ = std::thread::Builder::new().name("options-prebuild".into()).spawn(move || {
        let mut seen: Option<(Option<std::path::PathBuf>, Option<(u128, u64)>, u64)> = None;
        let mut sent: Option<(Option<std::path::PathBuf>, Option<(u128, u64)>, u64)> = None;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(400));
            let app_state = app.state::<App>();
            let (Some(ss), Some(engine)) = (app_state.sessions.as_ref(), app_state.engine.as_ref()) else { return };
            let song = open_song_path(&app_state).ok();
            let now = (song.clone(), song.as_ref().and_then(|s| options::stamp(s)), engine.view().song_version);
            // the same on two looks in a row: an agent's batch or a drag is over
            let settled = seen.as_ref() == Some(&now);
            seen = Some(now.clone());
            if !settled || sent.as_ref() == Some(&now) {
                continue;
            }
            if let Some(song) = &song {
                let want = tauri::async_runtime::block_on(options::prebuild_want(ss, song));
                engine.prebuild(want);
            }
            sent = Some(now);
        }
    });
}
