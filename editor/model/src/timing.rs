//! Song time: bar positions, beats and seconds under the song's tempo changes and time
//! signatures (`[[tempo]]` and `[[signature]]` in the song file, docs/model.md "Tempo and time
//! signatures").
//!
//! A beat is a quarter note. Bars are 1-based here, as in the song file (bar 1 starts at 0 s);
//! the engine's `TempoMap` counts bars from 0. A song with no tempo changes and no signatures
//! keeps the plain formulas (bar = 4 beats of 60 / bpm seconds), so its timing is the same to the
//! last bit as before tempo changes existed.

use engine::time::{SigChange, TempoChange, TempoMap};

/// One tempo from the start of a bar on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempoMark {
    /// 1-based bar, 2 or later (bar 1 plays at the song bpm).
    pub bar: i64,
    pub bpm: crate::song::Num,
    /// The tempo ramps to `bpm` from the start of the previous change's bar (bar 1 for the
    /// first change), linear in BPM over beats, and is `bpm` from this bar on (`ramp = true`).
    pub ramp: bool,
}

/// One time signature from the start of a bar on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SigMark {
    /// 1-based bar.
    pub bar: i64,
    pub num: i64,
    pub den: i64,
}

/// The denominators a signature can have.
pub const SIG_DENS: [i64; 6] = [1, 2, 4, 8, 16, 32];

/// The song's timing, built once and asked many times.
#[derive(Clone, Debug)]
pub struct Timing {
    bpm: f64,
    /// None: one tempo and 4/4 throughout (the plain formulas). Some: the map in seconds
    /// (sample rate 1), bars from 0.
    map: Option<TempoMap>,
}

impl Timing {
    /// `bpm`: the song tempo (bar 1 on). Tempo marks and signatures must be checked first
    /// (sorted by bar, bars from 1, tempo marks from bar 2, valid signatures).
    pub fn new(bpm: f64, tempos: &[TempoMark], sigs: &[SigMark]) -> Result<Timing, String> {
        if tempos.is_empty() && sigs.is_empty() {
            return Ok(Timing { bpm, map: None });
        }
        Ok(Timing { bpm, map: Some(engine_map(1.0, bpm, tempos, sigs)?) })
    }

    /// One tempo and 4/4 throughout.
    pub fn steady(&self) -> bool {
        self.map.is_none()
    }

    /// The song tempo (at bar 1).
    pub fn bpm(&self) -> f64 {
        self.bpm
    }

    /// Seconds of one beat at the song tempo.
    pub fn beat_s(&self) -> f64 {
        60.0 / self.bpm
    }

    /// Seconds of one bar at the song tempo in 4/4.
    pub fn bar_s(&self) -> f64 {
        4.0 * self.beat_s()
    }

    /// Quarter-note beats in bar `bar` (1-based).
    pub fn bar_beats(&self, bar: i64) -> f64 {
        match &self.map {
            None => 4.0,
            Some(m) => m.beat_of_bar(bar) - m.beat_of_bar(bar - 1),
        }
    }

    /// Quarter-note beats in bars `first` ..= `last` (1-based).
    pub fn span_beats(&self, first: i64, last: i64) -> f64 {
        match &self.map {
            None => 4.0 * (last - first + 1) as f64,
            Some(m) => m.beat_of_bar(last) - m.beat_of_bar(first - 1),
        }
    }

    /// Time signature of bar `bar` (1-based).
    pub fn sig_at_bar(&self, bar: i64) -> (u32, u32) {
        match &self.map {
            None => (4, 4),
            Some(m) => m.sig_at_beat(m.beat_of_bar(bar - 1)),
        }
    }

    /// Beats from the song start to bar position `bar` (1.0 = song start, 9.5 = half way
    /// through bar 9).
    pub fn beat_at(&self, bar: f64) -> f64 {
        match &self.map {
            None => (bar - 1.0) * 4.0,
            Some(m) => {
                let b = bar.floor();
                let at = m.beat_of_bar(b as i64 - 1);
                at + (bar - b) * (m.beat_of_bar(b as i64) - at)
            }
        }
    }

    /// Bar position (1-based, fractional) of a beat.
    pub fn bar_at_beat(&self, beat: f64) -> f64 {
        match &self.map {
            None => beat / 4.0 + 1.0,
            Some(m) => {
                let (bar, in_bar) = m.bar_of_beat(beat);
                let len = m.beat_of_bar(bar + 1) - m.beat_of_bar(bar);
                (bar + 1) as f64 + in_bar / len
            }
        }
    }

    /// Seconds from the song start to a beat.
    pub fn beat_time(&self, beat: f64) -> f64 {
        match &self.map {
            None => beat * self.beat_s(),
            Some(m) => m.frame_of_beat(beat),
        }
    }

    /// Beat at a time in seconds.
    pub fn time_beat(&self, t: f64) -> f64 {
        match &self.map {
            None => t / self.beat_s(),
            Some(m) => m.beat_of_frame(t),
        }
    }

    /// Seconds from the song start to bar position `bar` (1.0 = song start).
    pub fn bar_time(&self, bar: f64) -> f64 {
        match &self.map {
            None => (bar - 1.0) * self.bar_s(),
            Some(_) => self.beat_time(self.beat_at(bar)),
        }
    }

    /// Bar position (1-based, fractional) at a time in seconds.
    pub fn time_bar(&self, t: f64) -> f64 {
        match &self.map {
            None => t / self.bar_s() + 1.0,
            Some(_) => self.bar_at_beat(self.time_beat(t)),
        }
    }

    /// Tempo at a beat.
    pub fn bpm_at_beat(&self, beat: f64) -> f64 {
        match &self.map {
            None => self.bpm,
            Some(m) => m.bpm_at_beat(beat),
        }
    }

    /// The tempo a clip starting at `beat` starts at (`TempoMap::bpm_from_beat`).
    pub fn bpm_from_beat(&self, beat: f64) -> f64 {
        match &self.map {
            None => self.bpm,
            Some(m) => m.bpm_from_beat(beat),
        }
    }

    /// Whether any tempo change ramps.
    pub fn has_ramps(&self) -> bool {
        self.map.as_ref().map(|m| m.has_ramps()).unwrap_or(false)
    }

    /// Seconds from the song start to `beat` beats after a clip start at `t0` / `b0`: the plain
    /// `t0 + beats * beat_s` for a steady song.
    pub fn after(&self, t0: f64, b0: f64, beats: f64) -> f64 {
        match &self.map {
            None => t0 + beats * self.beat_s(),
            Some(_) => self.beat_time(b0 + beats),
        }
    }
}

/// The engine's tempo map at a sample rate (bars from 0).
pub fn engine_map(sr: f64, bpm: f64, tempos: &[TempoMark], sigs: &[SigMark]) -> Result<TempoMap, String> {
    if tempos.is_empty() && sigs.is_empty() {
        return Ok(TempoMap::constant(sr, bpm));
    }
    let mut sc = vec![SigChange { bar: 0, num: 4, den: 4 }];
    for s in sigs {
        let c = SigChange { bar: s.bar - 1, num: s.num as u32, den: s.den as u32 };
        if c.bar == 0 {
            sc[0] = c;
        } else {
            sc.push(c);
        }
    }
    // beats of the tempo marks: from the signatures alone
    let beats = TempoMap::new(1.0, &[TempoChange::step(0.0, bpm)], &sc)?;
    let mut tc = vec![TempoChange::step(0.0, bpm)];
    for t in tempos {
        tc.push(TempoChange { beat: beats.beat_of_bar(t.bar - 1), bpm: t.bpm.v, ramp: t.ramp });
    }
    TempoMap::new(sr, &tc, &sc)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::Num;

    #[test]
    fn steady_song_uses_the_plain_formulas() {
        let t = Timing::new(140.0, &[], &[]).unwrap();
        assert!(t.steady());
        assert_eq!(t.bar_time(9.0), 8.0 * (4.0 * (60.0 / 140.0)));
        assert_eq!(t.bar_beats(3), 4.0);
    }

    #[test]
    fn a_tempo_change_moves_later_bars() {
        // 8 bars at 120 (16 s), then 60 bpm: bar 9 at 16 s, bar 10 at 20 s
        let t = Timing::new(120.0, &[TempoMark { bar: 9, bpm: Num::i(60), ramp: false }], &[]).unwrap();
        assert_eq!(t.bar_time(9.0), 16.0);
        assert_eq!(t.bar_time(10.0), 20.0);
        assert_eq!(t.bar_time(9.5), 18.0);
        assert!((t.time_bar(18.0) - 9.5).abs() < 1e-12);
        assert_eq!(t.bpm_at_beat(32.0), 60.0);
        assert_eq!(t.bpm_at_beat(31.9), 120.0);
    }

    #[test]
    fn signatures_change_bar_lengths() {
        // bar 1-2 in 4/4, bar 3 on in 7/8 (3.5 beats)
        let t = Timing::new(120.0, &[], &[SigMark { bar: 3, num: 7, den: 8 }]).unwrap();
        assert_eq!(t.bar_beats(2), 4.0);
        assert_eq!(t.bar_beats(3), 3.5);
        assert_eq!(t.beat_at(4.0), 11.5);
        assert_eq!(t.sig_at_bar(5), (7, 8));
        // a tempo mark after a signature sits at that bar's beat
        let t = Timing::new(120.0, &[TempoMark { bar: 4, bpm: Num::i(60), ramp: false }], &[SigMark { bar: 1, num: 3, den: 4 }]).unwrap();
        assert_eq!(t.beat_at(4.0), 9.0);
        assert_eq!(t.bar_time(4.0), 4.5);
        assert_eq!(t.bar_time(5.0), 7.5);
    }

    #[test]
    fn a_ramp_runs_from_the_previous_change_to_its_bar() {
        // bar 1-4 at 120; bar 5 steps to 100; bar 9 ramps 100 -> 140 over bars 5-8 (16 beats)
        let marks = [TempoMark { bar: 5, bpm: Num::i(100), ramp: false }, TempoMark { bar: 9, bpm: Num::i(140), ramp: true }];
        let t = Timing::new(120.0, &marks, &[]).unwrap();
        assert!(t.has_ramps());
        assert_eq!(t.bar_time(5.0), 8.0);
        assert!((t.bpm_at_beat(t.beat_at(7.0)) - 120.0).abs() < 1e-12);
        assert_eq!(t.bpm_at_beat(t.beat_at(9.0)), 140.0);
        // 60 / k ln(140 / 100), k = 40 / 16 BPM a beat
        let ramp_s = 60.0 / (40.0 / 16.0) * (1.4f64).ln();
        assert!((t.bar_time(9.0) - (8.0 + ramp_s)).abs() < 1e-12);
        // a fine sum over the ramp
        let n = 200_000;
        let mut sum = 0.0;
        for i in 0..n {
            let x = (i as f64 + 0.5) * 16.0 / n as f64;
            sum += 60.0 / (100.0 + 2.5 * x) * 16.0 / n as f64;
        }
        assert!((ramp_s - sum).abs() < 1e-8);
        // bar position <-> seconds both ways, through the ramp
        for i in 0..300 {
            let bar = 1.0 + i as f64 * 0.041;
            assert!((t.time_bar(t.bar_time(bar)) - bar).abs() < 1e-9, "bar {bar}");
            let s = i as f64 * 0.09;
            assert!((t.bar_time(t.time_bar(s)) - s).abs() < 1e-9, "s {s}");
        }
        // the first change ramps from bar 1
        let t = Timing::new(120.0, &[TempoMark { bar: 3, bpm: Num::i(60), ramp: true }], &[]).unwrap();
        let k = -60.0 / 8.0;
        assert!((t.bar_time(3.0) - 60.0 / k * 0.5f64.ln()).abs() < 1e-12);
    }
}
