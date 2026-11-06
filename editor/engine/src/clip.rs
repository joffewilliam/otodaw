//! Clips on a track: audio clips (part of a sample at a place) and note clips (notes sent to the
//! track's instrument). Positions are timeline frames; the graph builder converts bars and beats
//! with the tempo map. Stretch and pitch are done before a clip enters a graph (`stretch.rs`), so
//! reading a clip here is a plain copy with gain and fades: the same numbers in playback and in
//! an offline render.

use crate::device::Event;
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

    /// Convert to another rate (windowed sinc, offline). Same rate: a copy.
    pub fn resample_to(&self, from: u32, to: u32) -> AudioData {
        if from == to {
            return self.clone();
        }
        let ratio = to as f64 / from as f64;
        let n_out = (self.frames() as f64 * ratio).round() as usize;
        let cutoff = ratio.min(1.0) * 0.95; // of the input Nyquist
        let half = (32.0 / cutoff).ceil() as isize;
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
                        let u = d / half as f64;
                        let w = if u.abs() >= 1.0 { 0.0 } else { 0.5 + 0.5 * (std::f64::consts::PI * u).cos() };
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
    /// Read the sample backwards (offset counts from the end).
    pub reverse: bool,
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
            && self.reverse == o.reverse
    }
}

impl AudioClip {
    pub fn new(start: i64, data: Arc<AudioData>) -> AudioClip {
        let length = data.frames() as u64;
        AudioClip { start, length, data, offset: 0, looped: None, gain: 1.0, fade_in: 0, fade_out: 0, reverse: false }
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

    /// Add this clip's frames [t0, t0 + out.len()) of the timeline into out, times `w(i)`.
    pub(crate) fn add_into(&self, t0: i64, l: &mut [f32], r: &mut [f32], weight: &impl Fn(usize) -> f32) {
        let n = l.len() as i64;
        let lo = self.start.max(t0);
        let hi = self.end().min(t0 + n);
        if hi <= lo {
            return;
        }
        let (dl, dr) = (self.data.left(), self.data.right());
        for t in lo..hi {
            let k = (t - self.start) as u64;
            // past the end of a sample that does not loop, nothing more plays
            let Some(s) = self.src_index(k) else { break };
            let mut g = self.gain;
            if k < self.fade_in {
                g *= k as f32 / self.fade_in as f32;
            }
            let left = self.length - k; // frames left including this one
            if left <= self.fade_out {
                g *= (left - 1) as f32 / self.fade_out as f32;
            }
            let i = (t - t0) as usize;
            g *= weight(i);
            l[i] += dl[s] * g;
            r[i] += dr[s] * g;
        }
    }
}

/// One note inside a note clip.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Note {
    /// Frames from the clip start.
    pub start: u64,
    pub length: u64,
    pub key: u8,
    /// 0..1
    pub velocity: f32,
    pub channel: u8,
}

/// Notes placed on the timeline. Notes are cut at the clip end. A pattern that repeats is written
/// out in full by the builder.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteClip {
    pub start: i64,
    pub length: u64,
    /// Sorted by start.
    pub notes: Vec<Note>,
}

impl NoteClip {
    pub fn new(start: i64, length: u64, mut notes: Vec<Note>) -> NoteClip {
        notes.sort_by(|a, b| a.start.cmp(&b.start).then(a.key.cmp(&b.key)));
        NoteClip { start, length, notes }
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
        Ok(())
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
}

impl Clips {
    pub fn new(mut set: ClipSet) -> Result<Clips, String> {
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
        Ok(Clips { set, audio_longest, notes_longest })
    }

    pub fn has_notes(&self) -> bool {
        !self.set.notes.is_empty()
    }

    /// Add the audio clips' timeline frames [t0, t0 + n) into l, r, times weight(i).
    pub fn add_audio(&self, t0: i64, l: &mut [f32], r: &mut [f32], weight: &impl Fn(usize) -> f32) {
        let a = &self.set.audio;
        let n = l.len() as i64;
        let first = a.partition_point(|c| c.start + self.audio_longest as i64 <= t0);
        let last = a.partition_point(|c| c.start < t0 + n);
        for c in &a[first..last] {
            c.add_into(t0, l, r, weight);
        }
    }

    fn note_id(clip: usize, j: usize) -> u32 {
        ((clip as u32) << 20) | j as u32
    }

    /// Note events for timeline frames [t0, t0 + n): ons and offs inside the range. `push`
    /// gets each event; `sounding` keeps the notes that are on.
    pub fn note_events(&self, t0: i64, n: usize, sounding: &mut Vec<Sounding>, push: &mut impl FnMut(Event)) {
        let t1 = t0 + n as i64;
        // offs of sounding notes first (they were started earlier)
        let mut k = 0;
        while k < sounding.len() {
            let s = sounding[k];
            if s.off < t1 {
                let off = (s.off - t0).max(0) as u32;
                push(Event::NoteOff { offset: off, key: s.key, channel: s.channel, id: s.id });
                sounding.swap_remove(k);
            } else {
                k += 1;
            }
        }
        let cs = &self.set.notes;
        let first = cs.partition_point(|c| c.start + self.notes_longest as i64 <= t0);
        let last = cs.partition_point(|c| c.start < t1);
        for ci in first..last {
            let c = &cs[ci];
            // notes that start in [t0, t1)
            let lo = (t0 - c.start).max(0) as u64;
            let j0 = c.notes.partition_point(|x| x.start < lo);
            for j in j0..c.notes.len() {
                let (on, off) = c.span(j);
                if on >= t1 {
                    break;
                }
                if on >= c.end() || off <= on {
                    continue;
                }
                let nt = &c.notes[j];
                let id = Clips::note_id(ci, j);
                push(Event::NoteOn { offset: (on - t0) as u32, key: nt.key, velocity: nt.velocity, channel: nt.channel, id });
                if off < t1 {
                    push(Event::NoteOff { offset: (off - t0) as u32, key: nt.key, channel: nt.channel, id });
                } else if sounding.len() < sounding.capacity() {
                    sounding.push(Sounding { key: nt.key, channel: nt.channel, id, off });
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
                        sounding.push(Sounding { key: nt.key, channel: nt.channel, id, off });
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
        let cs = Clips::new(ClipSet { audio: vec![c], notes: vec![] }).unwrap();
        let y = render(&cs, 0, 12);
        assert_eq!(y, vec![0., 0., 0., 0., 0., 10., 11., 12., 13., 0., 0., 0.]);
    }

    #[test]
    fn loop_reverse_and_fades() {
        let mut c = AudioClip::new(0, ramp(10));
        c.looped = Some((2, 5));
        c.length = 9;
        let cs = Clips::new(ClipSet { audio: vec![c.clone()], notes: vec![] }).unwrap();
        assert_eq!(render(&cs, 0, 10), vec![0., 1., 2., 3., 4., 2., 3., 4., 2., 0.]);
        let mut r = AudioClip::new(0, ramp(4));
        r.reverse = true;
        let cs = Clips::new(ClipSet { audio: vec![r], notes: vec![] }).unwrap();
        assert_eq!(render(&cs, 0, 5), vec![3., 2., 1., 0., 0.]);
        let mut f = AudioClip::new(0, Arc::new(AudioData::mono(vec![1.0; 8])));
        f.fade_in = 4;
        f.fade_out = 2;
        let cs = Clips::new(ClipSet { audio: vec![f], notes: vec![] }).unwrap();
        assert_eq!(render(&cs, 0, 8), vec![0., 0.25, 0.5, 0.75, 1., 1., 0.5, 0.]);
    }

    #[test]
    fn split_blocks_give_the_same_audio() {
        let mut a = AudioClip::new(3, ramp(50));
        a.fade_in = 7;
        a.fade_out = 9;
        a.gain = 0.7;
        let b = AudioClip::new(20, ramp(30));
        let cs = Clips::new(ClipSet { audio: vec![a, b], notes: vec![] }).unwrap();
        let whole = render(&cs, 0, 64);
        let mut parts = render(&cs, 0, 13);
        parts.extend(render(&cs, 13, 40));
        parts.extend(render(&cs, 53, 11));
        assert_eq!(whole, parts);
    }

    #[test]
    fn note_events_and_chase() {
        let notes = vec![
            Note { start: 0, length: 10, key: 60, velocity: 1.0, channel: 0 },
            Note { start: 5, length: 100, key: 64, velocity: 0.5, channel: 0 },
        ];
        let cs = Clips::new(ClipSet { audio: vec![], notes: vec![NoteClip::new(100, 50, notes)] }).unwrap();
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
}
