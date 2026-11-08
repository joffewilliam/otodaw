//! What the live engine's effects publish for the editor to draw: the spectrum analyser's bands.
//!
//! An effect with a `Device::tap` row of atomics is entered here when the live mapping makes it
//! (`mapping::map_song` with `offline` false, so a render never takes the place of a playing
//! effect). The editor asks for the row by track and place in the chain, as it asks for the
//! meters; reading is atomic loads, the audio thread is never waited for.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

type Row = Arc<[AtomicU32]>;

#[derive(Default)]
struct Taps {
    /// Device id -> its row.
    rows: HashMap<u64, Row>,
    /// (track, place from 1) -> device id.
    places: HashMap<(String, usize), u64>,
}

static TAPS: Mutex<Option<Taps>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Taps) -> T) -> T {
    let mut g = TAPS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Taps::default))
}

/// A track's chain was mapped again: forget its places (the entries follow).
pub fn clear_track(track: &str) {
    with(|t| t.places.retain(|(n, _), _| n != track));
}

/// Device `id` is new and has a row: remember it.
pub fn add(id: u64, row: Row) {
    with(|t| {
        t.rows.insert(id, row);
    });
}

/// The effect at `place` (from 1) on `track` is device `id`.
pub fn place(track: &str, place: usize, id: u64) {
    with(|t| {
        t.places.insert((track.to_string(), place), id);
        // rows nobody's place names any more can go
        if t.rows.len() > 64 {
            let used: Vec<u64> = t.places.values().copied().collect();
            t.rows.retain(|k, _| used.contains(k));
        }
    });
}

/// The row of the effect at `place` on `track`: the band values (dB) and the update count.
pub fn read(track: &str, place: usize) -> Option<(Vec<f32>, u32)> {
    let row = with(|t| t.places.get(&(track.to_string(), place)).and_then(|id| t.rows.get(id).cloned()))?;
    let n = row.len().checked_sub(1)?;
    let bands = (0..n).map(|k| f32::from_bits(row[k].load(Ordering::Relaxed))).collect();
    Some((bands, row[n].load(Ordering::Relaxed)))
}
