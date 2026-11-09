// The background tests of instrument sounds (editor_core::sound_prep) in the app: it starts when
// the plugin list is known at launch and after each plugin scan, pauses while the editor plays,
// records or runs an agent turn, and stops when the app quits. It shows nothing.

use crate::{acp_mcp, midi, record, App};
use editor_core::sound_prep::SoundPrep;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, Manager};

/// The worker, kept as managed state (None: it is off, `MUSIC_EDITOR_MUTE`).
pub struct Prep(Option<SoundPrep>);

/// The editor is busy with something the tests must not slow down.
fn busy(playing: bool, recording: bool, agent_turn: bool) -> bool {
    playing || recording || agent_turn
}

/// Start the worker. The plugin list is known when the scanner's file exists; a first launch
/// has none, and the scan that makes it calls `after_scan`.
pub fn start(app: &AppHandle) {
    let h = app.clone();
    let gate = Arc::new(move || {
        let playing = h.state::<App>().engine.as_ref().map(|e| e.shared.playing.load(Ordering::Relaxed)).unwrap_or(false);
        let recording = record::is_recording(&h.state::<record::Rec>()) || h.state::<midi::Midi>().is_recording();
        let agent_turn = acp_mcp::turn().map(|t| t.running()).unwrap_or(false);
        busy(playing, recording, agent_turn)
    });
    let prep = SoundPrep::start(gate);
    if let Some(p) = &prep {
        if songrender::plugins::scan_cache_path().exists() {
            p.start_run();
        }
    }
    app.manage(Prep(prep));
}

/// A plugin scan finished and the song engine reads the new list: test the new sounds.
pub fn after_scan(app: &AppHandle) {
    if let Some(p) = app.try_state::<Prep>() {
        if let Some(w) = &p.0 {
            w.start_run();
        }
    }
}

/// The app quits: end the worker after the sound it is testing.
pub fn stop(app: &AppHandle) {
    if let Some(p) = app.try_state::<Prep>() {
        if let Some(w) = &p.0 {
            w.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::busy;

    #[test]
    fn it_waits_for_playing_recording_and_an_agent_turn() {
        assert!(!busy(false, false, false));
        assert!(busy(true, false, false));
        assert!(busy(false, true, false));
        assert!(busy(false, false, true));
    }
}
