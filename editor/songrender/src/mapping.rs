//! The song as an engine graph (docs/songrender.md, "The mapping").
//!
//! Every track, group and return is a node. A plain track plays its audio clips and, through the
//! note-clip instrument (`notes::NotePlayer`), its note clips. Its effects come from `editor/dsp`
//! by their `fx.py` spec. A sidechain is the song's duck (`duck::Duck`) after the effects, keyed
//! on the key track's effects output. Then the fader (volume, pan, mute, both automatable), and
//! the output: its group, or the master. Sends are post-fader into the returns. A group sums its
//! children, then runs its own effects, duck and fader. Returns go to the master. The master node
//! adds them up; the master stage (`master.rs`) runs after the engine, as in `render.py`.
//!
//! Ids: `Ids` gives each track the same `NodeId` for the life of the song and each device slot
//! the same `DeviceId` while its settings stay the same, so a live engine keeps unchanged devices
//! (`DeviceSlot::keep`) with their state. A built-in effect keeps its device while only values
//! that can be set as it plays change (`BuiltFx`): the new values go to the playing device
//! (`Mapped::params`), which smooths them, and its bypass is the slot's, which the engine fades.

use crate::duck::Duck;
use crate::notes::{NotePlayer, Program, SLIDE_CC};
use crate::samples::SampleSource;
use engine::automation::{Curve, Point, Shape};
use engine::clip::{AudioClip, ClipSet, Control, ControlKind, Note, NoteClip};
use engine::device::Expression;
use engine::graph::{DeviceId, DeviceSlot, GraphSpec, Lane, MasterStage, NodeId, NodeSpec, Output, SendSpec, Tap, Target};
use indexmap::IndexMap;
use music_model::song::{clip_beats_on, fx_index, plugin_key_of, AutoPoint, Bend, Clip, CtlExpr, CtlTarget, FxRef, Song, INSTRUMENT_FX};
use music_model::timing::Timing;
use music_model::roll;
use std::collections::HashMap;
use std::sync::Arc;

pub const SR: f64 = 48000.0;

/// Stable node and device ids for one song, kept between mappings.
#[derive(Default, Debug, Clone)]
pub struct Ids {
    nodes: IndexMap<String, u64>,
    /// Per node: (slot key, device id) of the last mapping, in chain order.
    slots: HashMap<u64, Vec<(String, u64)>>,
    plugin_params: HashMap<u64, Vec<u32>>,
    /// Per built-in instrument or hosted plugin device: the values it was last given.
    builtin_values: HashMap<u64, Vec<(u32, f64)>>,
    /// Per hosted plugin device: every value it had after its load and state, before the song's
    /// values (`plugins::device`). A value the song stops setting goes back to this one.
    plugin_base: HashMap<u64, Vec<(u32, f64)>>,
    /// Per hosted plugin device: it has an aux input it takes a key on.
    plugin_takes_key: HashMap<u64, bool>,
    /// Per instrument file device: its zones, to ask for the ones new notes play.
    inst_zones: HashMap<u64, std::sync::Weak<crate::instfile::Zones>>,
    next_node: u64,
    next_dev: u64,
}

impl Ids {
    pub fn new() -> Ids {
        Ids { next_node: 1, next_dev: 1, ..Ids::default() }
    }

    /// The node id of a track (new tracks get the next free id).
    pub fn node(&mut self, name: &str) -> NodeId {
        if let Some(id) = self.nodes.get(name) {
            return NodeId(*id);
        }
        let id = self.next_node.max(1);
        self.next_node = id + 1;
        self.nodes.insert(name.to_string(), id);
        NodeId(id)
    }

    /// A renamed track keeps its node and devices.
    pub fn rename(&mut self, old: &str, new: &str) {
        if let Some(id) = self.nodes.shift_remove(old) {
            self.nodes.insert(new.to_string(), id);
        }
    }

    /// Device ids for a node's slots, by key (the effect spec and what else sets the device):
    /// an unchanged key keeps its id (first unused match, in order); a new or changed one gets a
    /// new id. -> (id, kept) per slot.
    fn devices(&mut self, node: NodeId, keys: &[String]) -> Vec<(DeviceId, bool)> {
        let old = self.slots.remove(&node.0).unwrap_or_default();
        let mut used = vec![false; old.len()];
        let mut out = vec![];
        let mut now = vec![];
        for k in keys {
            let hit = old.iter().enumerate().position(|(j, (ok, _))| !used[j] && ok == k);
            let (id, kept) = match hit {
                Some(j) => {
                    used[j] = true;
                    (old[j].1, true)
                }
                None => {
                    let id = self.next_dev.max(1);
                    self.next_dev = id + 1;
                    (id, false)
                }
            };
            now.push((k.clone(), id));
            out.push((DeviceId(id), kept));
        }
        self.slots.insert(node.0, now);
        out
    }
}

#[derive(Clone, Debug)]
pub struct MapOptions {
    pub sample_rate: f64,
    pub max_block: usize,
    /// Timeline frame the render window starts on: the duck counts its blocks from here, as
    /// `render.py` does from its window start.
    pub origin: i64,
    /// Soloed tracks (empty: no solo). See `solo_mutes`.
    pub solo: Vec<String>,
    /// Plugin devices run in their offline mode: each block waits for the plugin, so none is
    /// lost (renders). False for live playback: a late plugin block is silent.
    pub offline: bool,
}

impl Default for MapOptions {
    fn default() -> MapOptions {
        MapOptions { sample_rate: SR, max_block: 512, origin: 0, solo: vec![], offline: true }
    }
}

pub struct Mapped {
    pub spec: GraphSpec,
    /// Track name -> node id, in song order.
    pub nodes: IndexMap<String, NodeId>,
    /// New values for kept devices: (device, parameter, value). A built-in instrument or effect
    /// keeps its device when only its values change, so its notes and tails go on and nothing
    /// clicks; the player sets these (`Engine::set_param`).
    pub params: Vec<(DeviceId, u32, f64)>,
}

/// A kept device's values `now` against the ones it was last given: the changed and added ones go
/// to `out` as set values. A value given before and not now (a hosted plugin's value taken out of
/// the song) goes back to the device's value after its load and state (`Ids::plugin_base`).
fn changed_values(ids: &mut Ids, did: DeviceId, now: Vec<(u32, f64)>, out: &mut Vec<(DeviceId, u32, f64)>) {
    let before = ids.builtin_values.insert(did.0, now.clone()).unwrap_or_default();
    for (id, v) in &now {
        if before.iter().find(|b| b.0 == *id).map(|b| b.1.to_bits() != v.to_bits()).unwrap_or(true) {
            out.push((did, *id, *v));
        }
    }
    let base = ids.plugin_base.get(&did.0);
    for (id, _) in before.iter().filter(|b| !now.iter().any(|n| n.0 == b.0)) {
        if let Some((_, v)) = base.and_then(|b| b.iter().find(|x| x.0 == *id)) {
            out.push((did, *id, *v));
        }
    }
}

fn db2a32(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

/// A clip's frames on the timeline: [round(start * sr), round(end * sr)).
pub fn clip_frames(song: &Song, c: &Clip, sr: f64) -> (i64, i64) {
    let (cs, ce) = song.clip_span(c);
    ((cs * sr).round() as i64, (ce * sr).round() as i64)
}

/// The song the samples of a clip build with: the song itself, or for a clip that starts after
/// a tempo change, the song at that tempo (`Song::at_bpm`), so a stretch edit stretches the
/// sample to the tempo where it plays. One copy per tempo.
pub struct SampleSongs<'a> {
    song: &'a Song,
    timing: Timing,
    at: Vec<(u64, Song)>,
}

impl<'a> SampleSongs<'a> {
    pub fn new(song: &'a Song) -> SampleSongs<'a> {
        SampleSongs { song, timing: song.timing(), at: vec![] }
    }

    /// The song a clip's sample builds with.
    pub fn for_clip(&mut self, c: &Clip) -> &Song {
        // a warped clip's build reads the song's real timing
        if c.warped() {
            return self.song;
        }
        let bpm = self.song.clip_bpm(&self.timing, c);
        if bpm == self.song.tempo() {
            return self.song;
        }
        let k = bpm.to_bits();
        let i = match self.at.iter().position(|(b, _)| *b == k) {
            Some(i) => i,
            None => {
                self.at.push((k, self.song.at_bpm(bpm)));
                self.at.len() - 1
            }
        };
        &self.at[i].1
    }
}

/// render._audio_clip as an engine clip.
fn audio_clip(song: &Song, c: &Clip, samples: &mut dyn SampleSource, ss: &mut SampleSongs, sr: f64) -> Result<Option<AudioClip>, String> {
    let (c0, c1) = clip_frames(song, c, sr);
    if c1 <= c0 {
        return Ok(None);
    }
    let name = song.clip_build_name(&ss.timing, c);
    let smp = samples.get(ss.for_clip(c), &name)?;
    let m = smp.data.frames() as u64;
    // a warped clip's audio is the clip itself: start, loop and reverse are in it
    let st = if c.warped() { 0 } else { (c.start.v * sr).round().max(0.0) as u64 };
    let mut a = AudioClip::new(c0, smp.data.clone());
    a.length = (c1 - c0) as u64;
    a.offset = st;
    if c.r#loop && !c.warped() {
        if st >= m {
            return Err(format!("clip on {}: start {} s is past the sample end ({:.2} s)", c.track, c.start.repr(), m as f64 / sr));
        }
        a.looped = Some((st, m));
    }
    a.gain = db2a32(c.gain_db.v);
    a.fade_in = (c.fade_in_ms.v / 1000.0 * sr).max(0.0) as u64;
    a.fade_out = (c.fade_out_ms.v / 1000.0 * sr).max(0.0) as u64;
    a.equal_power = c.fade_curve == "equal_power";
    a.reverse = c.reverse && !c.warped();
    a.pan = c.pan.v as f32;
    Ok(Some(a))
}

/// One note of a note clip on the timeline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClipNote {
    /// Frames from the clip start.
    pub start: u64,
    pub len: u64,
    pub key: u8,
    /// The clip's velocity times the note's, 0..1.
    pub vel: f32,
    /// The note text's voice (`;` parts), from 0.
    pub voice: usize,
    /// Slides from the note before it in its voice (`~`). That note is lengthened to reach it.
    pub slide: bool,
    /// The note's pan (`p`), -1 (left) to 1 (right).
    pub pan: f32,
    /// The note's fine pitch (`c`), in semitones (-1 to 1).
    pub tune: f32,
    /// The note's release velocity (`r`), 0..1; 0 is the default.
    pub release: f32,
}

/// A note clip's notes for the engine, sorted as `NoteClip::new` sorts them, with a pan and a
/// tuning note expression at the start of each note that has one (`p` and `c` marks). The
/// instrument applies them from the note on, so they hold for the whole note.
fn engine_notes(notes: Vec<ClipNote>, channel: impl Fn(&ClipNote) -> u8) -> (Vec<Note>, Vec<Control>) {
    let mut pairs: Vec<(Note, f32, f32)> =
        notes.iter().map(|n| (Note { start: n.start, length: n.len, key: n.key, velocity: n.vel, release: n.release, channel: channel(n) }, n.pan, n.tune)).collect();
    pairs.sort_by(|a, b| a.0.start.cmp(&b.0.start).then(a.0.key.cmp(&b.0.key)));
    let mut controls = vec![];
    for (j, (n, pan, tune)) in pairs.iter().enumerate() {
        if *pan != 0.0 {
            controls.push(Control { at: n.start, kind: ControlKind::NoteExpression { note: j as u32, kind: Expression::Pan, value: *pan } });
        }
        if *tune != 0.0 {
            controls.push(Control { at: n.start, kind: ControlKind::NoteExpression { note: j as u32, kind: Expression::Tuning, value: *tune } });
        }
    }
    (pairs.into_iter().map(|p| p.0).collect(), controls)
}

/// The notes of a note clip as render._note_clip works them out: each voice of the note text
/// repeated over the clip, each note cut at the clip end, muted notes left out. Each pass of the
/// text lies on the bars it lands on, at their time signatures (`roll::Meter`). A slide note joins
/// the note before it in its voice (play_notes holds the sound across a gap).
pub fn clip_notes(song: &Song, c: &Clip, len: u64, sr: f64) -> Result<Vec<ClipNote>, String> {
    let key = roll::Key::parse(song.clip_key(c))?;
    let feel = song.clip_feel(c);
    let text = roll::Text::read(c.notes.as_deref().unwrap_or(""))?;
    let meter = song.clip_meter(c);
    let beat_s = song.beat_s();
    let timing = song.timing();
    let (t0, _, cb) = clip_beats_on(&timing, c);
    // seconds from the clip start to `b` beats into it, and the clip's length in beats
    let steady = timing.steady();
    let sec = |b: f64| if steady { b * beat_s } else { timing.beat_time(cb + b) - t0 };
    let clip_beats = if steady { len as f64 / sr / beat_s } else { timing.time_beat(t0 + len as f64 / sr) - cb };
    let nb = text.bars();
    let tpb = roll::TICKS_PER_BEAT as f64;
    let vel_c = c.velocity as f64 / 127.0;
    let mut out = vec![];
    for vi in 0..text.voice_count() {
        let cells = text.cells(vi);
        let mut line: Vec<ClipNote> = vec![];
        let mut rep = 0i64;
        loop {
            // the pass starts here: in 4/4 this is rep * bars * 4 beats, to the bit
            let p0 = meter.start(rep * nb);
            let pat0 = p0 as f64 / tpb;
            if pat0 >= clip_beats - 1e-9 {
                break;
            }
            for e in &text.lay(vi, &meter, rep * nb) {
                let b0 = pat0 + (e.start - p0) as f64 / tpb;
                if b0 >= clip_beats - 1e-9 {
                    break;
                }
                if e.mute {
                    continue;
                }
                let (b1, d) = feel.place(&meter, &cells, e, b0, clip_beats);
                if b1 >= clip_beats - 1e-9 {
                    // swing moved the note past the clip end
                    break;
                }
                let pitch = key.midi(&e.pitch, c.octave);
                if !(0..=127).contains(&pitch) {
                    return Err(format!("note clip on {}: note {pitch} is outside MIDI 0..127", c.track));
                }
                let s = sec(b1);
                let a = (s * sr).round() as u64;
                if a >= len {
                    // render.py differs here on purpose: its clip length is rounded to frames, so a
                    // pattern that fills the clip can repeat for a sliver (under one frame) at the
                    // end, and play_notes then glides or restarts the sample in the release tail.
                    break;
                }
                let off = if steady { ((s + d * beat_s) * sr).round() as u64 } else { (sec(b1 + d) * sr).round() as u64 };
                let slide = e.slide && !line.is_empty();
                if slide {
                    let p = line.last_mut().unwrap();
                    if p.start + p.len < a {
                        p.len = a - p.start;
                    }
                }
                let vel = (vel_c * feel.velocity(&meter, &cells, e) as f64 / 127.0).clamp(0.0, 1.0) as f32;
                let (pan, tune) = (e.pan as f32 / 100.0, e.fine as f32 / 100.0);
                line.push(ClipNote { start: a, len: off.saturating_sub(a).max(1), key: pitch as u8, vel, voice: vi, slide, pan, tune, release: e.rel as f32 / 127.0 });
            }
            rep += 1;
        }
        out.extend(line);
    }
    Ok(out)
}

/// Frames between the points a bend line or curve is written out as (the instrument smooths the
/// steps between them).
pub const BEND_STEP: u64 = 32;

/// A note clip's pitch bend curve (`bend`) as control points on `channels`, `len` frames long:
/// a point at each bend point's frame and every BEND_STEP frames along a line or curve, where the
/// value changes. The value is semitones / `scale` (-1..1). A clip that ends bent goes back to 0
/// on its last frame, so its release and the clips after it play in tune.
/// How a bend in semitones goes to an instrument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BendScale {
    /// Channel pitch bend where `.0` semitones are full bend (the instrument's own range must match).
    Range(f64),
    /// `ControlKind::ClipBend`: the semitones themselves, whatever the instrument's range is.
    Semitones,
}

impl BendScale {
    fn control(self, channel: u8, semis: f64) -> ControlKind {
        match self {
            BendScale::Range(r) => ControlKind::PitchBend { channel, value: (semis / r).clamp(-1.0, 1.0) as f32 },
            BendScale::Semitones => ControlKind::ClipBend { channel, semis: semis.clamp(-engine::device::CLIP_BEND_MAX as f64, engine::device::CLIP_BEND_MAX as f64) as f32 },
        }
    }
}

pub fn bend_controls(song: &Song, c: &Clip, len: u64, sr: f64, scale: BendScale, channels: &[u8]) -> Vec<Control> {
    let mut out = vec![];
    if c.bend.is_empty() || len == 0 || channels.is_empty() {
        return out;
    }
    let timing = song.timing();
    let (t0, _, cb) = clip_beats_on(&timing, c);
    let beat_s = song.beat_s();
    let steady = timing.steady();
    let frame_of = |b: f64| -> u64 { ((if steady { b * beat_s } else { timing.beat_time(cb + b) - t0 }) * sr).round().max(0.0) as u64 };
    let beat_of = |f: u64| -> f64 {
        let s = f as f64 / sr;
        if steady { s / beat_s } else { timing.time_beat(t0 + s) - cb }
    };
    // frames to write: every point, and the steps along each moving segment
    // a curve made since `bend_loop` exists repeats with the note text, like the controller lanes
    let looped: Vec<music_model::song::BendPoint>;
    let bend: &[music_model::song::BendPoint] = if c.bend_loop {
        let text = song.clip_text_beats(c).unwrap_or(0.0);
        looped = music_model::song::written_out(&c.bend, music_model::song::lane_period(&c.bend, text), beat_of(len));
        &looped
    } else {
        &c.bend
    };
    let mut at: Vec<(u64, f64)> = vec![(0, music_model::song::bend_at(bend, beat_of(0)))];
    for (i, p) in bend.iter().enumerate() {
        let f = frame_of(p.beat.v);
        if f >= len {
            break;
        }
        at.push((f, p.semis.v));
        if let Some(n) = bend.get(i + 1) {
            if p.shape != Bend::Hold && n.semis.v != p.semis.v {
                let end = frame_of(n.beat.v).min(len);
                let mut k = f + BEND_STEP;
                while k < end {
                    at.push((k, music_model::song::bend_at(&bend[i..i + 2], beat_of(k))));
                    k += BEND_STEP;
                }
            }
        }
    }
    // the last value at each frame (a point after a step at the same frame wins)
    at.sort_by_key(|x| x.0);
    let mut last = f64::NAN;
    let mut k = 0;
    while k < at.len() {
        let mut j = k;
        while j + 1 < at.len() && at[j + 1].0 == at[k].0 {
            j += 1;
        }
        let (f, v) = at[j];
        if v != last && !(f == 0 && v == 0.0) {
            for &channel in channels {
                out.push(Control { at: f, kind: scale.control(channel, v) });
            }
        }
        last = v;
        k = j + 1;
    }
    if last != 0.0 && len > 1 && out.last().map(|c| c.at < len - 1).unwrap_or(false) {
        for &channel in channels {
            out.push(Control { at: len - 1, kind: scale.control(channel, 0.0) });
        }
    }
    out
}

/// Note clips of one track: their programs and engine clips. Clips that would sound at the same
/// time with the same settings get their own channels, so they play apart as in render.py; so
/// does each voice of a clip's note text.
fn note_clips(song: &Song, clips: &[&Clip], samples: &mut dyn SampleSource, ss: &mut SampleSongs, sr: f64) -> Result<(Vec<Program>, Vec<usize>, Vec<NoteClip>, String), String> {
    let mut progs: Vec<Program> = vec![];
    let mut prog_keys: Vec<String> = vec![];
    // channel -> (program, frame its last clip stops sounding)
    let mut chans: Vec<(usize, i64)> = vec![];
    let mut out = vec![];
    let mut key = String::new();
    for c in clips {
        let (c0, c1) = clip_frames(song, c, sr);
        if c1 <= c0 {
            continue;
        }
        let at = ss.for_clip(c);
        let root = samples
            .root(at, &c.sample)?
            .ok_or_else(|| format!("note clip on {}: sample '{}' has no measurable pitch", c.track, c.sample))?;
        let smp = samples.get(at, &c.sample)?;
        let mut pk = format!("{}|{}|{}|{}|{}", c.sample, root, c.glide_ms.v, c.release_ms.v, c.gain_db.v);
        if at.tempo() != song.tempo() {
            pk.push_str(&format!("@{}", at.tempo()));
        }
        let pi = match prog_keys.iter().position(|k| *k == pk) {
            Some(p) => p,
            None => {
                progs.push(Program { data: smp.data.clone(), root, glide_ms: c.glide_ms.v, release_ms: c.release_ms.v, gain: db2a32(c.gain_db.v) });
                prog_keys.push(pk.clone());
                progs.len() - 1
            }
        };
        let len = (c1 - c0) as u64;
        let notes = clip_notes(song, c, len, sr)?;
        let nv = notes.iter().map(|n| n.voice + 1).max().unwrap_or(0);
        let sound_end = c1 + (c.release_ms.v / 1000.0 * sr) as i64 + (crate::notes::CHOKE_S * sr) as i64 + 1;
        let mut vch = vec![];
        for _ in 0..nv {
            let ch = match chans.iter().position(|(p, end)| *p == pi && *end <= c0) {
                Some(k) => k,
                None => {
                    chans.push((pi, i64::MIN));
                    chans.len() - 1
                }
            };
            if ch > 255 {
                return Err(format!("track {}: more than 256 note clip voices sound at once", c.track));
            }
            chans[ch].1 = sound_end;
            vch.push(ch as u8);
        }
        key.push_str(&format!("{pk}@{c0}+{len}:{}{};", c.notes.as_deref().unwrap_or(""), song.clip_note_stamp(c)));
        let mut controls = vec![];
        for n in notes.iter().filter(|n| n.slide) {
            let channel = vch[n.voice];
            if channel > 15 {
                return Err(format!(
                    "track {}: a slide note plays on note channel {}; slides work on the first 16 (have fewer note clips sound at once on this track)",
                    c.track,
                    channel as usize + 1
                ));
            }
            controls.push(Control { at: n.start, kind: ControlKind::Cc { channel, cc: SLIDE_CC, value: 1.0 } });
            if n.start + 1 < len {
                controls.push(Control { at: n.start + 1, kind: ControlKind::Cc { channel, cc: SLIDE_CC, value: 0.0 } });
            }
        }
        if !c.bend.is_empty() {
            let mut bch = vch.clone();
            bch.sort();
            bch.dedup();
            if let Some(ch) = bch.iter().find(|ch| **ch > 15) {
                return Err(format!(
                    "track {}: a bent note clip plays on note channel {}; pitch bend works on the first 16 (have fewer note clips sound at once on this track)",
                    c.track,
                    *ch as usize + 1
                ));
            }
            controls.extend(bend_controls(song, c, len, sr, BendScale::Range(crate::notes::BEND_SCALE), &bch));
        }
        let (ns, marks) = engine_notes(notes, |n| vch[n.voice]);
        controls.extend(marks);
        out.push(NoteClip::new(c0, len, ns).with_controls(controls));
    }
    let chan_prog = chans.iter().map(|(p, _)| *p).collect();
    Ok((progs, chan_prog, out, key))
}

/// A note clip's controller lanes as control points (`docs/model.md` "Controller lanes"): the
/// channel lanes on `channel`, the per-note lanes on each note of their key. `notes` are the
/// clip's notes as `engine_notes` sorted them (per-note points name them by index); with
/// `per_note` false (an arpeggiator made the notes) the per-note lanes are left out.
///
/// A lane repeats with the note text (`lane_period`). Values go out as whole MIDI steps, only
/// when the step changes, and along a moving segment no closer than `BEND_STEP` frames times the
/// clip's number of lanes, so the events stay bounded whatever the lanes hold; a point that changes the step
/// goes out at its exact frame. The list is built here, off the audio thread,
/// so it is the same for playback and an offline render and for any block size.
pub fn controller_lanes(song: &Song, c: &Clip, len: u64, sr: f64, channel: u8, notes: &[Note], per_note: bool) -> Vec<Control> {
    let mut out = vec![];
    if c.controllers.is_empty() || len == 0 {
        return out;
    }
    let timing = song.timing();
    let (t0, _, cb) = clip_beats_on(&timing, c);
    let beat_s = song.beat_s();
    let steady = timing.steady();
    let frame_of = |b: f64| -> u64 { ((if steady { b * beat_s } else { timing.beat_time(cb + b) - t0 }) * sr).round().max(0.0) as u64 };
    let beat_of = |f: u64| -> f64 {
        let s = f as f64 / sr;
        if steady { s / beat_s } else { timing.time_beat(t0 + s) - cb }
    };
    let total = beat_of(len);
    let text = song.clip_text_beats(c).unwrap_or(0.0);
    let gap = (BEND_STEP * c.controllers.len().max(1) as u64).max(1);
    let to_event = |q: i64| q as f32 / 127.0;
    for l in &c.controllers {
        let Some(target) = CtlTarget::parse(&l.lane) else { continue };
        let period = music_model::song::lane_period(&l.points, text);
        // the frames to write: (frame, value, is a point)
        let mut at: Vec<(u64, f64, bool)> = vec![];
        let mut rep = 0.0f64;
        while rep * period < total - 1e-9 && rep.is_finite() {
            let base = rep * period;
            at.push((frame_of(base), music_model::song::bend_at(&l.points, 0.0), true));
            for (i, p) in l.points.iter().enumerate() {
                let b = base + p.beat.v;
                if b >= total - 1e-9 {
                    break;
                }
                let f = frame_of(b);
                at.push((f, p.semis.v, true));
                if let Some(n) = l.points.get(i + 1) {
                    if p.shape != Bend::Hold && n.semis.v != p.semis.v {
                        let end = frame_of((base + n.beat.v).min(total));
                        let mut k = f + gap;
                        while k < end {
                            at.push((k, music_model::song::bend_at(&l.points[i..i + 2], beat_of(k) - base), false));
                            k += gap;
                        }
                    }
                }
            }
            rep += 1.0;
        }
        // transitions: (frame, whole step), the last at each frame winning (a later pass's start wins)
        at.sort_by_key(|x| x.0);
        let mut line: Vec<(u64, i64)> = vec![];
        let mut k = 0;
        while k < at.len() {
            let mut j = k;
            while j + 1 < at.len() && at[j + 1].0 == at[k].0 {
                j += 1;
            }
            let (f, v, _) = at[j];
            let point = at[k..=j].iter().any(|x| x.2);
            let q = v.round().clamp(0.0, 127.0) as i64;
            let moved = line.last().map(|l| l.1 != q).unwrap_or(true);
            let spaced = line.last().map(|l| f >= l.0 + gap).unwrap_or(true);
            if f < len && moved && (point || spaced) {
                line.push((f, q));
            }
            k = j + 1;
        }
        match target {
            CtlTarget::Cc(cc) => {
                for &(f, q) in &line {
                    out.push(Control { at: f, kind: ControlKind::Cc { channel, cc, value: to_event(q) } });
                }
                // the mod wheel and the pedal go back to rest with the clip (other controllers hold)
                if (cc == 1 || cc == 64) && line.last().map(|l| l.1 != 0 && l.0 < len - 1).unwrap_or(false) {
                    out.push(Control { at: len - 1, kind: ControlKind::Cc { channel, cc, value: 0.0 } });
                }
            }
            CtlTarget::Pressure => {
                for &(f, q) in &line {
                    out.push(Control { at: f, kind: ControlKind::ChannelPressure { channel, value: to_event(q) } });
                }
                if line.last().map(|l| l.1 != 0 && l.0 < len - 1).unwrap_or(false) {
                    out.push(Control { at: len - 1, kind: ControlKind::ChannelPressure { channel, value: 0.0 } });
                }
            }
            CtlTarget::NotePressure(key) | CtlTarget::NoteExpression(key, _) => {
                if !per_note {
                    continue;
                }
                let make = |j: u32, q: i64| -> ControlKind {
                    let value = to_event(q);
                    match target {
                        CtlTarget::NoteExpression(_, e) => ControlKind::NoteExpression {
                            note: j,
                            kind: match e {
                                CtlExpr::Expression => Expression::Expression,
                                CtlExpr::Brightness => Expression::Brightness,
                                CtlExpr::Vibrato => Expression::Vibrato,
                            },
                            value,
                        },
                        _ => ControlKind::PolyPressure { note: j, value },
                    }
                };
                for (j, n) in notes.iter().enumerate().filter(|(_, n)| n.key == key) {
                    let on = n.start;
                    let off = (n.start + n.length).min(len);
                    // the note starts on the lane's value at its first frame, then follows it
                    let start = line.iter().take_while(|x| x.0 <= on).last().map(|x| x.1);
                    if let Some(q) = start {
                        out.push(Control { at: on, kind: make(j as u32, q) });
                    }
                    for &(f, q) in line.iter().filter(|x| x.0 > on && x.0 < off) {
                        out.push(Control { at: f, kind: make(j as u32, q) });
                    }
                }
            }
        }
    }
    out
}

/// Note clips of a track with a plugin instrument, for the plugin: the notes of each clip on
/// channel 0, with the clip's velocity times each note's, and their pan and fine pitch as note
/// expressions (a plugin that takes note expressions applies them), and the clip's pitch bend as
/// channel pitch bend at its `bend_range` (a hosted plugin's bend range must match), or, for the
/// built-in synth and sampler (`builtin`), as semitones that ignore their `Bend range`. A slide note joins the note before it
/// (that note is held to it), so a plugin set to legato or portamento glides. The clip's glide,
/// release and gain are the sampler's; a plugin plays its own envelope and level.
fn plugin_note_clips(song: &Song, clips: &[&Clip], builtin: bool, sr: f64) -> Result<Vec<NoteClip>, String> {
    let mut out = vec![];
    for c in clips {
        let (c0, c1) = clip_frames(song, c, sr);
        if c1 <= c0 {
            continue;
        }
        let len = (c1 - c0) as u64;
        let (ns, mut marks) = engine_notes(clip_notes(song, c, len, sr)?, |_| 0);
        marks.extend(bend_controls(song, c, len, sr, if builtin { BendScale::Semitones } else { BendScale::Range(c.bend_range as f64) }, &[0]));
        marks.extend(controller_lanes(song, c, len, sr, 0, &ns, true));
        out.push(NoteClip::new(c0, len, ns).with_controls(marks));
    }
    Ok(out)
}

/// A note on the timeline, for the layer and the arpeggiator.
#[derive(Clone, Copy, Debug)]
struct AbsNote {
    start: i64,
    end: i64,
    n: ClipNote,
}

/// The note clips of an instrument track (plugin or built-in), for the engine: its own clips, the
/// notes the layer tracks send it (each link's key and velocity range and level), and, with an
/// arpeggiator, the arpeggio of the lot. A track with no layer and no arpeggiator gets exactly
/// what `plugin_note_clips` makes.
fn instrument_note_clips(song: &Song, t: &music_model::song::Track, own: &[&Clip], builtin: bool, sr: f64, tempo: &engine::time::TempoMap) -> Result<Vec<NoteClip>, String> {
    let arp = music_model::layer::arp_of(t)?;
    let mut sources: Vec<(&Clip, Option<music_model::layer::Link>)> = own.iter().map(|c| (*c, None)).collect();
    for l in song.tracks.iter().filter(|x| !x.layer.is_empty() && !x.mute) {
        for link in music_model::layer::links(l)?.into_iter().filter(|k| k.track == t.name) {
            for c in song.clips.iter().filter(|c| c.track == l.name && !c.mute && c.is_note()) {
                sources.push((c, Some(link.clone())));
            }
        }
    }
    if arp.is_none() && sources.len() == own.len() {
        return plugin_note_clips(song, own, builtin, sr);
    }
    let mut out = vec![];
    let mut held: Vec<AbsNote> = vec![];
    for (c, link) in &sources {
        let (c0, c1) = clip_frames(song, c, sr);
        if c1 <= c0 {
            continue;
        }
        let len = (c1 - c0) as u64;
        let mut notes = clip_notes(song, c, len, sr)?;
        if let Some(l) = link {
            notes.retain(|n| l.accepts(n.key, n.vel));
            for n in notes.iter_mut() {
                n.vel = l.velocity(n.vel);
            }
        }
        let mut marks = bend_controls(song, c, len, sr, if builtin { BendScale::Semitones } else { BendScale::Range(c.bend_range as f64) }, &[0]);
        if arp.is_some() {
            held.extend(notes.iter().map(|n| AbsNote { start: c0 + n.start as i64, end: c0 + (n.start + n.len) as i64, n: *n }));
            marks.extend(controller_lanes(song, c, len, sr, 0, &[], false));
            if !marks.is_empty() {
                out.push(NoteClip::new(c0, len, vec![]).with_controls(marks));
            }
        } else {
            let (ns, mut m) = engine_notes(notes, |_| 0);
            m.extend(marks);
            m.extend(controller_lanes(song, c, len, sr, 0, &ns, true));
            out.push(NoteClip::new(c0, len, ns).with_controls(m));
        }
    }
    if let Some(spec) = arp {
        out.extend(arpeggiate(&spec, held, tempo));
    }
    Ok(out)
}

/// The arpeggio of the notes (their places on the timeline): on every step of the grid the notes
/// held then give one note, by `ArpSpec::pick`, the same rule live input follows. The steps are
/// the song's beats (`tempo` has its changes and ramps), counted from the first step after
/// the notes were last all released. Notes start where they are pressed, so a note pressed
/// between steps first sounds on the next one.
fn arpeggiate(spec: &engine::arp::ArpSpec, mut held: Vec<AbsNote>, tempo: &engine::time::TempoMap) -> Option<NoteClip> {
    if held.is_empty() {
        return None;
    }
    // pressed order: by start, then pitch (the order of the note text within a chord)
    held.sort_by(|a, b| a.start.cmp(&b.start));
    let first = held.iter().map(|n| n.start).min()?;
    let last = held.iter().map(|n| n.end).max()?;
    let mut k = (tempo.beat_of_frame(first as f64) / spec.rate).floor() as i64 - 1;
    let mut fresh = true;
    let mut step = 0u64;
    let mut made: Vec<AbsNote> = vec![];
    loop {
        let sf = tempo.frame_of_beat(k as f64 * spec.rate).round() as i64;
        if sf >= last {
            break;
        }
        let off = tempo.frame_of_beat(k as f64 * spec.rate + spec.gate * spec.rate).round() as i64;
        k += 1;
        if sf < first {
            continue;
        }
        let now: Vec<&AbsNote> = held.iter().filter(|n| n.start <= sf && sf < n.end).collect();
        if now.is_empty() {
            fresh = true;
            continue;
        }
        step = if fresh { 0 } else { step + 1 };
        fresh = false;
        let keys: Vec<u8> = now.iter().map(|n| n.n.key).collect();
        let Some((key, src)) = spec.pick(&keys, step) else { continue };
        let from = now.iter().find(|n| n.n.key == src).unwrap();
        let mut n = from.n;
        n.key = key;
        made.push(AbsNote { start: sf, end: off.max(sf + 1), n });
    }
    let c0 = made.first()?.start;
    let c1 = made.iter().map(|n| n.end).max()?;
    let notes: Vec<ClipNote> = made
        .iter()
        .map(|m| ClipNote { start: (m.start - c0) as u64, len: (m.end - m.start) as u64, voice: 0, slide: false, ..m.n })
        .collect();
    let (ns, marks) = engine_notes(notes, |_| 0);
    Some(NoteClip::new(c0, (c1 - c0) as u64, ns).with_controls(marks))
}

/// Solo as mutes: the tracks that solo leaves silent. A soloed track sounds with what is in it
/// (a soloed group's children) and the groups it plays through; a return sounds while a sounding
/// track sends to it, so a soloed track keeps its reverb. Everything else is muted. A muted key
/// track still keys its sidechains, as without solo.
pub fn solo_mutes(song: &Song, solo: &[String]) -> Result<std::collections::HashSet<String>, String> {
    let mut out = std::collections::HashSet::new();
    if solo.is_empty() {
        return Ok(out);
    }
    for s in solo {
        if !song.has_track(s) {
            return Err(format!("solo: no track '{s}'"));
        }
    }
    let soloed = |n: &str| solo.iter().any(|s| s == n);
    // the extra output strips of a soloed track's plugin sound with it
    let strip_of_soloed = |t: &music_model::song::Track| t.output_source().and_then(|(p, _)| song.plugin_track(&p)).is_some_and(|o| soloed(&o));
    let parent = |n: &str| song.tracks.iter().find(|t| t.name == n).map(|t| t.group.clone()).unwrap_or_default();
    let mut sounding: std::collections::HashSet<String> = std::collections::HashSet::new();
    for t in &song.tracks {
        // in a soloed track or group (walk up the groups)
        let mut g = t.name.clone();
        let mut hops = 0;
        while !g.is_empty() && hops <= song.tracks.len() {
            if soloed(&g) || strip_of_soloed(t) {
                sounding.insert(t.name.clone());
                break;
            }
            g = parent(&g);
            hops += 1;
        }
    }
    // a soloed layer track plays through its children
    let mut kids: Vec<String> = vec![];
    for s in solo {
        if let Some(lt) = song.tracks.iter().find(|t| t.name == *s) {
            kids.extend(lt.layer.iter().filter_map(|l| l.get("track").and_then(|v| v.as_str()).map(|c| c.to_string())));
        }
    }
    for c in &kids {
        sounding.insert(c.clone());
    }
    for s in solo.iter().chain(kids.iter()) {
        // the groups a soloed track plays through
        let mut g = parent(s);
        let mut hops = 0;
        while !g.is_empty() && hops <= song.tracks.len() {
            sounding.insert(g.clone());
            g = parent(&g);
            hops += 1;
        }
    }
    loop {
        let fed: Vec<String> = song
            .tracks
            .iter()
            .filter(|t| t.kind != "group" && !sounding.contains(&t.name))
            .filter(|r| song.tracks.iter().any(|t| sounding.contains(&t.name) && t.sends.contains_key(&r.name)))
            .map(|r| r.name.clone())
            .collect();
        if fed.is_empty() {
            break;
        }
        sounding.extend(fed);
    }
    for t in &song.tracks {
        if !sounding.contains(&t.name) {
            out.insert(t.name.clone());
        }
    }
    Ok(out)
}

/// The engine shape of a segment (song.py's render evaluates the same shapes).
pub fn shape(b: Bend) -> Shape {
    match b {
        Bend::Line => Shape::Linear,
        Bend::Curve(t) if t.v == 0.0 => Shape::Linear,
        Bend::Curve(t) => Shape::Curve(t.v as f32),
        Bend::Hold => Shape::Hold,
        Bend::Smooth => Shape::Smooth,
    }
}

/// An automation lane's points (bar, value, shape) as an engine curve on timeline frames.
pub fn curve(song: &Song, points: &[AutoPoint], sr: f64) -> Result<Curve, String> {
    let t = song.timing();
    let pts = points.iter().map(|p| Point { frame: (t.bar_time(p.bar.v) * sr).round() as i64, value: p.value.v as f32, shape: shape(p.bend) }).collect();
    Curve::new(pts)
}

/// A vocoder effect string: its modulator is the track's side-chain key.
pub fn is_vocoder(spec: &str) -> bool {
    spec.split_whitespace().next() == Some("vocoder")
}

/// The `sample=<name>` of a convolution reverb's effect string.
fn convolution_sample(spec: &str) -> Option<&str> {
    let mut t = spec.split_whitespace();
    if t.next() != Some("convolution") {
        return None;
    }
    t.find_map(|x| x.strip_prefix("sample="))
}

/// The ids of a built-in effect's parameters that change its latency (a compressor's lookahead):
/// found by trying each one at both ends of its range, once per effect and sample rate. A device
/// whose latency changes needs a new graph, so these are part of the device's key.
fn latency_params(effect: &str, sr: f64, max_block: usize) -> Vec<u32> {
    use std::sync::{Mutex, OnceLock};
    static FOUND: OnceLock<Mutex<HashMap<(String, u64), Vec<u32>>>> = OnceLock::new();
    let found = FOUND.get_or_init(Default::default);
    let key = (effect.to_string(), sr.to_bits());
    if let Some(v) = found.lock().unwrap().get(&key) {
        return v.clone();
    }
    let latency = |set: Option<(u32, f64)>| -> Option<u32> {
        let mut d = dsp::spec::parse(effect).ok()?;
        if let Some((id, v)) = set {
            d.set_param(id, v);
        }
        d.prepare(sr, max_block);
        Some(d.latency())
    };
    let mut out = vec![];
    if let (Some(rest), Ok(d)) = (latency(None), dsp::spec::parse(effect)) {
        for p in d.params().iter().filter(|p| p.steps.is_none()) {
            if [p.min, p.max].iter().any(|v| latency(Some((p.id, *v))) != Some(rest)) {
                out.push(p.id);
            }
        }
    }
    found.lock().unwrap().insert(key, out.clone());
    out
}

/// A built-in effect of a track's chain, built from its string.
struct BuiltFx {
    dev: Box<dyn engine::device::Device>,
    /// What a playing device can't be given: the effect, its choices and switches (whole-step
    /// parameters), the parameters that change its latency, a convolution reverb's sample (what
    /// the sample holds now), a step gate's pattern, and the track its key comes from. A device
    /// with the same key is kept, and the other values are set on it as it plays.
    key: String,
    /// Every parameter's value, as the string sets it.
    values: Vec<(u32, f64)>,
    params: Vec<engine::device::ParamInfo>,
    /// A trailing `bypass` word is the slot's, not the effect's: the effect is built from the
    /// rest and the engine passes the audio by it (with none of its latency).
    bypass: bool,
    /// `key=<track>` is the slot's: where the effect's sidechain comes from.
    keyed: Option<String>,
    vocoder: bool,
}

fn build_fx(song: &Song, samples: &mut dyn SampleSource, f: &str, sr: f64, max_block: usize) -> Result<BuiltFx, String> {
    let bypass = f.ends_with(" bypass");
    let spec = if bypass { f[..f.len() - " bypass".len()].trim_end() } else { f };
    let keyed = music_model::fx::key_of(spec).map(|k| k.to_string());
    let plain;
    let spec = if spec.split_whitespace().any(|w| w.starts_with("key=")) {
        plain = music_model::fx::with_key(spec, None);
        plain.as_str()
    } else {
        spec
    };
    let dev = dsp::spec::parse_with(spec, &mut |n| load_ir(song, samples, n))?;
    let params = dev.params();
    let values: Vec<(u32, f64)> = params.iter().map(|p| (p.id, dev.param(p.id))).collect();
    let effect = spec.split_whitespace().next().unwrap_or("");
    let moves_latency = latency_params(effect, sr, max_block);
    let mut key = format!("fx:{}", dev.info().name);
    for (p, (id, v)) in params.iter().zip(&values) {
        if p.steps.is_some() || moves_latency.contains(id) {
            key.push_str(&format!(":{id}={v}"));
        }
    }
    if let Some(n) = convolution_sample(spec) {
        match samples.content_key(song, n) {
            Ok(k) => key.push_str(&format!(":sample={n}:{k}")),
            Err(e) => key.push_str(&format!(":sample={n}:{e}")),
        }
    }
    if effect == "stepgate" {
        if let Some(p) = spec.split_whitespace().find_map(|w| w.strip_prefix("pattern=")) {
            key.push_str(&format!(":pattern={p}"));
        }
    }
    if let Some(k) = &keyed {
        key.push_str(&format!(":key={k}"));
    }
    Ok(BuiltFx { dev, key, values, params, bypass, keyed, vocoder: is_vocoder(spec) })
}

/// The audio of a song sample as an impulse response for the convolution reverb.
fn load_ir(song: &Song, samples: &mut dyn SampleSource, name: &str) -> Result<dsp::convolution::Ir, String> {
    let b = samples.get(song, name).map_err(|e| format!("convolution sample={name}: {e}"))?;
    Ok(dsp::convolution::Ir { left: b.data.left().to_vec(), right: b.data.right().to_vec(), rate: crate::samples::SR as f64 })
}

/// Map a song onto a graph. `keep(id)`: the engine that will play the graph has device `id`
/// playing (`Engine::has_device`); an unchanged device with such an id is kept, not rebuilt.
pub fn map_song(song: &Song, ids: &mut Ids, samples: &mut dyn SampleSource, opts: &MapOptions, keep: &dyn Fn(DeviceId) -> bool) -> Result<Mapped, String> {
    let flat = music_model::pattern::flat(song)?;
    let song: &Song = &flat;
    song.need_tempo()?;
    let sr = opts.sample_rate;
    let mut spec = GraphSpec::new(sr, opts.max_block, song.tempo_map(sr));
    spec.master = MasterStage { gain_db: 0.0, ceiling_dbtp: None };
    let mut ss = SampleSongs::new(song);
    let mut set_values: Vec<(DeviceId, u32, f64)> = vec![];
    let soloed_out = solo_mutes(song, &opts.solo)?;
    // the lanes as they play: with the automation clips merged in
    let lanes = song.play_lanes();
    let mut names = IndexMap::new();
    for t in &song.tracks {
        names.insert(t.name.clone(), ids.node(&t.name));
    }
    // plugin key -> where it plays
    let mut plug_dev: HashMap<String, (engine::NodeId, DeviceId)> = HashMap::new();
    for t in &song.tracks {
        let id = names[&t.name];
        let mut n = NodeSpec::new(id.0, &t.name);
        n.volume_db = t.volume_db.v as f32;
        n.pan = t.pan.v as f32;
        n.mute = t.mute || soloed_out.contains(&t.name);
        n.polarity = t.polarity;
        n.stereo_sep = t.stereo_sep.v as f32;
        n.output = if t.kind == "return" || t.group.is_empty() {
            Output::Master
        } else {
            Output::Node(*names.get(&t.group).ok_or_else(|| format!("track {}: no group '{}'", t.name, t.group))?)
        };
        for (to, lv) in &t.sends {
            let to_id = *names.get(to).ok_or_else(|| format!("track {}: no return '{to}'", t.name))?;
            n.sends.push(SendSpec { to: to_id, level_db: lv.v as f32, // a muted track (or one soloed out) is silent on its sends too, so a pre-fader send
            // there is taken after the fader, where the mute is
            pre_fader: t.pre_sends.contains(to) && !n.mute });
        }
        // slot keys: everything that sets the device
        let mut keys: Vec<String> = vec![];
        let mut instrument: Option<(NotePlayer, String)> = None;
        let frozen = !t.frozen.is_empty();
        // (key, velocity) of the notes the track's instrument plays
        let mut played: Vec<(u8, f32)> = vec![];
        if t.kind == "track" && frozen {
            // a frozen track plays its render from bar 1; its clips, instrument and effects are not run
            let smp = samples.get(song, &t.frozen)?;
            let mut a = AudioClip::new(0, smp.data.clone());
            a.length = smp.data.frames() as u64;
            n.clips = Arc::new(ClipSet { audio: vec![a], ..ClipSet::default() });
        } else if t.kind == "track" {
            // a muted clip stays in the song and does not play
            let mine: Vec<&Clip> = song.clips.iter().filter(|c| c.track == t.name && !c.mute).collect();
            let mut set = ClipSet::default();
            let mut notes = vec![];
            for c in &mine {
                if c.is_note() {
                    notes.push(*c);
                } else if let Some(a) = audio_clip(song, c, samples, &mut ss, sr)? {
                    set.audio.push(a);
                }
            }
            if !t.instrument.is_empty() {
                set.notes = instrument_note_clips(song, t, &notes, song.instrument(&t.name).is_some_and(|p| p.is_builtin()), sr, &spec.tempo)?;
            } else if !notes.is_empty() && t.layer.is_empty() {
                let (progs, chan_prog, ncl, key) = note_clips(song, &notes, samples, &mut ss, sr)?;
                set.notes = ncl;
                instrument = Some((NotePlayer::new(progs, &chan_prog), format!("notes:{key}")));
            }
            if song.instrument(&t.name).is_some_and(|p| music_model::builtin::file_id(&p.id).is_some()) {
                played = set.notes.iter().flat_map(|c| c.notes.iter().map(|x| (x.key, x.velocity))).collect();
            }
            n.clips = Arc::new(set);
        }
        n.arp = music_model::layer::arp_of(t)?.filter(|_| !t.instrument.is_empty() && !frozen);
        // a plugin instrument (the song checks it is on a plain track)
        let plug_inst = if t.kind == "track" && !frozen { song.instrument(&t.name) } else { None };
        let chain: &[String] = if frozen { &[] } else { &t.fx };
        if let Some((_, k)) = &instrument {
            keys.push(k.clone());
        } else if let Some(p) = plug_inst.filter(|p| p.is_builtin()) {
            keys.push(crate::builtins::slot_key(song, p, samples));
        } else if let Some(p) = plug_inst {
            keys.push(crate::plugins::slot_key(p, opts.offline));
        }
        // the built-in effects are built here: a device's key comes from the device
        let mut built: Vec<Option<BuiltFx>> = vec![];
        for f in chain {
            match plugin_key_of(f).and_then(|k| song.plugins.get(k)) {
                Some(p) => {
                    keys.push(format!("{}:{}", crate::plugins::slot_key(p, opts.offline), f.ends_with(" bypass")));
                    built.push(None);
                }
                None => {
                    let b = build_fx(song, samples, f, sr, opts.max_block).map_err(|e| format!("track {} fx '{f}': {e}", t.name))?;
                    keys.push(b.key.clone());
                    built.push(Some(b));
                }
            }
        }
        // a track with a vocoder takes its side-chain as the modulator; it is ducked only when the depth is above 0 dB
        let vocoder = chain.iter().any(|f| is_vocoder(f));
        let duck = if !t.sidechain.is_empty() && !(vocoder && t.sc_num("depth_db") == 0.0) {
            let from = t.sc_from().unwrap_or_default();
            let key_id = *names.get(&from).ok_or_else(|| format!("track {}: sidechain from '{from}', which is not a track", t.name))?;
            let v = |k: &str| t.sc_num(k);
            keys.push(format!("duck:{from}:{}:{}:{}:{}", v("depth_db"), v("attack_ms"), v("release_ms"), opts.origin));
            Some((Duck::new(v("depth_db"), v("attack_ms"), v("release_ms"), opts.origin), key_id))
        } else {
            None
        };
        let dev_ids = ids.devices(id, &keys);
        // a plugin that takes a key from another track
        let key_node = |p: &music_model::song::PluginInst| -> Result<Option<engine::NodeId>, String> {
            if p.key_from.is_empty() {
                return Ok(None);
            }
            names.get(&p.key_from).copied().map(Some).ok_or_else(|| format!("track {}: plugin key from '{}', which is not a track", t.name, p.key_from))
        };
        let mut slot_i = 0;
        let slot = |dev: Box<dyn engine::device::Device>, slot_i: &mut usize| -> DeviceSlot {
            let (did, kept) = dev_ids[*slot_i];
            *slot_i += 1;
            if kept && keep(did) {
                DeviceSlot::keep(did.0)
            } else {
                DeviceSlot::boxed(did.0, dev)
            }
        };
        // the plugin instrument: (device id, its parameter ids)
        let mut inst_dev: Option<(DeviceId, Vec<u32>)> = None;
        if let Some((np, _)) = instrument {
            n.instrument = Some(slot(Box::new(np), &mut slot_i));
        } else if let Some(p) = plug_inst {
            let (did, kept) = dev_ids[slot_i];
            let s = if kept && keep(did) {
                slot_i += 1;
                // the playing device has the same plugin and state (a hosted plugin: and values)
                inst_dev = Some((did, ids.plugin_params.get(&did.0).cloned().unwrap_or_default()));
                let now = if p.is_builtin() { music_model::builtin::values(p) } else { crate::plugins::values(p) };
                changed_values(ids, did, now, &mut set_values);
                // an instrument file reads the zones of notes added since it was made
                if let Some(z) = ids.inst_zones.get(&did.0).and_then(|z| z.upgrade()) {
                    z.want(&played);
                }
                DeviceSlot::keep(did.0)
            } else {
                let (dev, pids) = if p.is_builtin() {
                    match crate::builtins::device_for(song, p, samples, sr, &crate::builtins::Plays { notes: &played, offline: opts.offline }) {
                        Ok(made) => {
                            let d = made.device;
                            let pids = d.params().iter().map(|q| q.id).collect();
                            ids.builtin_values.insert(did.0, music_model::builtin::values(p));
                            if let Some(z) = &made.zones {
                                ids.inst_zones.insert(did.0, Arc::downgrade(z));
                            }
                            for text in made.notes {
                                crate::plugins::note(format!("track {}: {text}", t.name));
                            }
                            (d, pids)
                        }
                        Err(e) => {
                            crate::plugins::note(format!("track {}: {} {e}; it plays silence", t.name, p.name));
                            (Box::new(crate::plugins::Silent { name: p.name.clone(), kind: engine::DeviceKind::Instrument }) as Box<dyn engine::device::Device>, vec![])
                        }
                    }
                } else {
                    ids.builtin_values.insert(did.0, crate::plugins::values(p));
                    let (dev, pids, base) = crate::plugins::device_as(song, &t.name, p, engine::DeviceKind::Instrument, opts.offline, Some(did));
                    ids.plugin_base.insert(did.0, base);
                    (dev, pids)
                };
                ids.plugin_params.insert(did.0, pids.clone());
                inst_dev = Some((did, pids));
                ids.plugin_takes_key.insert(did.0, dev.info().sidechain);
                slot(dev, &mut slot_i)
            };
            let mut s = s;
            if !p.is_builtin() {
                plug_dev.insert(p.key.clone(), (id, s.id));
            }
            if let Some(k) = key_node(p)? {
                if ids.plugin_takes_key.get(&s.id.0).copied().unwrap_or(false) {
                    s = s.sidechain(k, Tap::PreFader);
                } else {
                    crate::plugins::note(format!("track {}: {} has no side-chain input; its key is left out", t.name, p.name));
                }
            }
            n.instrument = Some(s);
        }
        let mut fx_dev: Vec<(DeviceId, Vec<engine::device::ParamInfo>)> = vec![];
        if !opts.offline {
            crate::taps::clear_track(&t.name);
        }
        // per chain place: the plugin parameter ids (None for a built-in effect)
        let mut fx_plug: Vec<Option<Vec<u32>>> = vec![];
        for (f, built) in chain.iter().zip(built) {
            if let Some(p) = plugin_key_of(f).and_then(|k| song.plugins.get(k)) {
                let (did, kept) = dev_ids[slot_i];
                let mut s = if kept && keep(did) {
                    slot_i += 1;
                    fx_plug.push(Some(ids.plugin_params.get(&did.0).cloned().unwrap_or_default()));
                    changed_values(ids, did, crate::plugins::values(p), &mut set_values);
                    DeviceSlot::keep(did.0)
                } else {
                    ids.builtin_values.insert(did.0, crate::plugins::values(p));
                    let (dev, pids, base) = crate::plugins::device_as(song, &t.name, p, engine::DeviceKind::Effect, opts.offline, Some(did));
                    ids.plugin_base.insert(did.0, base);
                    ids.plugin_params.insert(did.0, pids.clone());
                    fx_plug.push(Some(pids));
                    ids.plugin_takes_key.insert(did.0, dev.info().sidechain);
                    slot(dev, &mut slot_i)
                };
                plug_dev.insert(p.key.clone(), (id, s.id));
                if let Some(k) = key_node(p)? {
                    if ids.plugin_takes_key.get(&s.id.0).copied().unwrap_or(false) {
                        s = s.sidechain(k, Tap::PreFader);
                    } else {
                        crate::plugins::note(format!("track {}: {} has no side-chain input; its key is left out", t.name, p.name));
                    }
                }
                s.bypass = f.ends_with(" bypass");
                fx_dev.push((s.id, vec![]));
                n.inserts.push(s);
                continue;
            }
            let BuiltFx { dev, values, params, bypass, keyed, vocoder, .. } = built.expect("a built-in effect was built above");
            // the live engine's analysers are read by the editor (taps.rs)
            let row = if opts.offline { None } else { dev.tap() };
            let (did, kept) = dev_ids[slot_i];
            let fresh = !(kept && keep(did));
            if fresh {
                ids.builtin_values.insert(did.0, values);
            } else {
                // the playing device stays: it gets the values that changed
                changed_values(ids, did, values, &mut set_values);
            }
            let mut s = slot(dev, &mut slot_i);
            if !opts.offline {
                crate::taps::place(&t.name, fx_dev.len() + 1, did.0, if fresh { row } else { None });
            }
            s.bypass = bypass;
            if vocoder && !t.sidechain.is_empty() {
                let from = t.sc_from().unwrap_or_default();
                let key_id = *names.get(&from).ok_or_else(|| format!("track {}: sidechain from '{from}', which is not a track", t.name))?;
                s = s.sidechain(key_id, Tap::PreFader);
            }
            if let Some(k) = keyed {
                let key_id = *names.get(&k).ok_or_else(|| format!("track {}: effect key '{k}', which is not a track", t.name))?;
                s = s.sidechain(key_id, Tap::PreFader);
            }
            fx_dev.push((s.id, params));
            fx_plug.push(None);
            n.inserts.push(s);
        }
        if let Some((d, key_id)) = duck {
            n.inserts.push(slot(Box::new(d), &mut slot_i).sidechain(key_id, Tap::PreFader));
        }
        // automation
        for a in lanes.iter().filter(|a| a.track == t.name && (!frozen || a.fx.is_none())) {
            let c = curve(song, &song.lane_points(a), sr)?;
            match &a.fx {
                None => {
                    let target = match a.param.as_str() {
                        "volume_db" => Target::Volume,
                        "pan" => Target::Pan,
                        "polarity" => Target::Polarity,
                        "stereo_sep" => Target::StereoSep,
                        p if p.starts_with(music_model::song::SEND_PARAM) => {
                            let r = &p[music_model::song::SEND_PARAM.len()..];
                            let k = t.sends.get_index_of(r).ok_or_else(|| format!("automation {}.{p}: the track has no send to {r}", t.name))?;
                            Target::Send(k)
                        }
                        p => return Err(format!("automation {}.{p}: a track automates volume_db or pan, or an effect parameter", t.name)),
                    };
                    n.automation.push(Lane { target, curve: c });
                }
                Some(FxRef::Name(w)) if w == INSTRUMENT_FX => {
                    // a lane on the plugin instrument: the param is the parameter id
                    let Some((did, pids)) = &inst_dev else {
                        return Err(format!("automation {}.{}: the track has no plugin instrument", t.name, a.param));
                    };
                    let id: u32 = a.param.parse().map_err(|_| format!("automation {}.{}: a plugin lane names a parameter id", t.name, a.param))?;
                    // a plugin that is missing (silent) has no parameters: the lane has nothing to move
                    if pids.contains(&id) {
                        n.automation.push(Lane { target: Target::Param { device: *did, param: id }, curve: c });
                    } else if !pids.is_empty() {
                        crate::plugins::note(format!("track {}: the instrument plugin has no parameter {id}; its automation is left out", t.name));
                    }
                }
                Some(w) => {
                    let j = fx_index(&t.fx, w, &format!("automation {}.{}", t.name, a.param))?;
                    if let Some(pids) = &fx_plug[j] {
                        let id: u32 = a.param.parse().map_err(|_| format!("automation {}.{}: a plugin lane names a parameter id", t.name, a.param))?;
                        if pids.contains(&id) {
                            n.automation.push(Lane { target: Target::Param { device: fx_dev[j].0, param: id }, curve: c });
                        } else if !pids.is_empty() {
                            crate::plugins::note(format!("track {} fx {}: the plugin has no parameter {id}; its automation is left out", t.name, j + 1));
                        }
                        continue;
                    }
                    let (did, params) = &fx_dev[j];
                    let p = params.iter().find(|p| p.name == a.param).ok_or_else(|| format!("track {} fx {}: no parameter '{}' to automate", t.name, j + 1, a.param))?;
                    n.automation.push(Lane { target: Target::Param { device: *did, param: p.id }, curve: c });
                }
            }
        }
        spec.nodes.push(n);
    }
    spec.nodes.push(NodeSpec::master());
    // the strips that play a plugin's extra output (a frozen source runs no plugin: silence)
    for t in &song.tracks {
        let Some((plugin, bus)) = t.output_source() else { continue };
        let Some((node, device)) = plug_dev.get(&plugin).copied() else { continue };
        let id = names[&t.name];
        if let Some(n) = spec.nodes.iter_mut().find(|n| n.id == id) {
            n.bus_input = Some(engine::BusInput { node, device, bus: (bus - 1) as usize });
        }
    }
    // devices that are gone forget their values
    let live: std::collections::HashSet<u64> = ids.slots.values().flatten().map(|(_, d)| *d).collect();
    ids.builtin_values.retain(|d, _| live.contains(d));
    ids.plugin_base.retain(|d, _| live.contains(d));
    ids.inst_zones.retain(|d, _| live.contains(d));
    Ok(Mapped { spec, nodes: names, params: set_values })
}
