//! Musical time: the tempo map (tempo and time signature changes) and the transport state
//! devices see. The graph places everything in frames; the tempo map converts beats and bars to
//! frames when a graph is built, and back for the transport, the metronome and the next-bar rule.
//!
//! A beat is a quarter note. Tempo changes are steps at a beat; time signature changes start at a
//! bar.

/// One tempo from `beat` on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempoChange {
    pub beat: f64,
    pub bpm: f64,
}

/// One time signature from bar `bar` (0-based) on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SigChange {
    pub bar: i64,
    pub num: u32,
    pub den: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct TempoSeg {
    beat: f64,
    frame: f64,
    bpm: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SigSeg {
    bar: i64,
    beat: f64,
    num: u32,
    den: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TempoMap {
    sample_rate: f64,
    tempo: Vec<TempoSeg>,
    sig: Vec<SigSeg>,
}

impl TempoMap {
    /// One tempo and 4/4 from the start.
    pub fn constant(sample_rate: f64, bpm: f64) -> TempoMap {
        TempoMap::new(sample_rate, &[TempoChange { beat: 0.0, bpm }], &[SigChange { bar: 0, num: 4, den: 4 }]).expect("valid tempo")
    }

    /// Tempo changes sorted by beat, the first at beat 0; time signatures sorted by bar, the
    /// first at bar 0.
    pub fn new(sample_rate: f64, tempo: &[TempoChange], sig: &[SigChange]) -> Result<TempoMap, String> {
        if !(sample_rate > 0.0) {
            return Err("sample rate must be above 0".into());
        }
        if tempo.first().map(|t| t.beat) != Some(0.0) {
            return Err("the first tempo must start at beat 0".into());
        }
        if sig.first().map(|s| s.bar) != Some(0) {
            return Err("the first time signature must start at bar 0".into());
        }
        let mut segs: Vec<TempoSeg> = Vec::with_capacity(tempo.len());
        for t in tempo {
            if !(t.bpm >= 10.0 && t.bpm <= 999.0) {
                return Err(format!("tempo {} BPM is outside 10..999", t.bpm));
            }
            let frame = match segs.last() {
                None => 0.0,
                Some(p) => {
                    if t.beat <= p.beat {
                        return Err("tempo changes must be in order of beat".into());
                    }
                    p.frame + (t.beat - p.beat) * 60.0 / p.bpm * sample_rate
                }
            };
            segs.push(TempoSeg { beat: t.beat, frame, bpm: t.bpm });
        }
        let mut ss: Vec<SigSeg> = Vec::with_capacity(sig.len());
        for s in sig {
            if s.num == 0 || s.num > 64 || ![1, 2, 4, 8, 16, 32].contains(&s.den) {
                return Err(format!("time signature {}/{} is not valid", s.num, s.den));
            }
            let beat = match ss.last() {
                None => 0.0,
                Some(p) => {
                    if s.bar <= p.bar {
                        return Err("time signatures must be in order of bar".into());
                    }
                    p.beat + (s.bar - p.bar) as f64 * p.bar_beats()
                }
            };
            ss.push(SigSeg { bar: s.bar, beat, num: s.num, den: s.den });
        }
        Ok(TempoMap { sample_rate, tempo: segs, sig: ss })
    }

    pub fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    fn tempo_seg_at_beat(&self, beat: f64) -> &TempoSeg {
        let i = self.tempo.partition_point(|s| s.beat <= beat).max(1) - 1;
        &self.tempo[i]
    }

    fn tempo_seg_at_frame(&self, frame: f64) -> &TempoSeg {
        let i = self.tempo.partition_point(|s| s.frame <= frame).max(1) - 1;
        &self.tempo[i]
    }

    /// Frame of a beat (fractional).
    pub fn frame_of_beat(&self, beat: f64) -> f64 {
        let s = self.tempo_seg_at_beat(beat);
        s.frame + (beat - s.beat) * 60.0 / s.bpm * self.sample_rate
    }

    /// Beat at a frame. Before frame 0 the first tempo continues backwards.
    pub fn beat_of_frame(&self, frame: f64) -> f64 {
        let s = self.tempo_seg_at_frame(frame);
        s.beat + (frame - s.frame) / self.sample_rate * s.bpm / 60.0
    }

    pub fn bpm_at_frame(&self, frame: f64) -> f64 {
        self.tempo_seg_at_frame(frame).bpm
    }

    fn sig_seg_at_bar(&self, bar: i64) -> &SigSeg {
        let i = self.sig.partition_point(|s| s.bar <= bar).max(1) - 1;
        &self.sig[i]
    }

    fn sig_seg_at_beat(&self, beat: f64) -> &SigSeg {
        let i = self.sig.partition_point(|s| s.beat <= beat).max(1) - 1;
        &self.sig[i]
    }

    /// Beat where bar `bar` (0-based) starts.
    pub fn beat_of_bar(&self, bar: i64) -> f64 {
        let s = self.sig_seg_at_bar(bar);
        s.beat + (bar - s.bar) as f64 * s.bar_beats()
    }

    /// First frame of bar `bar` (0-based), rounded to a whole frame.
    pub fn frame_of_bar(&self, bar: i64) -> i64 {
        self.frame_of_beat(self.beat_of_bar(bar)).round() as i64
    }

    /// Bar (0-based) and beat position inside it at a beat.
    pub fn bar_of_beat(&self, beat: f64) -> (i64, f64) {
        let s = self.sig_seg_at_beat(beat);
        let k = ((beat - s.beat) / s.bar_beats()).floor();
        let bar = s.bar + k as i64;
        (bar, beat - (s.beat + k * s.bar_beats()))
    }

    /// Time signature at a beat.
    pub fn sig_at_beat(&self, beat: f64) -> (u32, u32) {
        let s = self.sig_seg_at_beat(beat);
        (s.num, s.den)
    }

    /// The first bar line at or after `frame`.
    pub fn bar_line_at_or_after(&self, frame: i64) -> i64 {
        let (bar, _) = self.bar_of_beat(self.beat_of_frame(frame as f64));
        let mut b = bar;
        loop {
            let f = self.frame_of_bar(b);
            if f >= frame {
                return f;
            }
            b += 1;
        }
    }

    /// The same musical position in another map: frame -> beat here -> frame there.
    pub fn remap_frame(&self, frame: i64, to: &TempoMap) -> i64 {
        to.frame_of_beat(self.beat_of_frame(frame as f64)).round() as i64
    }

    /// Fill `t` with the transport at `frame`.
    pub fn transport_at(&self, frame: i64, playing: bool, t: &mut Transport) {
        let beat = self.beat_of_frame(frame as f64);
        let (bar, in_bar) = self.bar_of_beat(beat);
        let (num, den) = self.sig_at_beat(beat);
        t.playing = playing;
        t.frame = frame;
        t.sample_rate = self.sample_rate;
        t.bpm = self.bpm_at_frame(frame as f64);
        t.beat = beat;
        t.bar = bar;
        t.bar_start_beat = beat - in_bar;
        t.sig_num = num;
        t.sig_den = den;
    }
}

impl SigSeg {
    /// Quarter-note beats in one bar.
    fn bar_beats(&self) -> f64 {
        self.num as f64 * 4.0 / self.den as f64
    }
}

/// What a device knows about time in a block, at its first frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transport {
    pub playing: bool,
    /// Timeline frame of the block's first frame at this device (delay compensation applied).
    pub frame: i64,
    pub sample_rate: f64,
    pub bpm: f64,
    /// Quarter-note beats from the song start.
    pub beat: f64,
    /// 0-based bar and the beat it starts on.
    pub bar: i64,
    pub bar_start_beat: f64,
    pub sig_num: u32,
    pub sig_den: u32,
    /// Loop range in frames when looping.
    pub loop_range: Option<(i64, i64)>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_tempo_bars_and_frames() {
        let m = TempoMap::constant(48000.0, 120.0);
        assert_eq!(m.frame_of_bar(1), 96000);
        assert_eq!(m.bar_line_at_or_after(1), 96000);
        assert_eq!(m.bar_line_at_or_after(96000), 96000);
        assert!((m.beat_of_frame(24000.0) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn tempo_change_and_signature_change() {
        let m = TempoMap::new(
            48000.0,
            &[TempoChange { beat: 0.0, bpm: 120.0 }, TempoChange { beat: 8.0, bpm: 60.0 }],
            &[SigChange { bar: 0, num: 4, den: 4 }, SigChange { bar: 2, num: 3, den: 4 }],
        )
        .unwrap();
        // 8 beats at 120 = 4 s; then 1 beat = 1 s
        assert_eq!(m.frame_of_beat(8.0), 192000.0);
        assert_eq!(m.frame_of_beat(9.0), 240000.0);
        assert!((m.beat_of_frame(240000.0) - 9.0).abs() < 1e-9);
        // bars 0, 1 are 4/4 (beats 0, 4); bar 2 starts at beat 8 and is 3 beats long
        assert_eq!(m.beat_of_bar(3), 11.0);
        assert_eq!(m.bar_of_beat(12.5), (3, 1.5));
        assert_eq!(m.sig_at_beat(12.5), (3, 4));
        let mut t = Transport::default();
        m.transport_at(240000, true, &mut t);
        assert_eq!((t.bar, t.bpm, t.sig_num), (2, 60.0, 3));
    }

    #[test]
    fn remap_keeps_the_musical_position() {
        let a = TempoMap::constant(48000.0, 120.0);
        let b = TempoMap::constant(48000.0, 60.0);
        assert_eq!(a.remap_frame(96000, &b), 192000);
    }

    #[test]
    fn bad_maps_are_refused() {
        assert!(TempoMap::new(48000.0, &[TempoChange { beat: 1.0, bpm: 120.0 }], &[SigChange { bar: 0, num: 4, den: 4 }]).is_err());
        assert!(TempoMap::new(48000.0, &[TempoChange { beat: 0.0, bpm: 120.0 }], &[SigChange { bar: 0, num: 4, den: 3 }]).is_err());
    }
}
