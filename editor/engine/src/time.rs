//! Musical time: the tempo map (tempo and time signature changes) and the transport state
//! devices see. The graph places everything in frames; the tempo map converts beats and bars to
//! frames when a graph is built, and back for the transport, the metronome and the next-bar rule.
//!
//! A beat is a quarter note. Tempo changes are steps at a beat, or ramps: linear in BPM over beats
//! from the previous change to this one. Time signature changes start at a bar.
//!
//! On a ramp from `b0` BPM with slope `k` BPM a beat, the time to `d` beats in is the exact
//! integral of 60 / (b0 + k x) over 0 .. d: 60 / k * ln(1 + k d / b0); its inverse is
//! d = b0 / k * (exp(k t / 60) - 1).

/// One tempo from `beat` on. `ramp`: the tempo ramps to `bpm` from the previous change (linear in
/// BPM over beats), instead of stepping at `beat`; the first change can't ramp.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempoChange {
    pub beat: f64,
    pub bpm: f64,
    pub ramp: bool,
}

impl TempoChange {
    /// A step to `bpm` at `beat`.
    pub fn step(beat: f64, bpm: f64) -> TempoChange {
        TempoChange { beat, bpm, ramp: false }
    }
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
    /// BPM at `beat`.
    bpm: f64,
    /// BPM change per beat to the next change (0: steady; not 0: the next change ramps).
    slope: f64,
}

impl TempoSeg {
    /// Seconds from the segment start to `d` beats in (before the segment, d < 0, the start
    /// tempo continues backwards).
    fn secs(&self, d: f64) -> f64 {
        if self.slope == 0.0 || d <= 0.0 {
            d * 60.0 / self.bpm
        } else {
            60.0 * (self.slope * d / self.bpm).ln_1p() / self.slope
        }
    }

    /// Beats from the segment start to `t` seconds in (`secs` inverted).
    fn beats(&self, t: f64) -> f64 {
        if self.slope == 0.0 || t <= 0.0 {
            t * self.bpm / 60.0
        } else {
            self.bpm * (self.slope * t / 60.0).exp_m1() / self.slope
        }
    }

    /// BPM `d` beats in.
    fn bpm_in(&self, d: f64) -> f64 {
        if d <= 0.0 {
            self.bpm
        } else {
            self.bpm + self.slope * d
        }
    }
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
        TempoMap::new(sample_rate, &[TempoChange::step(0.0, bpm)], &[SigChange { bar: 0, num: 4, den: 4 }]).expect("valid tempo")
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
        if tempo[0].ramp {
            return Err("the first tempo can't ramp".into());
        }
        let mut segs: Vec<TempoSeg> = Vec::with_capacity(tempo.len());
        for t in tempo {
            if !(t.bpm >= 10.0 && t.bpm <= 999.0) {
                return Err(format!("tempo {} BPM is outside 10..999", t.bpm));
            }
            let frame = match segs.last_mut() {
                None => 0.0,
                Some(p) => {
                    if t.beat <= p.beat {
                        return Err("tempo changes must be in order of beat".into());
                    }
                    if t.ramp {
                        p.slope = (t.bpm - p.bpm) / (t.beat - p.beat);
                    }
                    p.frame + p.secs(t.beat - p.beat) * sample_rate
                }
            };
            segs.push(TempoSeg { beat: t.beat, frame, bpm: t.bpm, slope: 0.0 });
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
        s.frame + s.secs(beat - s.beat) * self.sample_rate
    }

    /// Beat at a frame. Before frame 0 the first tempo continues backwards.
    pub fn beat_of_frame(&self, frame: f64) -> f64 {
        let s = self.tempo_seg_at_frame(frame);
        s.beat + s.beats((frame - s.frame) / self.sample_rate)
    }

    pub fn bpm_at_frame(&self, frame: f64) -> f64 {
        let s = self.tempo_seg_at_frame(frame);
        if s.slope == 0.0 {
            return s.bpm;
        }
        s.bpm_in(s.beats((frame - s.frame) / self.sample_rate))
    }

    pub fn bpm_at_beat(&self, beat: f64) -> f64 {
        let s = self.tempo_seg_at_beat(beat);
        s.bpm_in(beat - s.beat)
    }

    /// The tempo a clip starting at `beat` starts at: a step change a hair after `beat` counts
    /// (a place on a change's bar line can come out a little before it), and on a ramp the BPM
    /// at `beat` itself.
    pub fn bpm_from_beat(&self, beat: f64) -> f64 {
        let s = self.tempo_seg_at_beat(beat + 1e-9);
        s.bpm_in(beat - s.beat)
    }

    /// Whether any tempo change ramps.
    pub fn has_ramps(&self) -> bool {
        self.tempo.iter().any(|s| s.slope != 0.0)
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

    /// The tempo piece that holds `frame` and the one after it (zeros when there is none).
    fn pieces_at(&self, frame: f64) -> [TempoPiece; 2] {
        let i = self.tempo.partition_point(|s| s.frame <= frame).max(1) - 1;
        let piece = |s: &TempoSeg| TempoPiece { frame: s.frame, beat: s.beat, bpm: s.bpm, slope: s.slope };
        [piece(&self.tempo[i]), self.tempo.get(i + 1).map(piece).unwrap_or_default()]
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
        t.pieces = self.pieces_at(frame as f64);
    }
}

impl SigSeg {
    /// Quarter-note beats in one bar.
    fn bar_beats(&self) -> f64 {
        self.num as f64 * 4.0 / self.den as f64
    }
}

/// One stretch of the tempo map, as a block sees it: from `frame` (a timeline frame) at `beat`, `bpm`
/// at its start and `slope` BPM a beat on a ramp (0: steady).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TempoPiece {
    pub frame: f64,
    pub beat: f64,
    pub bpm: f64,
    pub slope: f64,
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
    /// The tempo map around the block: the stretch that holds its first frame, and the next one.
    /// `beat_at` reads it. All zeros (a hand-made transport): the block's own `bpm` is used.
    pub pieces: [TempoPiece; 2],
}

impl Transport {
    /// The song position in beats at frame `offset` of the block, as the tempo map gives it for that
    /// timeline frame (`TempoMap::beat_of_frame`), however the song is cut into blocks: it is exact
    /// across a tempo step and on a ramp as long as the block does not reach past the stretch after
    /// its own (tempo changes are a bar apart or more). Without a tempo map in the transport, the
    /// block's `beat` and `bpm` give a straight line.
    #[inline]
    pub fn beat_at(&self, offset: usize) -> f64 {
        let (a, b) = (&self.pieces[0], &self.pieces[1]);
        if !(a.bpm > 0.0) {
            return self.beat + offset as f64 * self.bpm / 60.0 / self.sample_rate;
        }
        let frame = (self.frame + offset as i64) as f64;
        let p = if b.bpm > 0.0 && frame >= b.frame { b } else { a };
        let t = (frame - p.frame) / self.sample_rate;
        let beats = if p.slope == 0.0 || t <= 0.0 { t * p.bpm / 60.0 } else { p.bpm * (p.slope * t / 60.0).exp_m1() / p.slope };
        p.beat + beats
    }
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
            &[TempoChange::step(0.0, 120.0), TempoChange::step(8.0, 60.0)],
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
        assert!(TempoMap::new(48000.0, &[TempoChange::step(1.0, 120.0)], &[SigChange { bar: 0, num: 4, den: 4 }]).is_err());
        assert!(TempoMap::new(48000.0, &[TempoChange::step(0.0, 120.0)], &[SigChange { bar: 0, num: 4, den: 3 }]).is_err());
    }

    #[test]
    fn a_ramp_is_the_exact_integral() {
        // 120 BPM to 180 over 16 beats, then steady 180
        let sr = 48000.0;
        let m = TempoMap::new(sr, &[TempoChange::step(0.0, 120.0), TempoChange { beat: 16.0, bpm: 180.0, ramp: true }], &[SigChange { bar: 0, num: 4, den: 4 }]).unwrap();
        assert!(m.has_ramps());
        // a fine sum of 60 / bpm over the beats (midpoint rule, 1e6 steps)
        let n = 1_000_000;
        let h = 16.0 / n as f64;
        let mut sum = 0.0;
        for i in 0..n {
            let x = (i as f64 + 0.5) * h;
            sum += 60.0 / (120.0 + 60.0 / 16.0 * x) * h;
        }
        let exact = m.frame_of_beat(16.0) / sr;
        assert!((exact - sum).abs() < 1e-9, "closed form {exact} vs sum {sum}");
        // closed form: 60 / k ln(b1 / b0), k = 60 / 16 BPM a beat
        assert!((exact - 16.0 * 1.5f64.ln()).abs() < 1e-12);
        // half way in beats, the tempo is half way
        assert!((m.bpm_at_beat(8.0) - 150.0).abs() < 1e-12);
        assert!((m.bpm_at_frame(m.frame_of_beat(8.0)) - 150.0).abs() < 1e-9);
        assert_eq!(m.bpm_at_beat(20.0), 180.0);
        // after the ramp: steady at 180 from its end
        assert!((m.frame_of_beat(19.0) - m.frame_of_beat(16.0) - 3.0 * 60.0 / 180.0 * sr).abs() < 1e-6);
        // each conversion inverts the other, before, in and after the ramp
        for i in -40..400 {
            let b = i as f64 * 0.0731;
            let f = m.frame_of_beat(b);
            assert!((m.beat_of_frame(f) - b).abs() < 1e-9, "beat {b}");
            let f = i as f64 * 1234.5;
            assert!((m.frame_of_beat(m.beat_of_frame(f)) - f).abs() < 1e-6, "frame {f}");
        }
    }

    #[test]
    fn a_ramp_down_and_a_first_ramp() {
        let sig = [SigChange { bar: 0, num: 4, den: 4 }];
        let m = TempoMap::new(1.0, &[TempoChange::step(0.0, 140.0), TempoChange::step(4.0, 140.0), TempoChange { beat: 12.0, bpm: 70.0, ramp: true }], &sig).unwrap();
        // 4 beats at 140, then 140 to 70 over 8 beats: 60 / k ln(70 / 140), k = -70 / 8
        let want = 4.0 * 60.0 / 140.0 + 60.0 / (-70.0 / 8.0) * 0.5f64.ln();
        assert!((m.frame_of_beat(12.0) - want).abs() < 1e-12);
        for i in 0..200 {
            let t = i as f64 * 0.05;
            assert!((m.frame_of_beat(m.beat_of_frame(t)) - t).abs() < 1e-12);
        }
        assert!(TempoMap::new(1.0, &[TempoChange { beat: 0.0, bpm: 140.0, ramp: true }], &sig).is_err());
    }
}
