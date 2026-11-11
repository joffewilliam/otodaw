//! Clips on a track: audio clips (part of a sample at a place) and note clips (notes sent to the
//! track's instrument). Positions are timeline frames; the graph builder converts bars and beats
//! with the tempo map. Stretch and pitch are done before a clip enters a graph (`stretch.rs`), so
//! reading a clip here is a plain copy with gain and fades: the same numbers in playback and in
//! an offline render.

use crate::device::{Event, Expression};
use std::sync::Arc;

/// Stereo sample data at the engine's rate, planar. Mono sources are copied to both sides.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioData {
    l: Vec<f32>,
    r: Vec<f32>,
}

impl AudioData {
    pub fn stereo(l: Vec<f32>, r: Vec<f32>) -> AudioData {
        assert_eq!(l.len(), r.len(), "both sides must be the same length");
        AudioData { l, r }
    }
    pub fn mono(x: Vec<f32>) -> AudioData {
        AudioData { r: x.clone(), l: x }
    }
    pub fn silence(n: usize) -> AudioData {
        AudioData { l: vec![0.0; n], r: vec![0.0; n] }
    }
    pub fn frames(&self) -> usize {
        self.l.len()
    }
    pub fn left(&self) -> &[f32] {
        &self.l
    }
    pub fn right(&self) -> &[f32] {
        &self.r
    }

    /// Read a WAV file (16/24/32-bit PCM or 32-bit float, mono or stereo; more channels keep the
    /// first two). Off the audio thread. The rate must match the engine's: see `resample_to`.
    pub fn read_wav(path: &std::path::Path) -> Result<(AudioData, u32), String> {
        let mut r = hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let spec = r.spec();
        let ch = spec.channels as usize;
        let samples: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>(),
            hound::SampleFormat::Int => {
                let scale = 1.0 / (1u64 << (spec.bits_per_sample - 1)) as f32;
                r.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()
            }
        }
        .map_err(|e| format!("{}: {e}", path.display()))?;
        let n = samples.len() / ch;
        let l: Vec<f32> = (0..n).map(|i| samples[i * ch]).collect();
        let d = if ch == 1 { AudioData::mono(l) } else { AudioData::stereo(l, (0..n).map(|i| samples[i * ch + 1]).collect()) };
        Ok((d, spec.sample_rate))
    }

    /// Convert to another rate (Kaiser-windowed sinc, offline). Same rate: a copy.
    ///
    /// The window is Kaiser with beta 12 over 64 zero crossings each side: over 100 dB down
    /// from the lower Nyquist, flat to 0.88 of it (21 kHz at 48 kHz). The Hann window over 32
    /// crossings it had before left images and aliases at -44 dB.
    pub fn resample_to(&self, from: u32, to: u32) -> AudioData {
        if from == to {
            return self.clone();
        }
        const BETA: f64 = 12.0;
        const CROSSINGS: f64 = 64.0;
        // the window at TABLE + 1 points from its middle (0) to its edge (1); between them a
        // straight line is within 1e-7 of it
        const TABLE: usize = 4096;
        let i0b = crate::limiter::bessel_i0(BETA);
        let window: Vec<f64> = (0..=TABLE + 1)
            .map(|i| {
                let u = (i as f64 / TABLE as f64).min(1.0);
                crate::limiter::bessel_i0(BETA * (1.0 - u * u).sqrt()) / i0b
            })
            .collect();
        let ratio = to as f64 / from as f64;
        let n_out = (self.frames() as f64 * ratio).round() as usize;
        // of the input Nyquist: the stop band starts 6% over the cutoff, at the lower Nyquist
        let cutoff = ratio.min(1.0) * 0.94;
        let half = (CROSSINGS / cutoff).ceil() as isize;
        let run = |x: &[f32]| -> Vec<f32> {
            (0..n_out)
                .map(|j| {
                    let t = j as f64 / ratio;
                    let c = t.floor() as isize;
                    let mut acc = 0.0f64;
                    for k in c - half + 1..=c + half {
                        if k < 0 || k as usize >= x.len() {
                            continue;
                        }
                        let d = t - k as f64;
                        let y = d * cutoff;
                        let sinc = if y.abs() < 1e-12 { 1.0 } else { (std::f64::consts::PI * y).sin() / (std::f64::consts::PI * y) };
                        let u = (d / half as f64).abs();
                        let w = if u >= 1.0 {
                            0.0
                        } else {
                            let p = u * TABLE as f64;
                            let i = p as usize;
                            window[i] + (window[i + 1] - window[i]) * (p - i as f64)
                        };
                        acc += x[k as usize] as f64 * cutoff * sinc * w;
                    }
                    acc as f32
                })
                .collect()
        };
        AudioData::stereo(run(&self.l), run(&self.r))
    }

    pub fn reversed(&self) -> AudioData {
        let mut l = self.l.clone();
        let mut r = self.r.clone();
        l.reverse();
        r.reverse();
        AudioData { l, r }
    }
}

/// Part of a sample placed on the timeline.
#[derive(Clone, Debug)]
pub struct AudioClip {
    /// Timeline frame where the clip starts.
    pub start: i64,
    /// Frames the clip plays.
    pub length: u64,
    pub data: Arc<AudioData>,
    /// Frame in `data` the clip starts from.
    pub offset: u64,
    /// Some((a, b)): play data[a..b] over and over once the read point reaches b.
    pub looped: Option<(u64, u64)>,
    /// Linear gain.
    pub gain: f32,
    pub fade_in: u64,
    pub fade_out: u64,
    /// Fade along a quarter sine (equal power) instead of a straight line: a fade out and a
    /// fade in over the same frames then add to the same power (a crossfade).
    pub equal_power: bool,
    /// Read the sample backwards (offset counts from the end).
    pub reverse: bool,
    /// Balance, -1 (left) to 1 (right): the far side keeps its level, the near side drops to
    /// 1 - |pan|, as a track's pan does. 0 leaves the sample as it is.
    pub pan: f32,
}

impl PartialEq for AudioClip {
    fn eq(&self, o: &AudioClip) -> bool {
        self.start == o.start
            && self.length == o.length
            && Arc::ptr_eq(&self.data, &o.data)
            && self.offset == o.offset
            && self.looped == o.looped
            && self.gain == o.gain
            && self.fade_in == o.fade_in
            && self.fade_out == o.fade_out
            && self.equal_power == o.equal_power
            && self.reverse == o.reverse
            && self.pan == o.pan
    }
}

impl AudioClip {
    pub fn new(start: i64, data: Arc<AudioData>) -> AudioClip {
        let length = data.frames() as u64;
        AudioClip { start, length, data, offset: 0, looped: None, gain: 1.0, fade_in: 0, fade_out: 0, equal_power: false, reverse: false, pan: 0.0 }
    }

    pub fn end(&self) -> i64 {
        self.start + self.length as i64
    }

    pub(crate) fn check(&self) -> Result<(), String> {
        let m = self.data.frames() as u64;
        if let Some((a, b)) = self.looped {
            if !(a < b && b <= m) {
                return Err(format!("clip at frame {}: loop {a}..{b} is outside the sample (0..{m})", self.start));
            }
            if self.offset >= b {
                return Err(format!("clip at frame {}: offset {} is past the loop end {b}", self.start, self.offset));
            }
        }
        if !self.gain.is_finite() {
            return Err(format!("clip at frame {}: gain is not a number", self.start));
        }
        Ok(())
    }

    /// Source frame for clip frame k, or None past the sample end.
    #[inline]
    fn src_index(&self, k: u64) -> Option<usize> {
        let mut p = self.offset + k;
        if let Some((a, b)) = self.looped {
            if p >= b {
                p = a + (p - b) % (b - a);
            }
        }
        let m = self.data.frames() as u64;
        if p >= m {
            return None;
        }
        Some(if self.reverse { (m - 1 - p) as usize } else { p as usize })
    }

    /// The fade in's gain at clip frame k. A straight fade starts at 0. An equal-power fade is a
    /// quarter sine measured from the middle of each frame, so a fade out and a fade in over the
    /// same frames are `cos` and `sin` of the same angle: their power adds to 1.
    #[inline]
    fn fade_in_gain(&self, k: u64, fade_in: u64) -> f32 {
        if self.equal_power {
            ((k as f32 + 0.5) / fade_in as f32 * std::f32::consts::FRAC_PI_2).sin()
        } else {
            k as f32 / fade_in as f32
        }
    }

    /// The fade out's gain with `left` frames left, this one included.
    #[inline]
    fn fade_out_gain(&self, left: u64, fade_out: u64) -> f32 {
        if self.equal_power {
            ((left as f32 - 0.5) / fade_out as f32 * std::f32::consts::FRAC_PI_2).sin()
        } else {
            (left - 1) as f32 / fade_out as f32
        }
    }

    /// The step at a loop's seam, from the loop's last frame to its first: (left, right).
    #[inline]
    fn seam_step(&self, a: u64, b: u64) -> (f32, f32) {
        let m = self.data.frames() as u64;
        let at = |p: u64| if self.reverse { (m - 1 - p) as usize } else { p as usize };
        let (first, last) = (at(a), at(b - 1));
        (self.data.left()[first] - self.data.left()[last], self.data.right()[first] - self.data.right()[last])
    }

    /// Add this clip's frames [t0, t0 + out.len()) of the timeline into out, times `w(i)`.
    /// `e`: the fades and the loop seam the clip plays with (`Clips` works them out).
    pub(crate) fn add_into(&self, t0: i64, l: &mut [f32], r: &mut [f32], weight: &impl Fn(usize) -> f32, e: &Edges) {
        let n = l.len() as i64;
        let lo = self.start.max(t0);
        let hi = self.end().min(t0 + n);
        if hi <= lo {
            return;
        }
        let (dl, dr) = (self.data.left(), self.data.right());
        let (bl, br) = (1.0 - self.pan.max(0.0), 1.0 + self.pan.min(0.0));
        // a loop that doesn't close on itself: the step at its seam (worked out once a call)
        let seam = match self.looped {
            Some((a, b)) if e.seam > 0 => Some((a, b, self.seam_step(a, b))),
            _ => None,
        };
        for t in lo..hi {
            let k = (t - self.start) as u64;
            // past the end of a sample that does not loop, nothing more plays
            let Some(s) = self.src_index(k) else { break };
            let (mut xl, mut xr) = (dl[s], dr[s]);
            if let Some((a, b, (sl, sr))) = seam {
                let p = self.offset + k;
                if p >= b {
                    let j = (p - b) % (b - a);
                    if j < e.seam {
                        // right after the wrap: the step is taken out, then let back in along
                        // half a cosine, so the sound goes on from the loop's last frame
                        let left = 0.5 + 0.5 * (std::f32::consts::PI * j as f32 / e.seam as f32).cos();
                        xl -= sl * left;
                        xr -= sr * left;
                    }
                }
            }
            let mut g = self.gain;
            if k < e.fade_in {
                g *= self.fade_in_gain(k, e.fade_in);
            }
            let left = self.length - k; // frames left including this one
            if left <= e.fade_out {
                g *= self.fade_out_gain(left, e.fade_out);
            }
            let i = (t - t0) as usize;
            g *= weight(i);
            l[i] += xl * g * bl;
            r[i] += xr * g * br;
        }
    }
}

/// What a clip plays with at its edges, in frames: its fades (the clip's own, or the shortest
/// fade where the clip has less) and the length of the smoothing after a loop's seam.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Edges {
    pub fade_in: u64,
    pub fade_out: u64,
    pub seam: u64,
}

/// The shortest fade where a clip cuts into its sample, in seconds: a clip with no fade (or a
/// shorter one) gets this at a start that is not the sample's own start and at an end that is not
/// the sample's own end, so a sound cut in the middle starts and ends without a step. A clip that
/// plays its sample from the first frame keeps the sample's attack, and one that plays it to the
/// last frame keeps its end.
pub const MIN_FADE_S: f64 = 0.0005;
/// After a looped clip's seam, the step from the loop's last frame to its first is let in over
/// this long.
pub const LOOP_SEAM_S: f64 = 0.005;

/// One note inside a note clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    /// Frames from the clip start.
    pub start: u64,
    pub length: u64,
    pub key: u8,
    /// 0..1
    pub velocity: f32,
    /// 0..1, sent with the note off. 0 is the default.
    pub release: f32,
    pub channel: u8,
}

/// What a control point in a note clip sets. Values use the ranges of the matching `Event`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ControlKind {
    PitchBend { channel: u8, value: f32 },
    /// Pitch bend in semitones, for the built-in instruments (see `Event::ClipBend`).
    ClipBend { channel: u8, semis: f32 },
    Cc { channel: u8, cc: u8, value: f32 },
    ChannelPressure { channel: u8, value: f32 },
    /// `note` is an index into the clip's `notes` (sorted, as `NoteClip::new` leaves them). The
    /// point is sent only while that note sounds.
    PolyPressure { note: u32, value: f32 },
    NoteExpression { note: u32, kind: Expression, value: f32 },
}

/// A controller value at a frame of a note clip: a step to the new value. The instrument smooths
/// the steps; a curve is written out as points (the piano roll's lanes do that).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Control {
    /// Frames from the clip start.
    pub at: u64,
    pub kind: ControlKind,
}

/// Notes placed on the timeline, with controller points (pitch bend, CC, pressure, note
/// expressions). Notes and points are cut at the clip end. A pattern that repeats is written out
/// in full by the builder.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteClip {
    pub start: i64,
    pub length: u64,
    /// Sorted by start.
    pub notes: Vec<Note>,
    /// Sorted by frame (stable, so points at one frame keep their order).
    pub controls: Vec<Control>,
}

impl NoteClip {
    pub fn new(start: i64, length: u64, mut notes: Vec<Note>) -> NoteClip {
        notes.sort_by(|a, b| a.start.cmp(&b.start).then(a.key.cmp(&b.key)));
        NoteClip { start, length, notes, controls: Vec::new() }
    }
    /// Add controller points. Per-note points name notes by their index in `self.notes`.
    pub fn with_controls(mut self, mut controls: Vec<Control>) -> NoteClip {
        controls.sort_by_key(|c| c.at);
        self.controls = controls;
        self
    }
    pub fn end(&self) -> i64 {
        self.start + self.length as i64
    }
    pub(crate) fn check(&self) -> Result<(), String> {
        for n in &self.notes {
            if n.key > 127 || !(0.0..=1.0).contains(&n.velocity) || n.length == 0 {
                return Err(format!("note clip at frame {}: note key {} velocity {} length {} is not valid", self.start, n.key, n.velocity, n.length));
            }
        }
        for c in &self.controls {
            let bad = match c.kind {
                ControlKind::PitchBend { channel, value } => channel > 15 || !(-1.0..=1.0).contains(&value),
                ControlKind::ClipBend { channel, semis } => channel > 15 || !(-crate::device::CLIP_BEND_MAX..=crate::device::CLIP_BEND_MAX).contains(&semis),
                ControlKind::Cc { channel, cc, value } => channel > 15 || cc > 127 || !(0.0..=1.0).contains(&value),
                ControlKind::ChannelPressure { channel, value } => channel > 15 || !(0.0..=1.0).contains(&value),
                ControlKind::PolyPressure { note, value } => note as usize >= self.notes.len() || !(0.0..=1.0).contains(&value),
                ControlKind::NoteExpression { note, kind, value } => {
                    let (lo, hi) = kind.range();
                    note as usize >= self.notes.len() || !(lo..=hi).contains(&value)
                }
            };
            if bad {
                return Err(format!("note clip at frame {}: control point at {} ({:?}) is not valid", self.start, c.at, c.kind));
            }
        }
        if !self.controls.windows(2).all(|w| w[0].at <= w[1].at) {
            return Err(format!("note clip at frame {}: control points are not sorted", self.start));
        }
        Ok(())
    }
    /// The event for control point `c`, at block offset `offset`; None for a per-note point whose
    /// note isn't sounding at timeline frame `t`.
    fn control_event(&self, clip: usize, c: &Control, offset: u32, t: i64) -> Option<Event> {
        let note = |j: u32| -> Option<(u8, u8, u32)> {
            let j = j as usize;
            let (on, off) = self.span(j);
            (on <= t && t < off).then(|| (self.notes[j].key, self.notes[j].channel, Clips::note_id(clip, j)))
        };
        Some(match c.kind {
            ControlKind::PitchBend { channel, value } => Event::PitchBend { offset, channel, value },
            ControlKind::ClipBend { channel, semis } => Event::ClipBend { offset, channel, semis },
            ControlKind::Cc { channel, cc, value } => Event::Cc { offset, channel, cc, value },
            ControlKind::ChannelPressure { channel, value } => Event::ChannelPressure { offset, channel, value },
            ControlKind::PolyPressure { note: j, value } => {
                let (key, channel, id) = note(j)?;
                Event::PolyPressure { offset, key, channel, id, value }
            }
            ControlKind::NoteExpression { note: j, kind, value } => {
                let (key, channel, id) = note(j)?;
                Event::NoteExpression { offset, key, channel, id, kind, value }
            }
        })
    }
    /// Timeline span of note j, cut at the clip end: [on, off).
    #[inline]
    fn span(&self, j: usize) -> (i64, i64) {
        let n = &self.notes[j];
        let on = self.start + n.start as i64;
        let off = (on + n.length as i64).min(self.end());
        (on, off)
    }
}

/// All the clips of one track, shared between graphs while unchanged.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClipSet {
    pub audio: Vec<AudioClip>,
    pub notes: Vec<NoteClip>,
}

/// A sounding note, for note offs on a jump.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sounding {
    pub key: u8,
    pub channel: u8,
    pub id: u32,
    pub release: f32,
    /// Timeline frame of its off.
    pub off: i64,
}

/// Clips sorted for fast lookup, built off the audio thread.
#[derive(Debug, Default)]
pub(crate) struct Clips {
    pub set: ClipSet,
    /// Audio clips sorted by start, and the longest length (clips that start before
    /// t - longest have ended).
    audio_longest: u64,
    notes_longest: u64,
    /// Channels that have channel control points (bit per channel), reset on a jump.
    pub ctl_channels: u16,
    /// Per audio clip (as sorted in `set`): its fades and loop seam.
    edges: Vec<Edges>,
}

impl Clips {
    /// The clips at `sample_rate`: an audio clip gets at least `MIN_FADE_S` of fade where it cuts
    /// into its sample, and `LOOP_SEAM_S` of smoothing at a loop's seam.
    pub fn new(set: ClipSet, sample_rate: f64) -> Result<Clips, String> {
        Clips::with_edges(set, (MIN_FADE_S * sample_rate).round() as u64, (LOOP_SEAM_S * sample_rate).round() as u64)
    }

    /// `new`, with the shortest fade and the seam smoothing in frames (0: none).
    pub fn with_edges(mut set: ClipSet, min_fade: u64, seam: u64) -> Result<Clips, String> {
        for c in &set.audio {
            c.check()?;
        }
        for c in &set.notes {
            c.check()?;
        }
        set.audio.sort_by_key(|c| c.start);
        set.notes.sort_by_key(|c| c.start);
        if set.notes.len() > 4096 || set.notes.iter().any(|c| c.notes.len() > (1 << 20)) {
            return Err("too many note clips or notes on one track".into());
        }
        let audio_longest = set.audio.iter().map(|c| c.length).max().unwrap_or(0);
        let notes_longest = set.notes.iter().map(|c| c.length).max().unwrap_or(0);
        let mut ctl_channels = 0u16;
        for c in set.notes.iter().flat_map(|c| &c.controls) {
            match c.kind {
                ControlKind::PitchBend { channel, .. } | ControlKind::ClipBend { channel, .. } | ControlKind::Cc { channel, .. } | ControlKind::ChannelPressure { channel, .. } => ctl_channels |= 1 << channel,
                _ => {}
            }
        }
        // Two clips cut from one sound that meet (a split clip) play through the cut as before:
        // no fade there. Every other edge that cuts into the sample gets the shortest fade, at
        // most half the clip.
        let joins = |a: &AudioClip, b: &AudioClip| {
            a.end() == b.start
                && Arc::ptr_eq(&a.data, &b.data)
                && a.looped.is_none()
                && b.looped.is_none()
                && a.offset + a.length == b.offset
                && a.gain == b.gain
                && a.pan == b.pan
                && a.reverse == b.reverse
        };
        let mut ends: std::collections::HashMap<i64, Vec<usize>> = std::collections::HashMap::new();
        for (i, c) in set.audio.iter().enumerate() {
            ends.entry(c.end()).or_default().push(i);
        }
        let mut edges: Vec<Edges> = set
            .audio
            .iter()
            .map(|c| {
                let short = min_fade.min(c.length / 2);
                let seam = c.looped.map(|(a, b)| seam.min((b - a) / 2)).unwrap_or(0);
                // the sample's own first and last frame are not cuts
                let cut_in = c.offset > 0;
                let cut_out = c.looped.is_some() || c.offset + c.length < c.data.frames() as u64;
                Edges { fade_in: if cut_in { c.fade_in.max(short) } else { c.fade_in }, fade_out: if cut_out { c.fade_out.max(short) } else { c.fade_out }, seam }
            })
            .collect();
        for (i, c) in set.audio.iter().enumerate() {
            let Some(before) = ends.get(&c.start) else { continue };
            for &j in before {
                if j != i && joins(&set.audio[j], c) {
                    edges[i].fade_in = c.fade_in;
                    edges[j].fade_out = set.audio[j].fade_out;
                }
            }
        }
        Ok(Clips { set, audio_longest, notes_longest, ctl_channels, edges })
    }

    pub fn has_notes(&self) -> bool {
        !self.set.notes.is_empty()
    }

    /// Add the audio clips' timeline frames [t0, t0 + n) into l, r, times weight(i).
    pub fn add_audio(&self, t0: i64, l: &mut [f32], r: &mut [f32], weight: &impl Fn(usize) -> f32) {
        self.add_audio_begun(t0, l, r, weight, i64::MAX);
    }

    /// `add_audio`, where `weight` is only for the clips that start before frame `before`; the
    /// others play as they are. For a play from stopped: the clips already under way at the start
    /// frame fade in, a clip that starts there or later keeps its own start.
    pub fn add_audio_begun(&self, t0: i64, l: &mut [f32], r: &mut [f32], weight: &impl Fn(usize) -> f32, before: i64) {
        let a = &self.set.audio;
        let n = l.len() as i64;
        let first = a.partition_point(|c| c.start + self.audio_longest as i64 <= t0);
        let last = a.partition_point(|c| c.start < t0 + n);
        for (c, e) in a[first..last].iter().zip(&self.edges[first..last]) {
            if c.start < before {
                c.add_into(t0, l, r, weight, e);
            } else {
                c.add_into(t0, l, r, &|_| 1.0, e);
            }
        }
    }

    fn note_id(clip: usize, j: usize) -> u32 {
        ((clip as u32) << 20) | j as u32
    }

    /// Note events for timeline frames [t0, t0 + n): ons and offs inside the range. `push`
    /// gets each event; `sounding` keeps the notes that are on.
    #[cfg(test)]
    pub fn note_events(&self, t0: i64, n: usize, sounding: &mut Vec<Sounding>, push: &mut impl FnMut(Event)) {
        self.note_events_from(t0, n, t0, sounding, push);
    }

    /// `note_events`, with the ons and control points taken from timeline frame `from` instead of
    /// `t0`, for a timeline that moved (a latency changed in the graph): `from` is where the
    /// notes were sent up to. Later than `t0`: what lies before it was sent already. Earlier: what
    /// was skipped is sent at offset 0, but for notes over by `t0`. `from` must be before
    /// `t0 + n`.
    pub fn note_events_from(&self, t0: i64, n: usize, from: i64, sounding: &mut Vec<Sounding>, push: &mut impl FnMut(Event)) {
        let t1 = t0 + n as i64;
        // offs of sounding notes first (they were started earlier)
        let mut k = 0;
        while k < sounding.len() {
            let s = sounding[k];
            if s.off < t1 {
                let off = (s.off - t0).max(0) as u32;
                push(Event::NoteOff { offset: off, key: s.key, channel: s.channel, id: s.id, velocity: s.release });
                sounding.swap_remove(k);
            } else {
                k += 1;
            }
        }
        let cs = &self.set.notes;
        let first = cs.partition_point(|c| c.start + self.notes_longest as i64 <= from);
        let last = cs.partition_point(|c| c.start < t1);
        for ci in first..last {
            let c = &cs[ci];
            // notes that start in [from, t1)
            let lo = (from - c.start).max(0) as u64;
            let j0 = c.notes.partition_point(|x| x.start < lo);
            for j in j0..c.notes.len() {
                let (on, off) = c.span(j);
                if on >= t1 {
                    break;
                }
                if on >= c.end() || off <= on || off <= t0 {
                    continue;
                }
                let nt = &c.notes[j];
                let id = Clips::note_id(ci, j);
                push(Event::NoteOn { offset: (on - t0).max(0) as u32, key: nt.key, velocity: nt.velocity, channel: nt.channel, id });
                if off < t1 {
                    push(Event::NoteOff { offset: (off - t0) as u32, key: nt.key, channel: nt.channel, id, velocity: nt.release });
                } else if sounding.len() < sounding.capacity() {
                    sounding.push(Sounding { key: nt.key, channel: nt.channel, id, release: nt.release, off });
                }
            }
            // control points in [from, t1), inside the clip
            let lo = (from - c.start).max(0) as u64;
            let hi = ((t1.min(c.end())) - c.start).max(0) as u64;
            let k0 = c.controls.partition_point(|x| x.at < lo);
            for p in &c.controls[k0..] {
                if p.at >= hi {
                    break;
                }
                let t = c.start + p.at as i64;
                if let Some(e) = c.control_event(ci, p, (t - t0).max(0) as u32, t) {
                    push(e);
                }
            }
        }
    }

    /// After a jump to frame t: put every channel that has control points back to rest (pitch
    /// bend centre, mod wheel, sustain and pressure off), then send the last value of each
    /// controller before t in the clips that hold t, and the last expressions of the notes that
    /// `chase` restarted. Offset 0. Call after `chase`.
    pub fn chase_controls(&self, t: i64, push: &mut impl FnMut(Event)) {
        for ch in 0..16u8 {
            if self.ctl_channels & (1 << ch) != 0 {
                push(Event::PitchBend { offset: 0, channel: ch, value: 0.0 });
                push(Event::ClipBend { offset: 0, channel: ch, semis: 0.0 });
                push(Event::ChannelPressure { offset: 0, channel: ch, value: 0.0 });
                push(Event::Cc { offset: 0, channel: ch, cc: crate::device::cc::MOD_WHEEL, value: 0.0 });
                push(Event::Cc { offset: 0, channel: ch, cc: crate::device::cc::SUSTAIN, value: 0.0 });
            }
        }
        let cs = &self.set.notes;
        let first = cs.partition_point(|c| c.start + self.notes_longest as i64 <= t);
        let last = cs.partition_point(|c| c.start < t);
        for ci in first..last {
            let c = &cs[ci];
            if c.end() <= t || c.controls.is_empty() {
                continue;
            }
            // newest first; each controller once
            let mut seen = [0u64; 33];
            let mut notes_seen = [(u32::MAX, 0u8); 256];
            let mut n_seen = 0usize;
            let k1 = c.controls.partition_point(|x| (x.at as i64) < t - c.start);
            for p in c.controls[..k1].iter().rev() {
                let key = match p.kind {
                    ControlKind::PitchBend { channel, .. } => Some(channel as usize),
                    ControlKind::ChannelPressure { channel, .. } => Some(16 + channel as usize),
                    ControlKind::ClipBend { channel, .. } => Some(2080 + channel as usize),
                    ControlKind::Cc { channel, cc, .. } => Some(32 + channel as usize * 128 + cc as usize),
                    _ => None,
                };
                match key {
                    Some(k) => {
                        if seen[k / 64] & (1 << (k % 64)) != 0 {
                            continue;
                        }
                        seen[k / 64] |= 1 << (k % 64);
                    }
                    None => {
                        let (note, kind) = match p.kind {
                            ControlKind::PolyPressure { note, .. } => (note, 0u8),
                            ControlKind::NoteExpression { note, kind, .. } => (note, 1 + kind.index() as u8),
                            _ => unreachable!(),
                        };
                        // only for a note that chase restarted, from a point inside the note
                        let (on, off) = c.span(note as usize);
                        if !(on < t && t < off && on <= c.start + p.at as i64) || notes_seen[..n_seen].contains(&(note, kind)) {
                            continue;
                        }
                        if n_seen == notes_seen.len() {
                            continue;
                        }
                        notes_seen[n_seen] = (note, kind);
                        n_seen += 1;
                    }
                }
                // a per-note point goes out only when its note sounds at t
                if let Some(e) = c.control_event(ci, p, 0, t) {
                    push(e);
                }
            }
        }
    }

    /// Notes that are on at timeline frame t (started before it, end after it): note ons at offset
    /// 0 after a jump, so held notes sound.
    pub fn chase(&self, t: i64, sounding: &mut Vec<Sounding>, push: &mut impl FnMut(Event)) {
        let cs = &self.set.notes;
        let first = cs.partition_point(|c| c.start + self.notes_longest as i64 <= t);
        let last = cs.partition_point(|c| c.start < t);
        for ci in first..last {
            let c = &cs[ci];
            if c.end() <= t {
                continue;
            }
            let lim = (t - c.start) as u64; // notes starting before t
            for j in 0..c.notes.partition_point(|x| x.start < lim) {
                let (on, off) = c.span(j);
                if on < t && off > t {
                    let nt = &c.notes[j];
                    let id = Clips::note_id(ci, j);
                    if sounding.len() < sounding.capacity() {
                        push(Event::NoteOn { offset: 0, key: nt.key, velocity: nt.velocity, channel: nt.channel, id });
                        sounding.push(Sounding { key: nt.key, channel: nt.channel, id, release: nt.release, off });
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(n: usize) -> Arc<AudioData> {
        Arc::new(AudioData::stereo((0..n).map(|i| i as f32).collect(), (0..n).map(|i| -(i as f32)).collect()))
    }

    fn render(c: &Clips, t0: i64, n: usize) -> Vec<f32> {
        let mut l = vec![0f32; n];
        let mut r = vec![0f32; n];
        c.add_audio(t0, &mut l, &mut r, &|_| 1.0);
        l
    }

    #[test]
    fn clip_starts_on_its_frame_with_offset_and_length() {
        let mut c = AudioClip::new(5, ramp(100));
        c.offset = 10;
        c.length = 4;
        let cs = Clips::with_edges(ClipSet { audio: vec![c], notes: vec![] }, 0, 0).unwrap();
        let y = render(&cs, 0, 12);
        assert_eq!(y, vec![0., 0., 0., 0., 0., 10., 11., 12., 13., 0., 0., 0.]);
    }

    #[test]
    fn loop_reverse_and_fades() {
        let mut c = AudioClip::new(0, ramp(10));
        c.looped = Some((2, 5));
        c.length = 9;
        let cs = Clips::with_edges(ClipSet { audio: vec![c.clone()], notes: vec![] }, 0, 0).unwrap();
        assert_eq!(render(&cs, 0, 10), vec![0., 1., 2., 3., 4., 2., 3., 4., 2., 0.]);
        let mut r = AudioClip::new(0, ramp(4));
        r.reverse = true;
        let cs = Clips::with_edges(ClipSet { audio: vec![r], notes: vec![] }, 0, 0).unwrap();
        assert_eq!(render(&cs, 0, 5), vec![3., 2., 1., 0., 0.]);
        let mut f = AudioClip::new(0, Arc::new(AudioData::mono(vec![1.0; 8])));
        f.fade_in = 4;
        f.fade_out = 2;
        let cs = Clips::with_edges(ClipSet { audio: vec![f], notes: vec![] }, 0, 0).unwrap();
        assert_eq!(render(&cs, 0, 8), vec![0., 0.25, 0.5, 0.75, 1., 1., 0.5, 0.]);
    }

    #[test]
    fn equal_power_crossfade_keeps_the_power() {
        // two clips of 1.0 overlapping over frames 8..24: the out fade of the first and the in
        // fade of the second, a quarter sine each; the power (sum of squares) is 1 across it
        let one = |start: i64, n: usize| {
            let mut c = AudioClip::new(start, Arc::new(AudioData::mono(vec![1.0; n])));
            c.equal_power = true;
            c
        };
        let mut a = one(0, 24);
        a.fade_out = 16;
        let mut b = one(8, 24);
        b.fade_in = 16;
        let cs = Clips::with_edges(ClipSet { audio: vec![a.clone()], notes: vec![] }, 0, 0).unwrap();
        let out = render(&cs, 0, 24);
        let cs = Clips::with_edges(ClipSet { audio: vec![b.clone()], notes: vec![] }, 0, 0).unwrap();
        let inn = render(&cs, 0, 24);
        for t in 8..24 {
            let p = out[t] * out[t] + inn[t] * inn[t];
            assert!((p - 1.0).abs() < 1e-5, "frame {t}: power {p}");
        }
        assert_eq!(out[7], 1.0);
        assert!(out[23] > 0.0 && out[23] < 0.1 && inn[8] > 0.0 && inn[8] < 0.1);
        // a straight fade over the same frames dips: its power is 0.5 at the middle
        a.equal_power = false;
        b.equal_power = false;
        let cs = Clips::with_edges(ClipSet { audio: vec![a], notes: vec![] }, 0, 0).unwrap();
        let lin = render(&cs, 0, 24);
        assert!(lin[16] < out[16], "equal power is louder than a straight fade at the middle");
    }

    #[test]
    fn split_blocks_give_the_same_audio() {
        let mut a = AudioClip::new(3, ramp(50));
        a.fade_in = 7;
        a.fade_out = 9;
        a.gain = 0.7;
        let b = AudioClip::new(20, ramp(30));
        let cs = Clips::with_edges(ClipSet { audio: vec![a, b], notes: vec![] }, 0, 0).unwrap();
        let whole = render(&cs, 0, 64);
        let mut parts = render(&cs, 0, 13);
        parts.extend(render(&cs, 13, 40));
        parts.extend(render(&cs, 53, 11));
        assert_eq!(whole, parts);
    }

    #[test]
    fn note_events_and_chase() {
        let notes = vec![
            Note { start: 0, length: 10, key: 60, velocity: 1.0, release: 0.0, channel: 0 },
            Note { start: 5, length: 100, key: 64, velocity: 0.5, release: 0.0, channel: 0 },
        ];
        let cs = Clips::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(100, 50, notes)] }, 48000.0).unwrap();
        let mut snd = Vec::with_capacity(16);
        let mut ev = vec![];
        cs.note_events(96, 8, &mut snd, &mut |e| ev.push(e));
        assert!(matches!(ev[0], Event::NoteOn { offset: 4, key: 60, .. }));
        assert_eq!(snd.len(), 1);
        ev.clear();
        cs.note_events(104, 200, &mut snd, &mut |e| ev.push(e));
        // key 60 off at 110, key 64 on at 105 and cut at the clip end 150
        assert!(ev.iter().any(|e| matches!(e, Event::NoteOff { offset: 6, key: 60, .. })));
        assert!(ev.iter().any(|e| matches!(e, Event::NoteOn { offset: 1, key: 64, .. })));
        assert!(ev.iter().any(|e| matches!(e, Event::NoteOff { offset: 46, key: 64, .. })));
        assert!(snd.is_empty());
        ev.clear();
        cs.chase(120, &mut snd, &mut |e| ev.push(e));
        assert_eq!(ev.len(), 1);
        assert!(matches!(ev[0], Event::NoteOn { offset: 0, key: 64, .. }));
    }

    fn biggest_step(x: &[f32]) -> f32 {
        x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max)
    }

    #[test]
    fn a_clip_with_no_fades_gets_the_shortest_fade_where_it_cuts_into_the_sample() {
        // a clip of 1.0 cut out of a sound: without a fade its edges are full-scale steps
        let whole = Arc::new(AudioData::mono(vec![1.0; 1200]));
        let mut c = AudioClip::new(100, whole.clone());
        c.offset = 100;
        c.length = 1000;
        // the sample's own start and end are not cuts: the clip plays them as they are
        let all = Clips::new(ClipSet { audio: vec![AudioClip::new(100, whole.clone())], notes: vec![] }, 48000.0).unwrap();
        let y = render(&all, 0, 1400);
        assert_eq!((y[99], y[100], y[1299], y[1300]), (0.0, 1.0, 1.0, 0.0));
        let mut from_start = AudioClip::new(100, whole.clone());
        from_start.length = 1000;
        let y = render(&Clips::new(ClipSet { audio: vec![from_start], notes: vec![] }, 48000.0).unwrap(), 0, 1400);
        assert_eq!((y[100], y[1075], y[1099]), (1.0, 1.0, 0.0), "the start is the sample's, the end is a cut");
        let cs = Clips::new(ClipSet { audio: vec![c.clone()], notes: vec![] }, 48000.0).unwrap();
        let y = render(&cs, 0, 1200);
        assert_eq!(y[99], 0.0);
        assert_eq!(y[100], 0.0, "the fade starts at 0");
        assert_eq!(y[124], 1.0, "24 frames (0.5 ms) later it is in");
        assert_eq!(y[1075], 1.0);
        assert_eq!(y[1099], 0.0, "the last frame is 0");
        assert!((biggest_step(&y) - 1.0 / 24.0).abs() < 1e-6, "largest step {}", biggest_step(&y));
        // the rate sets the frames
        let cs = Clips::new(ClipSet { audio: vec![c.clone()], notes: vec![] }, 96000.0).unwrap();
        assert!((biggest_step(&render(&cs, 0, 1200)) - 1.0 / 48.0).abs() < 1e-6);
        // a clip's own longer fade is kept as it is; a shorter one is raised
        let mut f = c.clone();
        f.fade_in = 200;
        f.fade_out = 3;
        let cs = Clips::new(ClipSet { audio: vec![f], notes: vec![] }, 48000.0).unwrap();
        let y = render(&cs, 0, 1200);
        assert_eq!(y[200], 0.5);
        assert!((y[1098] - 1.0 / 24.0).abs() < 1e-6);
        // a clip shorter than two fades: half each
        let mut s = c;
        s.length = 10;
        let cs = Clips::new(ClipSet { audio: vec![s], notes: vec![] }, 48000.0).unwrap();
        let y = render(&cs, 100, 10);
        assert_eq!(y, vec![0.0, 0.2, 0.4, 0.6, 0.8, 0.8, 0.6, 0.4, 0.2, 0.0]);
    }

    #[test]
    fn a_split_clip_plays_through_the_cut() {
        // two clips cut from one sound that meet: no fade at the cut, the shortest fade outside
        let d = ramp(1200);
        let mut a = AudioClip::new(0, d.clone());
        a.offset = 100;
        a.length = 400;
        let mut b = AudioClip::new(400, d.clone());
        b.offset = 500;
        b.length = 600;
        let cs = Clips::new(ClipSet { audio: vec![a.clone(), b.clone()], notes: vec![] }, 48000.0).unwrap();
        let y = render(&cs, 0, 1000);
        for t in 24..976 {
            assert_eq!(y[t], (t + 100) as f32, "frame {t}");
        }
        assert_eq!(y[0], 0.0);
        assert!(y[999] == 0.0 && y[990] < 1090.0);
        // clips that meet but don't go on in the sound: both fade
        b.offset = 50;
        let cs = Clips::new(ClipSet { audio: vec![a, b], notes: vec![] }, 48000.0).unwrap();
        let y = render(&cs, 0, 1000);
        assert_eq!(y[399], 0.0);
        assert_eq!(y[400], 0.0);
    }

    #[test]
    fn a_loop_seam_has_no_step() {
        // a 100 Hz tone looped over 10120 frames: not a whole number of periods
        let tone: Vec<f32> = (0..48000).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / 48000.0).sin()) as f32).collect();
        let natural = biggest_step(&tone);
        let mut c = AudioClip::new(0, Arc::new(AudioData::mono(tone.clone())));
        c.length = 40_000;
        c.looped = Some((0, 10_120));
        let raw = Clips::with_edges(ClipSet { audio: vec![c.clone()], notes: vec![] }, 0, 0).unwrap();
        let plain = render(&raw, 0, 40_000);
        assert!(biggest_step(&plain[1000..39_000]) > 9.0 * natural, "the seam as it is in the sample: a step");
        let cs = Clips::new(ClipSet { audio: vec![c.clone()], notes: vec![] }, 48000.0).unwrap();
        let y = render(&cs, 0, 40_000);
        let s = biggest_step(&y[1000..39_000]);
        assert!(s < 1.3 * natural, "largest step {s}, the tone's own {natural}");
        // only the 240 frames (5 ms) after each wrap differ from the sample
        for t in 1000..39_000usize {
            let j = t % 10_120;
            if t < 10_120 || j >= 240 {
                assert_eq!(y[t], plain[t], "frame {t}");
            }
        }
        assert_eq!(y[10_120], tone[10_119], "right after the wrap: the loop's last frame");
        // split blocks give the same audio
        let mut parts = render(&cs, 0, 10_100);
        parts.extend(render(&cs, 10_100, 50));
        parts.extend(render(&cs, 10_150, 29_850));
        assert_eq!(parts, y);
        // reversed: the same, read from the other end
        c.reverse = true;
        let cs = Clips::new(ClipSet { audio: vec![c], notes: vec![] }, 48000.0).unwrap();
        let s = biggest_step(&render(&cs, 0, 40_000)[1000..39_000]);
        assert!(s < 1.3 * natural, "reversed: largest step {s}");
    }

    #[test]
    fn a_weight_can_be_for_the_clips_under_way_only() {
        let a = AudioClip::new(0, Arc::new(AudioData::mono(vec![1.0; 100])));
        let b = AudioClip::new(50, Arc::new(AudioData::mono(vec![2.0; 100])));
        let cs = Clips::with_edges(ClipSet { audio: vec![a, b], notes: vec![] }, 0, 0).unwrap();
        let mut l = vec![0f32; 20];
        let mut r = vec![0f32; 20];
        // from frame 50: the first clip is under way (weight 0.5), the second starts here (as it is)
        cs.add_audio_begun(50, &mut l, &mut r, &|_| 0.5, 50);
        assert_eq!(l, vec![2.5; 20]);
    }
}
