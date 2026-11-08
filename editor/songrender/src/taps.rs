//! What the live engine's effects publish for the editor to draw: the spectrum analyser's bands.
//!
//! An effect with a `Device::tap` row of atomics is entered here when the live mapping makes it
//! (`mapping::map_song` with `offline` false, so a render never takes the place of a playing
//! effect). The editor asks for the row by track and place in the chain, as it asks for the
//! meters; reading is atomic loads, the audio thread is never waited for.
//!
//! Rows are kept by track and place, not by device id: two engines (the tests run several) may
//! number their devices alike. A device kept over a new mapping keeps its row: the track's earlier
//! entries are looked up by device id within that track.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

type Row = Arc<[AtomicU32]>;

#[derive(Default)]
struct Taps {
    /// (track, place from 1) -> (device id, row).
    places: HashMap<(String, usize), (u64, Row)>,
    /// The track's entries before the mapping in progress.
    before: HashMap<String, Vec<(u64, Row)>>,
}

static TAPS: Mutex<Option<Taps>> = Mutex::new(None);

fn with<T>(f: impl FnOnce(&mut Taps) -> T) -> T {
    let mut g = TAPS.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Taps::default))
}

/// A track's chain is being mapped again: its entries go, the devices kept can take theirs back.
pub fn clear_track(track: &str) {
    with(|t| {
        let old: Vec<(u64, Row)> = t.places.iter().filter(|((n, _), _)| n == track).map(|(_, v)| v.clone()).collect();
        t.places.retain(|(n, _), _| n != track);
        t.before.insert(track.to_string(), old);
    });
}

/// The effect at `place` (from 1) on `track` is device `id`. `row` is the device's tap when it is
/// new; a kept device (`row` None, or a new one with no tap) takes the row it had before.
pub fn place(track: &str, place: usize, id: u64, row: Option<Row>) {
    with(|t| {
        let row = row.or_else(|| t.before.get(track).and_then(|v| v.iter().find(|(i, _)| *i == id).map(|(_, r)| r.clone())));
        if let Some(row) = row {
            t.places.insert((track.to_string(), place), (id, row));
        }
    });
}

/// The row of the effect at `place` on `track`: the band values (dB) and the update count.
pub fn read(track: &str, place: usize) -> Option<(Vec<f32>, u32)> {
    let row = with(|t| t.places.get(&(track.to_string(), place)).map(|(_, r)| r.clone()))?;
    let n = row.len().checked_sub(1)?;
    let bands = (0..n).map(|k| f32::from_bits(row[k].load(Ordering::Relaxed))).collect();
    Some((bands, row[n].load(Ordering::Relaxed)))
}
