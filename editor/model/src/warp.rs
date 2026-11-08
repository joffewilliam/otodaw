//! Audio warp: how a clip with `warp = true` reads its sample (docs/model.md "Clip warp").
//!
//! A warp map pins seconds of the sample to beats. Beat 0 is the sample's first frame; each
//! marker pins one later point; between points the sample stretches in a straight line; after
//! the last point it plays at `warp_bpm`. The clip's `start` is seconds of the sample, so moving,
//! trimming and splitting a clip leave the markers alone.
//!
//! The song's tempo only enters where beats become output frames, so a warped clip keeps its
//! length in beats through tempo changes and ramps. A warped clip builds to one piece of audio
//! off the audio thread, named by a hash of everything that shapes it; the live player and the
//! render read that same audio.

use crate::song::{clip_beats_on, Clip, Song, WarpMarker};
use crate::timing::Timing;

/// How far a stretch of a warp map can run from `warp_bpm`, as a speed.
pub const WARP_SPEED_RANGE: (f64, f64) = (1.0 / 16.0, 16.0);

/// The sample's seconds against beats, for one clip.
#[derive(Clone, Debug, PartialEq)]
pub struct WarpMap {
    /// (seconds of the sample, beat), both rising, the first (0, 0).
    points: Vec<(f64, f64)>,
    /// Seconds of the sample a beat after the last point.
    per_beat: f64,
}

impl WarpMap {
    pub fn new(markers: &[WarpMarker], bpm: f64) -> WarpMap {
        let mut points = vec![(0.0, 0.0)];
        points.extend(markers.iter().map(|m| (m.sample.v, m.beat.v)));
        WarpMap { points, per_beat: 60.0 / bpm }
    }

    pub fn of(c: &Clip) -> WarpMap {
        WarpMap::new(&c.warp_markers, c.warp_bpm.v)
    }

    /// Seconds of the sample at `beat`.
    pub fn sample_at(&self, beat: f64) -> f64 {
        let k = self.points.partition_point(|p| p.1 <= beat);
        if k == 0 {
            return beat * self.per_beat;
        }
        let a = self.points[k - 1];
        match self.points.get(k) {
            Some(b) => a.0 + (b.0 - a.0) * (beat - a.1) / (b.1 - a.1),
            None => a.0 + (beat - a.1) * self.per_beat,
        }
    }

    /// The beat of `sample` seconds of the sample.
    pub fn beat_at(&self, sample: f64) -> f64 {
        let k = self.points.partition_point(|p| p.0 <= sample);
        if k == 0 {
            return sample / self.per_beat;
        }
        let a = self.points[k - 1];
        match self.points.get(k) {
            Some(b) => a.1 + (b.1 - a.1) * (sample - a.0) / (b.0 - a.0),
            None => a.1 + (sample - a.0) / self.per_beat,
        }
    }
}

/// A warped clip laid on the song: output frames -> seconds of the sample.
pub struct WarpPlan<'a> {
    map: WarpMap,
    timing: &'a Timing,
    /// Seconds and beats of the song where the clip starts.
    t0: f64,
    b0: f64,
    /// The beat of the map at the clip start, and the sample seconds there.
    first: f64,
    start: f64,
    /// A looped clip: the sample's end in seconds and the map's beats from `first` to it.
    pass: Option<(f64, f64)>,
    sr: f64,
}

impl<'a> WarpPlan<'a> {
    /// `sample_s`: the length of the sample in seconds.
    pub fn new(t: &'a Timing, c: &Clip, sample_s: f64, sr: f64) -> WarpPlan<'a> {
        let map = WarpMap::of(c);
        let (t0, _, b0) = clip_beats_on(t, c);
        let start = c.start.v;
        let first = map.beat_at(start);
        let pass = c.r#loop.then(|| (sample_s, map.beat_at(sample_s) - first)).filter(|p| p.1 > 0.0);
        WarpPlan { map, timing: t, t0, b0, first, start, pass, sr }
    }

    /// The frame of the sample that output frame `n` of the clip plays. In a loop the frame runs
    /// on past the sample's end, one looped length a pass.
    pub fn frame_at(&self, n: f64) -> f64 {
        // song beats since the clip start
        let d = if self.timing.steady() { n / self.sr / self.timing.beat_s() } else { self.timing.time_beat(self.t0 + n / self.sr) - self.b0 };
        let s = match self.pass {
            None => self.map.sample_at(self.first + d),
            Some((end, beats)) => {
                let k = (d / beats).floor();
                self.map.sample_at(self.first + d - k * beats) + k * (end - self.start)
            }
        };
        s * self.sr
    }

    /// The looped part of the sample in frames, None when the clip doesn't loop.
    pub fn looped(&self) -> Option<(usize, usize)> {
        self.pass.map(|(end, _)| ((self.start * self.sr).round() as usize, (end * self.sr).round() as usize))
    }
}

/// FNV-1a, 64 bits: the name of a warped build.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// The name a warped clip's audio builds under: `<sample>#<16 hex digits>`. The hash covers what
/// shapes the audio, so any change makes a new build and equal clips share one. In a song of
/// one tempo the clip's place doesn't matter.
pub fn build_name(song: &Song, t: &Timing, c: &Clip) -> String {
    let (t0, t1, b0) = clip_beats_on(t, c);
    let mut d = format!(
        "{}|{}|{}|{}|{}|{}|{}|{:x}",
        c.sample,
        c.start.v,
        c.warp_bpm.v,
        c.transpose.v,
        c.r#loop,
        c.reverse,
        c.warp_markers.iter().map(|m| format!("{}:{}", m.sample.v, m.beat.v)).collect::<Vec<_>>().join(","),
        (t1 - t0).to_bits()
    );
    if t.steady() {
        d.push_str(&format!("|{}", t.bpm()));
    } else {
        d.push_str(&format!("|{}|{}", song.tempo(), b0));
        for m in &song.tempos {
            d.push_str(&format!("|{}:{}:{}", m.bar, m.bpm.v, m.ramp));
        }
        for m in &song.sigs {
            d.push_str(&format!("|{}:{}/{}", m.bar, m.num, m.den));
        }
    }
    format!("{}#{:016x}", c.sample, fnv(&d))
}

/// A build name -> the sample or slice it plays, when it is a warped clip's.
pub fn warp_parts(name: &str) -> Option<&str> {
    name.split_once('#').map(|x| x.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::Num;

    fn map(m: &[(f64, f64)], bpm: f64) -> WarpMap {
        WarpMap::new(&m.iter().map(|&(s, b)| WarpMarker { sample: Num::f(s), beat: Num::f(b) }).collect::<Vec<_>>(), bpm)
    }

    #[test]
    fn with_no_markers_the_sample_plays_at_its_own_tempo() {
        let m = map(&[], 120.0);
        assert_eq!(m.sample_at(4.0), 2.0);
        assert_eq!(m.beat_at(2.0), 4.0);
    }

    #[test]
    fn markers_pin_and_the_rest_runs_at_the_warp_tempo() {
        let m = map(&[(1.0, 4.0), (2.0, 5.0)], 120.0);
        assert_eq!(m.sample_at(2.0), 0.5);
        assert_eq!(m.sample_at(4.0), 1.0);
        assert_eq!(m.sample_at(4.5), 1.5);
        assert_eq!(m.sample_at(7.0), 3.0);
        assert_eq!(m.beat_at(1.5), 4.5);
        assert_eq!(m.beat_at(3.0), 7.0);
    }
}
