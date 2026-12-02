//! The key check of `measure` and of a render with stems. Three parts, each a line in the report
//! and a line under problems for whatever is wrong:
//!
//! - the notes written outside the key (`music_model::render_check::notes_outside`: from the
//!   clips, nothing is rendered);
//! - the samples the audio clips play, built as the clip plays them (its `pitch`, `transpose`
//!   and stretch, and a pattern's `t` marks): the root of a short sound, the pitch classes of a
//!   long one;
//! - the stems: what each track sounds like against the key of each section and against the
//!   notes written for it, and how far off concert pitch it sits.
//!
//! The stems are read with `analysis::tones`. Tones that glide count as no pitch class; an
//! overtone a fifth or a major third above a note of the key is not a note outside it
//! (`theory::unexplained`); a bar may still hold the notes and the key of the two bars before it,
//! so a reverb or delay tail over a chord or key change is not flagged. A track is only judged
//! where its sound has a clear pitch: drums and noise are found by what they measure, not by
//! their name.

use super::SongSamples;
use crate::analysis::tones::{mono_mix, tones, FRAME_S, TUNING_AGREES};
use crate::mapping::{clip_frames, clip_notes, SampleSongs};
use crate::samples::SR;
use indexmap::IndexMap;
use music_model::py;
use music_model::render_check::{notes_outside, plays_pitches, KeyCheck, KeyProblem};
use music_model::song::{Clip, Song, Track};
use music_model::theory::{best_shift, key_note, names_drum, note_name, outside_share, pc_names, scale_mask, strong_pcs, unexplained, unexplained_low, Pcs, CLEAR_PITCH, LOW_NOTE, OUT_OF_KEY};
use std::ops::Range;

/// A track is out of tune when its tones sit this many cents off concert pitch and agree on it.
/// A quarter of a semitone is heard against in-tune tracks; a chorus, a detuned unison or
/// vibrato spreads the tones and stays under `TUNE_AGREES`.
pub const TUNE_OFF: f64 = 25.0;
pub const TUNE_AGREES: f64 = 0.75;
/// A track does not play the notes written for it when this share of the energy of its tones is
/// on pitch classes the notes of the bar and of the two bars before it do not explain.
pub const NOT_WRITTEN: f64 = 0.3;
/// The sound is the written notes moved by one interval when that explains this much of it and
/// the notes as written explain less than half.
const SHIFT_FITS: f64 = 0.8;
/// The written notes are in the sound, with more beside them, when they hold this much of it.
const WRITTEN_HEARD: f64 = 0.15;
/// A bar counts when it holds this share of the energy of the track's loudest bar.
const BAR_FLOOR: f64 = 0.01;
/// A stem with a peak under this (-80 dBFS) is silent.
const STEM_FLOOR: f32 = 1e-4;
/// A bar may hold the notes and the key of this many bars before it.
const TAIL_BARS: usize = 2;
/// A shift is offered when it leaves less than this share outside the key.
const SHIFT_OFFERED: f64 = 0.1;
/// A pitch class is named when it holds this share of the energy.
const NAMED: f64 = 0.08;
/// Sounds up to this long are read by their root note; longer ones by their pitch classes.
const ONE_NOTE_S: f64 = 4.0;
/// How many samples and tracks a key line names before it counts the rest.
const SHOWN: usize = 12;

fn bars_text(a: i64, b: i64) -> String {
    if a == b {
        format!("bar {a}")
    } else {
        format!("bars {a}-{b}")
    }
}

/// `bars 1-8, 17-24` for runs of bars; runs that touch are one run.
fn spans_text(spans: &[(i64, i64)]) -> String {
    let mut sorted = spans.to_vec();
    sorted.sort();
    let mut runs: Vec<(i64, i64)> = vec![];
    for (a, b) in sorted {
        match runs.last_mut() {
            Some(last) if a <= last.1 + 1 => last.1 = last.1.max(b),
            _ => runs.push((a, b)),
        }
    }
    match runs.as_slice() {
        [(a, b)] => bars_text(*a, *b),
        _ => format!("bars {}", runs.iter().map(|(a, b)| if a == b { a.to_string() } else { format!("{a}-{b}") }).collect::<Vec<_>>().join(", ")),
    }
}

fn pct(x: f64) -> String {
    format!("{:.0}%", 100.0 * x)
}

fn semis(k: i64) -> String {
    format!("{} semitone{} {}", k.abs(), if k.abs() == 1 { "" } else { "s" }, if k > 0 { "higher" } else { "lower" })
}

fn names_of(mask: &[bool; 12]) -> String {
    pc_names(&(0..12).filter(|p| mask[*p]).collect::<Vec<_>>())
}

/// The pitch classes that hold a share worth naming, C first.
fn named(e: &Pcs) -> String {
    let mut v = strong_pcs(e, NAMED);
    v.sort();
    pc_names(&v)
}

fn union(a: &mut [bool; 12], b: &[bool; 12]) {
    for i in 0..12 {
        a[i] |= b[i];
    }
}

fn total(e: &Pcs) -> f64 {
    e.iter().sum()
}

/// What plays a track's notes or audio: it decides what the fix is.
#[derive(Clone, Debug, PartialEq)]
enum Source {
    /// A hosted plugin instrument.
    Plugin,
    /// The built-in synth.
    Synth,
    /// The built-in sampler, or note clips that play a sample: the sample's name.
    Sample(String),
    /// Audio clips, or a drum sampler's pads.
    Audio,
}

fn source_of(s: &Song, t: &Track, note_sample: Option<&str>) -> Source {
    match s.instrument(&t.name) {
        Some(p) if p.id == "builtin:synth" => Source::Synth,
        Some(p) if p.id == "builtin:sampler" => Source::Sample(p.samples.first().cloned().unwrap_or_default()),
        Some(p) if p.id == "builtin:drums" => Source::Audio,
        Some(_) => Source::Plugin,
        None => match note_sample {
            Some(n) => Source::Sample(n.to_string()),
            None => Source::Audio,
        },
    }
}

/// What is written for one track, per bar of the render.
struct Written {
    /// How much of each pitch class the notes put in the bar (frames times velocity).
    pcs: Vec<Pcs>,
    /// Pitch classes of notes that end shortly before the render or run into it.
    before: [bool; 12],
    /// The pitch classes of the notes that sound under `LOW_NOTE`, per bar and before the render.
    low: Vec<[bool; 12]>,
    low_before: [bool; 12],
    /// Any note at all.
    any: bool,
    /// A clip with a pitch bend curve covers the bar: what sounds is not the notes as written.
    bent: Vec<bool>,
    /// The key of a clip of the track that names its own key.
    key: Vec<Option<String>>,
    /// The sample the track's note clips play, when they play one.
    sample: Option<String>,
    /// The first bar of an audio clip on the track.
    audio_at: Option<i64>,
}

/// The whole octaves (in semitones) the track's plugin preset sounds away from the notes written,
/// from its kept sound test; 0 when it has none.
fn octaves_off(s: &Song, t: &Track) -> i64 {
    let Some(p) = s.instrument(&t.name).filter(|p| !p.id.starts_with("builtin:")) else { return 0 };
    match crate::plugins::kept_sound(&p.id, (!p.preset.is_empty()).then_some(p.preset.as_str())) {
        Some(f) if f.pitch == "follows" && f.off_semis % 12 == 0 => f.off_semis,
        _ => 0,
    }
}

/// The bar of the render (from 0) that holds frame `f`.
fn bar_of(starts: &[usize], f: i64) -> usize {
    starts.partition_point(|s| (*s as i64) <= f).saturating_sub(1)
}

fn written_for(s: &Song, t: &Track, first: i64, starts: &[usize]) -> Result<Written, String> {
    let sr = SR as f64;
    let octaves = octaves_off(s, t);
    let nb = starts.len() - 1;
    let from = (s.bar_time(first as f64) * sr).round() as i64;
    let end = starts[nb] as i64;
    let tail = (TAIL_BARS * (starts[1] - starts[0])) as i64;
    let mut w = Written { pcs: vec![[0.0; 12]; nb], before: [false; 12], low: vec![[false; 12]; nb], low_before: [false; 12], any: false, bent: vec![false; nb], key: vec![None; nb], sample: None, audio_at: None };
    // the track's own clips, and the note clips of the layer tracks that send it their notes
    let mut sources: Vec<(&Clip, Option<music_model::layer::Link>)> = s.clips.iter().filter(|c| c.track == t.name && !c.mute).map(|c| (c, None)).collect();
    for l in s.tracks.iter().filter(|x| !x.layer.is_empty() && !x.mute) {
        for link in music_model::layer::links(l)?.into_iter().filter(|k| k.track == t.name) {
            sources.extend(s.clips.iter().filter(|c| c.track == l.name && !c.mute && c.is_note()).map(|c| (c, Some(link.clone()))));
        }
    }
    for (c, link) in sources {
        let (c0, c1) = clip_frames(s, c, sr);
        let (a, b) = (c0 - from, c1 - from);
        if c1 <= c0 || a >= end || b <= -tail {
            continue;
        }
        let bars = bar_of(starts, a.max(0))..=bar_of(starts, (b - 1).clamp(0, end - 1));
        if b > 0 && !c.key.is_empty() {
            for i in bars.clone() {
                w.key[i] = Some(c.key.clone());
            }
        }
        if !c.is_note() {
            if b > 0 && w.audio_at.is_none() {
                w.audio_at = Some(c.bars[0]);
            }
            continue;
        }
        if b > 0 && !c.bend.is_empty() {
            for i in bars {
                w.bent[i] = true;
            }
        }
        if !c.sample.is_empty() && w.sample.is_none() {
            w.sample = Some(c.sample.clone());
        }
        let mut notes = clip_notes(s, c, (c1 - c0) as u64, sr)?;
        if let Some(l) = &link {
            notes.retain(|n| l.accepts(n.key, n.vel));
        }
        for n in notes {
            let (n0, n1) = (a + n.start as i64, a + (n.start + n.len) as i64);
            let pc = (n.key % 12) as usize;
            let low = (n.key as i64) + octaves < LOW_NOTE;
            w.any = true;
            if n0 < 0 && n1 > -tail {
                w.before[pc] = true;
                w.low_before[pc] |= low;
            }
            if n1 <= 0 || n0 >= end {
                continue;
            }
            for i in bar_of(starts, n0.max(0))..=bar_of(starts, (n1 - 1).min(end - 1)) {
                let over = n1.min(starts[i + 1] as i64) - n0.max(starts[i] as i64);
                w.pcs[i][pc] += over.max(0) as f64 * n.vel as f64;
                w.low[i][pc] |= low && over > 0;
            }
        }
    }
    Ok(w)
}

/// What a run of bars with one key and one section sounds like.
#[derive(Clone, Debug, Default)]
struct Stretch {
    bars: (i64, i64),
    key: String,
    /// Energy of everything, of the steady tones and of the held ones.
    all: f64,
    tones: f64,
    held: f64,
    heard: Pcs,
    /// Energy of the tones outside the key and the written notes.
    out: Pcs,
    /// The tones of the bars that have written notes, what the notes do not explain of them, and
    /// what they would not explain moved by -6..=6 semitones.
    cmp: f64,
    cmp_heard: Pcs,
    unwritten: f64,
    moved: [f64; 13],
    on_written: f64,
    written: [bool; 12],
    cents: f64,
    agree: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    NotWritten,
    OutOfKey,
    OutOfTune,
}

impl Stretch {
    fn clear(&self, by_held: bool) -> bool {
        self.all > 0.0 && (if by_held { self.held } else { self.tones }) / self.all >= CLEAR_PITCH
    }
    fn out_share(&self) -> f64 {
        if self.tones > 0.0 { total(&self.out) / self.tones } else { 0.0 }
    }
    fn unwritten_share(&self) -> f64 {
        // only when most of the sound is in bars that have notes to hold it against
        if self.cmp > 0.5 * self.tones && self.cmp > 0.0 { self.unwritten / self.cmp } else { 0.0 }
    }
    fn off_tune(&self) -> bool {
        self.agree >= TUNE_AGREES && self.cents.abs() >= TUNE_OFF
    }
    /// The interval that turns the written notes into the sound, when one does.
    fn shift(&self) -> Option<i64> {
        let fits = |k: i64| 1.0 - self.moved[(k + 6) as usize] / self.cmp;
        let mut best = (0i64, f64::NEG_INFINITY);
        for k in [-1i64, 1, -2, 2, -3, 3, -4, 4, -5, 5, -6, 6] {
            if fits(k) > best.1 + 1e-9 {
                best = (k, fits(k));
            }
        }
        (best.1 >= SHIFT_FITS && fits(0) < 0.5).then_some(best.0)
    }
}

/// The stretches of one track's stem: runs of bars that share a section and a key.
fn stretches(s: &Song, stem: &[Vec<f32>; 2], w: &Written, compare: bool, first: i64, starts: &[usize]) -> Result<Vec<Stretch>, String> {
    let sr = SR as f64;
    let nb = starts.len() - 1;
    let tn = tones(&mono_mix(&stem[0], &stem[1]), sr);
    // a bar's frames end half a frame before the next bar: none of them reaches into its first note
    let fr: Vec<Range<usize>> = (0..nb)
        .map(|i| {
            let (t0, t1) = (starts[i] as f64 / sr, starts[i + 1] as f64 / sr);
            tn.frames_in(t0, (t1 - FRAME_S / 2.0).max(t0))
        })
        .collect();
    let energy: Vec<f64> = fr.iter().map(|r| tn.total[r.clone()].iter().sum()).collect();
    let top = energy.iter().copied().fold(0.0, f64::max);
    let key_at = |i: usize| -> &str { w.key[i].as_deref().unwrap_or_else(|| s.key_at_bar(first + i as i64)) };
    let section_at = |i: usize| s.info.sections.iter().position(|x| x.bars[0] <= first + i as i64 && first + i as i64 <= x.bars[1]);
    let mut scales: Vec<Option<[bool; 12]>> = vec![];
    for i in 0..nb {
        scales.push(if key_at(i).is_empty() { None } else { Some(scale_mask(key_at(i))?) });
    }
    // the keys of the bars just before the render: a tail from there is still theirs
    let mut before_scale = [false; 12];
    for b in (first - TAIL_BARS as i64).max(1)..first {
        if !s.key_at_bar(b).is_empty() {
            union(&mut before_scale, &scale_mask(s.key_at_bar(b))?);
        }
    }
    let mut out: Vec<Stretch> = vec![];
    let mut i = 0;
    while i < nb {
        let mut j = i;
        while j + 1 < nb && key_at(j + 1) == key_at(i) && section_at(j + 1) == section_at(i) {
            j += 1;
        }
        let (cents, agree) = tn.tuning(&(fr[i].start..fr[j].end));
        let off = if agree >= TUNING_AGREES { cents } else { 0.0 };
        let mut st = Stretch { bars: (first + i as i64, first + j as i64), key: key_at(i).to_string(), cents, agree, ..Stretch::default() };
        for b in i..=j {
            let Some(scale) = scales[b] else { continue };
            if top <= 0.0 || energy[b] < BAR_FLOOR * top || w.bent[b] {
                continue;
            }
            let h = tn.read_at(&fr[b], off);
            let mut in_key = scale;
            let mut notes = [false; 12];
            let mut low = [false; 12];
            for k in b.saturating_sub(TAIL_BARS)..=b {
                if let Some(m) = &scales[k] {
                    union(&mut in_key, m);
                }
                for pc in 0..12 {
                    notes[pc] |= w.pcs[k][pc] > 0.0;
                }
                union(&mut low, &w.low[k]);
            }
            if b < TAIL_BARS {
                union(&mut in_key, &before_scale);
                union(&mut notes, &w.before);
                union(&mut low, &w.low_before);
            }
            if !compare {
                low = [false; 12];
            }
            let has_notes = notes.iter().any(|x| *x);
            st.all += h.total;
            st.tones += h.pitched();
            st.held += h.held;
            let mut allowed = in_key;
            if compare {
                union(&mut allowed, &notes);
            }
            let un = unexplained_low(&h.pcs, &allowed, &low);
            for pc in 0..12 {
                st.heard[pc] += h.pcs[pc];
                st.out[pc] += un[pc];
            }
            if compare && has_notes {
                st.cmp += h.pitched();
                st.unwritten += total(&unexplained_low(&h.pcs, &notes, &low));
                for k in -6i64..=6 {
                    let (mut moved, mut moved_low) = ([false; 12], [false; 12]);
                    for pc in 0..12 {
                        let to = (pc as i64 + k).rem_euclid(12) as usize;
                        moved[to] = notes[pc];
                        moved_low[to] = low[pc];
                    }
                    st.moved[(k + 6) as usize] += total(&unexplained_low(&h.pcs, &moved, &moved_low));
                }
                for pc in 0..12 {
                    st.cmp_heard[pc] += h.pcs[pc];
                    if notes[pc] {
                        st.on_written += h.pcs[pc];
                    }
                    st.written[pc] |= w.pcs[b][pc] > 0.0;
                }
            }
        }
        out.push(st);
        i = j + 1;
    }
    Ok(out)
}

/// What to do about a track that sounds other notes than the key or the notes written.
fn fix_notes(src: &Source, track: &str, bar: i64, shift: Option<i64>) -> String {
    let moved = shift.map(|k| format!(" or write the notes {} (roll {track} {bar} transpose all pitch={})", semis(-k), -k)).unwrap_or_default();
    match src {
        Source::Plugin => format!("choose another preset, or turn off the transpose, chord or sequence in the plugin{moved}"),
        Source::Synth => format!("check the pitch of the synth's oscillators{moved}"),
        Source::Sample(n) if n.is_empty() => format!("use another sample{moved}"),
        Source::Sample(n) => format!("{} does not sound the note it is read as: use another sample{moved}", n),
        Source::Audio => match shift {
            Some(k) => format!("transpose the clips (clip set {track} {bar} transpose={k}) or use another sample"),
            None => "use another sample, or cut the part that is out of key".to_string(),
        },
    }
}

fn fix_tune(src: &Source, track: &str, bar: i64, cents: f64) -> String {
    match src {
        Source::Plugin => "set the plugin's tuning to concert pitch (440 Hz, fine tune 0) or choose another preset".to_string(),
        Source::Synth => "set the synth's fine tune to 0".to_string(),
        Source::Sample(n) if !n.is_empty() => format!("tune the sample (add the edit tune <note> to {n}) or use another one"),
        _ => format!("clip set {track} {bar} transpose={} on its clips, or use another sample", py::g(py::round(-cents / 100.0, 2))),
    }
}

/// What to do about a track that has notes and renders silent.
fn fix_silent(s: &Song, t: &Track, src: &Source) -> String {
    match src {
        Source::Plugin => {
            let p = s.instrument(&t.name);
            let (name, preset, state) = p.map(|p| (p.name.as_str(), p.preset.as_str(), p.state.as_str())).unwrap_or(("", "", ""));
            if !preset.is_empty() {
                format!(
                    "the preset is silent on these notes or did not load: check that the notes are in its range (instruments {} lists the notes it plays), test it (plugins \"{name}\" test \"{preset}\") or choose another sound",
                    preset.rsplit('/').next().and_then(|x| x.split(" - ").next()).unwrap_or(preset).to_lowercase()
                )
            } else if !state.is_empty() {
                format!("{name} is silent on these notes with the sound it has loaded: check that the notes are in its range (instruments <words> lists the notes each sound plays) or choose another sound")
            } else {
                format!("{name} is silent as it is: choose a preset for it or another instrument (instruments <words>)")
            }
        }
        Source::Synth => "check the synth's oscillator levels and its filter".to_string(),
        Source::Sample(n) if !n.is_empty() => format!("{n} is silent on these notes: use another sample"),
        Source::Sample(_) => "its sampler has no sample: give it one".to_string(),
        Source::Audio => "check that the drum instrument's pads have samples on the notes written".to_string(),
    }
}

/// The track's fader, or a group it is in, is automated or muted: silence may be meant.
fn turned_down(s: &Song, t: &Track) -> bool {
    let mut name = t.name.clone();
    for _ in 0..=s.tracks.len() {
        let Ok(x) = s.track(&name) else { break };
        if x.mute || s.automation.iter().any(|a| a.track == x.name && a.fx.is_none()) || s.automation_clips.iter().any(|a| a.track == x.name && a.fx.is_none()) {
            return true;
        }
        if x.group.is_empty() {
            break;
        }
        name = x.group.clone();
    }
    false
}

/// The key lines and the key problems of a render of bars first..=last. `s` has no pattern clips
/// (`pattern::flat`); `starts` are the frames where bars first..=last+1 start in the stems.
pub fn key_check(s: &Song, first: i64, last: i64, stems: &IndexMap<String, [Vec<f32>; 2]>, starts: &[usize], samples: &mut dyn SongSamples) -> Result<KeyCheck, String> {
    let mut k = KeyCheck { first, last, checked: true, ..KeyCheck::default() };
    if s.info.key.is_empty() && s.info.sections.iter().all(|x| x.key.is_empty()) {
        k.lines.push("key: not checked, the song has no key".into());
        return Ok(k);
    }
    let mut problems: Vec<KeyProblem> = vec![];
    let mut problem = |track: &str, line: String| problems.push(KeyProblem { track: track.to_string(), line });

    // ---- the notes as written
    let outside = notes_outside(s, first, last);
    let notes_line = if outside.is_empty() {
        "notes outside the key: none".to_string()
    } else {
        format!("notes outside the key: {}", outside.iter().map(|o| format!("{} {} ({})", o.track, o.count, bars_text(o.bars[0], o.bars[1]))).collect::<Vec<_>>().join(", "))
    };
    for o in &outside {
        problem(&o.track, o.line());
    }

    // ---- the samples the audio clips play
    let sr = SR as f64;
    let timing = s.timing();
    let mut ss = SampleSongs::new(s);
    let mut seen: IndexMap<(String, String), String> = IndexMap::new();
    for c in &s.clips {
        let want = s.clip_key(c);
        if c.is_note() || c.sample.is_empty() || c.mute || want.is_empty() || !(first <= c.bars[0] && c.bars[0] <= last) {
            continue;
        }
        let name = s.clip_build_name(&timing, c);
        if seen.contains_key(&(name.clone(), want.to_string())) {
            continue;
        }
        let t = s.track(&c.track)?;
        if t.mute {
            continue;
        }
        let leaf = s.sample(&c.sample)?.from.rsplit('/').next().unwrap_or("").to_string();
        let drum = names_drum(&[&c.track, &t.group, &c.sample, &leaf]);
        let built = samples.get(ss.for_clip(c), &name)?;
        let secs = built.data.frames() as f64 / sr;
        if secs < 0.09 {
            continue;
        }
        // the sample as the clip plays it
        let mut shown = c.sample.clone();
        if c.pitched() {
            shown += &format!(" pitch {}", py::g(c.pitch.v));
        }
        if c.transposed() {
            shown += &format!(" transpose {}", py::g(c.transpose.v));
        }
        if want != s.info.key {
            shown += &format!(" in {want}");
        }
        let heard = tones(&mono_mix(built.data.left(), built.data.right()), sr).read_all();
        let place = bars_text(c.bars[0], c.bars[0]);
        let status = if secs <= ONE_NOTE_S {
            // a drum by its name is only checked when it holds a clear, steady note (an 808, a tom)
            if drum && !(heard.total > 0.0 && heard.held / heard.total >= CLEAR_PITCH) {
                continue;
            }
            match samples.root(ss.for_clip(c), &name)? {
                None if drum => continue,
                None => "no pitch read".to_string(),
                Some(root) => {
                    let found = note_name(Some(root), true);
                    let fix = key_note(Some(root), want)?;
                    if fix.is_empty() {
                        found
                    } else {
                        let kind = if fix.starts_with("not in") { "out of key" } else { "out of tune" };
                        problem(
                            &c.track,
                            format!(
                                "{kind}: {place}: {}: {shown} measures {found}: {fix}; add that to the clip (clip set {} {} transpose=) or to the sample's pitch edit, or use another sample",
                                c.track, c.track, c.bars[0]
                            ),
                        );
                        format!("{found} OUT")
                    }
                }
            }
        } else if heard.total <= 0.0 || heard.pitched() / heard.total < CLEAR_PITCH {
            if drum {
                continue;
            }
            "no clear pitch".to_string()
        } else {
            let scale = scale_mask(want)?;
            let out = outside_share(&heard.pcs, &scale);
            let mut bad = false;
            if out >= OUT_OF_KEY {
                let wrong = unexplained(&heard.pcs, &scale);
                let (shift, left) = best_shift(&heard.pcs, &scale);
                let offer = if left < SHIFT_OFFERED {
                    format!("it fits the key {} (clip set {} {} transpose={})", semis(shift), c.track, c.bars[0], py::g(py::round(c.transpose.v + shift as f64, 2)))
                } else {
                    "cut the part that is out of key".to_string()
                };
                problem(&c.track, format!("out of key: {place}: {}: {shown} holds {}, not in {want} ({} of its tones): {offer}, or use another sample", c.track, named(&wrong), pct(out)));
                bad = true;
            }
            if heard.agree >= TUNE_AGREES && heard.cents.abs() >= TUNE_OFF {
                problem(
                    &c.track,
                    format!(
                        "out of tune: {place}: {}: {shown} is {:.0} cents {}: clip set {} {} transpose={}, or use another sample",
                        c.track,
                        heard.cents.abs(),
                        if heard.cents > 0.0 { "sharp" } else { "flat" },
                        c.track,
                        c.bars[0],
                        py::g(py::round(c.transpose.v - heard.cents / 100.0, 2))
                    ),
                );
                bad = true;
            }
            format!("holds {}{}", named(&heard.pcs), if bad { " OUT" } else { "" })
        };
        seen.insert((name, want.to_string()), format!("{shown} {status}"));
    }
    if !seen.is_empty() {
        let shown: Vec<&str> = seen.values().take(SHOWN).map(String::as_str).collect();
        k.lines.push(format!("key of the samples: {}{}", shown.join(", "), if seen.len() > SHOWN { format!(" (+{} more)", seen.len() - SHOWN) } else { String::new() }));
    }
    k.lines.push(notes_line);

    // ---- the stems
    let mut rows: Vec<String> = vec![];
    for t in s.tracks.iter().filter(|t| t.kind == "track" && !t.mute) {
        let Some(stem) = stems.get(&t.name) else { continue };
        let w = written_for(s, t, first, starts)?;
        if stem[0].iter().chain(stem[1].iter()).fold(0f32, |m, v| m.max(v.abs())) < STEM_FLOOR {
            // notes and no sound at all: the instrument is silent or did not load. A track that
            // is turned down by its group or by automation is left alone.
            let with_notes: Vec<(i64, i64)> = w.pcs.iter().enumerate().filter(|(_, p)| total(p) > 0.0).map(|(i, _)| (first + i as i64, first + i as i64)).collect();
            if !with_notes.is_empty() && !turned_down(s, t) {
                let line = format!("no sound: {}: {}: it has notes and the render is silent; {}", spans_text(&with_notes), t.name, fix_silent(s, t, &source_of(s, t, w.sample.as_deref())));
                problem(&t.name, line);
                rows.push(format!("{} SILENT", t.name));
            }
            continue;
        }
        // notes that are pitches: the sound is held against them, and a short note is enough.
        // Audio and drums are only judged where a tone is held.
        let compare = w.any && plays_pitches(s, &t.name);
        let src = source_of(s, t, w.sample.as_deref().filter(|_| compare));
        let found = stretches(s, stem, &w, compare, first, starts)?;
        let mut flagged: Vec<(Kind, &Stretch)> = vec![];
        let mut clear = false;
        for st in found.iter().filter(|st| st.clear(!compare)) {
            clear = true;
            if st.unwritten_share() >= NOT_WRITTEN {
                flagged.push((Kind::NotWritten, st));
            } else if st.out_share() >= OUT_OF_KEY {
                flagged.push((Kind::OutOfKey, st));
            }
            if st.off_tune() {
                flagged.push((Kind::OutOfTune, st));
            }
        }
        for kind in [Kind::NotWritten, Kind::OutOfKey, Kind::OutOfTune] {
            let of: Vec<&Stretch> = flagged.iter().filter(|(x, _)| *x == kind).map(|(_, st)| *st).collect();
            if of.is_empty() {
                continue;
            }
            let place = spans_text(&of.iter().map(|st| st.bars).collect::<Vec<_>>());
            // the stretch with the most sound says what is heard
            let st = of.iter().copied().max_by(|a, b| a.tones.partial_cmp(&b.tones).unwrap_or(std::cmp::Ordering::Equal)).unwrap();
            let bar = if src == Source::Audio { w.audio_at.unwrap_or(st.bars.0) } else { st.bars.0 };
            let line = match kind {
                Kind::NotWritten => {
                    let shift = st.shift();
                    let what = match shift {
                        Some(sh) => format!("it sounds {} than written", semis(sh)),
                        None if st.on_written / st.cmp >= WRITTEN_HEARD => "it plays more notes than written".to_string(),
                        None => "it plays other notes than written".to_string(),
                    };
                    let key = if st.out_share() >= OUT_OF_KEY { format!(", and {} of it is outside {}", pct(st.out_share()), st.key) } else { String::new() };
                    format!(
                        "not the notes written: {place}: {}: written {}, heard {}: {what}{key}; {}",
                        t.name,
                        names_of(&st.written),
                        named(&st.cmp_heard),
                        fix_notes(&src, &t.name, bar, shift)
                    )
                }
                Kind::OutOfKey => {
                    let (shift, left) = best_shift(&st.heard, &scale_mask(&st.key)?);
                    let shift = (left < SHIFT_OFFERED).then_some(shift);
                    let fits = shift.map(|sh| format!("; it fits the key {}", semis(sh))).unwrap_or_default();
                    format!(
                        "out of key: {place}: {}: it sounds {}, not in {} ({} of its tones){fits}; {}",
                        t.name,
                        named(&st.out),
                        st.key,
                        pct(st.out_share()),
                        fix_notes(&src, &t.name, bar, shift)
                    )
                }
                Kind::OutOfTune => format!(
                    "out of tune: {place}: {}: {:.0} cents {}; {}",
                    t.name,
                    st.cents.abs(),
                    if st.cents > 0.0 { "sharp" } else { "flat" },
                    fix_tune(&src, &t.name, bar, st.cents)
                ),
            };
            problem(&t.name, line);
        }
        rows.push(if !flagged.is_empty() {
            format!("{} OUT ({})", t.name, spans_text(&flagged.iter().map(|(_, st)| st.bars).collect::<Vec<_>>()))
        } else if clear {
            format!("{} in key", t.name)
        } else {
            format!("{} no clear pitch", t.name)
        });
    }
    if !rows.is_empty() {
        k.lines.push(format!("key of the stems: {}", rows.join(", ")));
    }
    k.problems = problems;
    Ok(k)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::tones::testing::{echo, kick, noise, note, saw, sweep};
    use crate::measure::{ChromaKey, KeySource};
    use crate::samples::{Built, SampleSource};
    use engine::clip::AudioData;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// Samples by the name they build under: their sound, and the root note they are read as.
    #[derive(Default)]
    struct Fake(HashMap<String, (Vec<f32>, Option<f64>)>);

    impl Fake {
        fn with(mut self, name: &str, x: Vec<f32>, root: Option<f64>) -> Fake {
            self.0.insert(name.to_string(), (x, root));
            self
        }
    }

    impl SampleSource for Fake {
        fn get(&mut self, _: &Song, name: &str) -> Result<Arc<Built>, String> {
            let (x, _) = self.0.get(name).ok_or(format!("no sample {name}"))?;
            Ok(Arc::new(Built { data: Arc::new(AudioData::stereo(x.clone(), x.clone())), slices: vec![] }))
        }
        fn root(&mut self, _: &Song, name: &str) -> Result<Option<f64>, String> {
            Ok(self.0.get(name).ok_or(format!("no sample {name}"))?.1)
        }
    }

    impl KeySource for Fake {
        fn chroma_key(&mut self, _: &Song, _: &str) -> Result<ChromaKey, String> {
            Ok(ChromaKey { pc: None, mode: "minor".into(), corr: 0.0 })
        }
    }

    /// 120 bpm: a bar is 2 s.
    const BAR: usize = 96000;
    const HEAD: &str = "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 8\n";
    const PLUGIN: &str = "\n[plugins.s1]\nname = \"Test sine\"\nid = \"vst3:internal:sine\"\nformat = \"vst3\"\n";

    fn plugin_track(name: &str) -> String {
        format!("\n[[tracks]]\nname = \"{name}\"\ninstrument = \"s1\"\n")
    }

    fn note_clip(track: &str, a: i64, b: i64, notes: &str) -> String {
        format!("\n[[clips]]\ntrack = \"{track}\"\nbars = [{a}, {b}]\nsample = \"\"\nnotes = \"{notes}\"\n")
    }

    fn audio_clip(track: &str, a: i64, b: i64, sample: &str, more: &str) -> String {
        format!("\n[[clips]]\ntrack = \"{track}\"\nbars = [{a}, {b}]\nsample = \"{sample}\"\n{more}\n")
    }

    fn run(text: &str, bars: i64, stems: Vec<(&str, Vec<f32>)>, mut samples: Fake) -> KeyCheck {
        let song = Song::loads(text, None).unwrap_or_else(|e| panic!("{e}"));
        let flat = music_model::pattern::flat(&song).unwrap();
        let n = bars as usize * BAR;
        let stems: IndexMap<String, [Vec<f32>; 2]> = stems
            .into_iter()
            .map(|(name, mut x)| {
                x.resize(n, 0.0);
                (name.to_string(), [x.clone(), x])
            })
            .collect();
        let starts: Vec<usize> = (0..=bars as usize).map(|i| i * BAR).collect();
        key_check(&flat, 1, bars, &stems, &starts, &mut samples).unwrap_or_else(|e| panic!("{e}"))
    }

    /// One held note a bar, with strong overtones.
    fn bars_of(notes: &[f64]) -> Vec<f32> {
        let mut x = vec![];
        for (i, m) in notes.iter().enumerate() {
            note(&mut x, i as f64 * 2.0, 1.9, *m, &saw(8), 0.2, 0.0);
        }
        x
    }

    fn lines_of(k: &KeyCheck) -> String {
        format!("{}\n{}", k.lines.join("\n"), k.problems.iter().map(|p| p.line.as_str()).collect::<Vec<_>>().join("\n"))
    }

    const C_EB_G_C: &str = "1 . . . | 3 . . . | 5 . . . | 1 . . .";

    #[test]
    fn a_track_that_plays_its_notes_with_overtones_and_an_echo_is_in_key() {
        let text = format!("{HEAD}{PLUGIN}{}{}", plugin_track("lead"), note_clip("lead", 1, 4, C_EB_G_C));
        // a feedback echo carries each note well into the next bar, over the change of note
        let x = echo(&bars_of(&[48.0, 51.0, 55.0, 48.0]), 0.75, 0.6, 0.0);
        let k = run(&text, 4, vec![("lead", x)], Fake::default());
        assert!(k.problems.is_empty(), "{}", lines_of(&k));
        assert!(k.lines.contains(&"key of the stems: lead in key".to_string()), "{}", lines_of(&k));
        assert!(k.lines.contains(&"notes outside the key: none".to_string()), "{}", lines_of(&k));
    }

    #[test]
    fn a_track_with_notes_and_no_sound_is_a_problem_and_one_turned_down_is_not() {
        let text = format!("{HEAD}{PLUGIN}{}{}", plugin_track("lead"), note_clip("lead", 2, 3, "1 . . . | 3 . . ."));
        let k = run(&text, 4, vec![("lead", vec![])], Fake::default());
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        assert_eq!(k.problems[0].track, "lead");
        assert_eq!(
            k.problems[0].line,
            "no sound: bars 2-3: lead: it has notes and the render is silent; Test sine is silent as it is: choose a preset for it or another instrument (instruments <words>)"
        );
        assert!(k.lines.contains(&"key of the stems: lead SILENT".to_string()), "{}", lines_of(&k));
        // muted by its group, or with its fader automated: silence may be meant
        let grouped = format!("{HEAD}{PLUGIN}
[[tracks]]
name = \"g\"
kind = \"group\"
mute = true

[[tracks]]
name = \"lead\"
instrument = \"s1\"
group = \"g\"
{}", note_clip("lead", 2, 3, "1 . . . | 3 . . ."));
        let k = run(&grouped, 4, vec![("lead", vec![])], Fake::default());
        assert!(k.problems.is_empty(), "{}", lines_of(&k));
    }

    #[test]
    fn a_silent_plugin_with_a_sound_loaded_is_not_told_to_choose_a_preset() {
        let fix = |extra: &str| {
            let plugin = format!("\n[plugins.s1]\nname = \"Test sine\"\nid = \"vst3:internal:sine\"\nformat = \"vst3\"\n{extra}");
            let text = format!("{HEAD}{plugin}{}{}", plugin_track("lead"), note_clip("lead", 2, 3, "1 . . . | 3 . . ."));
            let k = run(&text, 4, vec![("lead", vec![])], Fake::default());
            assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
            k.problems[0].line.split_once("; ").unwrap().1.to_string()
        };
        // a factory preset: its range, by the words before its articulation
        assert_eq!(
            fix("state = \"s1.0123abcd.state\"\npreset = \"Discover Percussion/Timpani - Short Hits\"\n"),
            "the preset is silent on these notes or did not load: check that the notes are in its range (instruments timpani lists the notes it plays), test it (plugins \"Test sine\" test \"Discover Percussion/Timpani - Short Hits\") or choose another sound"
        );
        // a state of its own, with no preset named
        assert_eq!(
            fix("state = \"s1.0123abcd.state\"\n"),
            "Test sine is silent on these notes with the sound it has loaded: check that the notes are in its range (instruments <words> lists the notes each sound plays) or choose another sound"
        );
    }

    #[test]
    fn a_low_note_with_a_weak_fundamental_is_the_note_written() {
        // a cello's low C: most of its energy is on the third harmonic, a G
        let weak = [0.0, 0.35, 1.0, 0.3, 0.4, 0.2];
        let mut x = vec![];
        for i in 0..4 {
            note(&mut x, i as f64 * 2.0, 1.9, 36.0, &weak, 0.2, 0.0);
        }
        let low = format!("{HEAD}{PLUGIN}{}{}", plugin_track("cello"), note_clip("cello", 1, 4, "1 . . . | 1 . . . | 1 . . . | 1 . . ."));
        let k = run(&low, 4, vec![("cello", x.clone())], Fake::default());
        assert!(k.problems.is_empty(), "{}", lines_of(&k));
        assert!(k.lines.contains(&"key of the stems: cello in key".to_string()), "{}", lines_of(&k));
        // the same sound for a note written two octaves up is a C with a louder G beside it
        let mid = format!("{low}octave = 3
");
        let k = run(&mid, 4, vec![("cello", x)], Fake::default());
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        assert!(k.problems[0].line.starts_with("not the notes written: bars 1-4: cello: written C, heard "), "{}", lines_of(&k));
        // a low part that sounds a fourth down is still not the notes written
        let k = run(&low, 4, vec![("cello", bars_of(&[31.0, 31.0, 31.0, 31.0]))], Fake::default());
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        assert!(k.problems[0].line.contains("it sounds 5 semitones lower than written"), "{}", lines_of(&k));
    }

    #[test]
    fn a_transposed_preset_is_flagged_even_when_it_stays_in_the_key() {
        let text = format!("{HEAD}{PLUGIN}{}{}", plugin_track("lead"), note_clip("lead", 1, 4, C_EB_G_C));
        // a fourth up: F, G#, C, F are all in C minor
        let k = run(&text, 4, vec![("lead", bars_of(&[53.0, 56.0, 60.0, 53.0]))], Fake::default());
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        let p = &k.problems[0];
        assert_eq!(p.track, "lead");
        assert!(p.line.starts_with("not the notes written: bars 1-4: lead: written C, D#, G, heard "), "{}", p.line);
        assert!(p.line.contains("it sounds 5 semitones higher than written; choose another preset"), "{}", p.line);
        assert!(p.line.contains("roll lead 1 transpose all pitch=-5"), "{}", p.line);
        assert!(!p.line.contains("outside"), "{}", p.line);
        assert!(k.lines.contains(&"key of the stems: lead OUT (bars 1-4)".to_string()), "{}", lines_of(&k));
        // two semitones up leaves the key as well: the line says so
        let k = run(&text, 4, vec![("lead", bars_of(&[50.0, 53.0, 57.0, 50.0]))], Fake::default());
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        assert!(k.problems[0].line.contains("it sounds 2 semitones higher than written, and "), "{}", lines_of(&k));
        assert!(k.problems[0].line.contains("of it is outside C minor"), "{}", lines_of(&k));
    }

    #[test]
    fn a_chord_preset_plays_more_than_written() {
        let text = format!("{HEAD}{PLUGIN}{}{}", plugin_track("pad"), note_clip("pad", 1, 2, "1 . . . | 1 . . ."));
        let mut x = vec![];
        for bar in 0..2 {
            for m in [48.0, 51.0, 55.0, 58.0] {
                note(&mut x, bar as f64 * 2.0, 1.9, m, &saw(6), 0.1, 0.0);
            }
        }
        let k = run(&text, 2, vec![("pad", x)], Fake::default());
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        assert!(k.problems[0].line.starts_with("not the notes written: bars 1-2: pad: written C, heard "), "{}", lines_of(&k));
        assert!(k.problems[0].line.contains("it plays more notes than written; choose another preset, or turn off the transpose, chord or sequence in the plugin"), "{}", lines_of(&k));
    }

    #[test]
    fn a_sample_played_as_an_instrument_an_interval_off_names_the_sample() {
        let text = format!("{HEAD}\n[samples.pluck]\nfrom = \"pluck.wav\"\n\n[[tracks]]\nname = \"keys\"\n\n[[clips]]\ntrack = \"keys\"\nbars = [1, 4]\nsample = \"pluck\"\nnotes = \"{C_EB_G_C}\"\n");
        let mut one = vec![];
        note(&mut one, 0.0, 1.0, 60.0, &saw(8), 0.2, 0.3);
        // the sample is read a minor third off: every note sounds three semitones low
        let k = run(&text, 4, vec![("keys", bars_of(&[45.0, 48.0, 52.0, 45.0]))], Fake::default().with("pluck", one, Some(60.0)));
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        let line = &k.problems[0].line;
        assert!(line.contains("it sounds 3 semitones lower than written"), "{line}");
        assert!(line.contains("pluck does not sound the note it is read as: use another sample or write the notes 3 semitones higher (roll keys 1 transpose all pitch=3)"), "{line}");
    }

    #[test]
    fn an_audio_track_out_of_key_says_the_shift_that_fits() {
        let text = format!("{HEAD}\n[samples.v]\nfrom = \"v.wav\"\n\n[[tracks]]\nname = \"vox\"\n{}", audio_clip("vox", 1, 4, "v", ""));
        // C#, F#, G#: one semitone above C, F, G
        let x = bars_of(&[61.0, 66.0, 68.0, 61.0]);
        let k = run(&text, 4, vec![("vox", x.clone())], Fake::default().with("v", x, None));
        let stem: Vec<&KeyProblem> = k.problems.iter().filter(|p| p.line.starts_with("out of key: bars 1-4: vox: it sounds ")).collect();
        assert_eq!(stem.len(), 1, "{}", lines_of(&k));
        assert!(stem[0].line.contains("C#") && stem[0].line.contains("F#") && stem[0].line.contains("not in C minor"), "{}", stem[0].line);
        assert!(stem[0].line.contains("it fits the key 1 semitone lower; transpose the clips (clip set vox 1 transpose=-1) or use another sample"), "{}", stem[0].line);
        // the loop itself is named too, as the clip plays it
        assert!(k.problems.iter().any(|p| p.line.starts_with("out of key: bar 1: vox: v holds ") && p.line.contains("it fits the key 1 semitone lower (clip set vox 1 transpose=-1), or use another sample")), "{}", lines_of(&k));
        assert!(k.lines.iter().any(|l| l.starts_with("key of the samples: v holds ") && l.ends_with(" OUT")), "{}", lines_of(&k));
    }

    #[test]
    fn a_track_off_concert_pitch_is_out_of_tune_and_a_wide_or_wobbling_one_is_not() {
        let text = format!("{HEAD}{PLUGIN}{}{}", plugin_track("lead"), note_clip("lead", 1, 4, C_EB_G_C));
        let k = run(&text, 4, vec![("lead", bars_of(&[47.6, 50.6, 54.6, 47.6]))], Fake::default());
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        assert_eq!(k.problems[0].line, "out of tune: bars 1-4: lead: 40 cents flat; set the plugin's tuning to concert pitch (440 Hz, fine tune 0) or choose another preset");
        // 15 cents sharp is within what passes
        let k = run(&text, 4, vec![("lead", bars_of(&[48.15, 51.15, 55.15, 48.15]))], Fake::default());
        assert!(k.problems.is_empty(), "{}", lines_of(&k));
        // seven voices spread 30 cents each way around every note
        let mut wide = vec![];
        for (i, m) in [48.0, 51.0, 55.0, 48.0].iter().enumerate() {
            for d in [-30.0, -20.0, -10.0, 0.0, 10.0, 20.0, 30.0] {
                note(&mut wide, i as f64 * 2.0, 1.9, m + d / 100.0, &saw(8), 0.04, 0.0);
            }
        }
        let k = run(&text, 4, vec![("lead", wide)], Fake::default());
        assert!(k.problems.is_empty(), "{}", lines_of(&k));
        // vibrato 40 cents each way, 5.5 times a second
        let mut vib = vec![];
        for m in [48.0, 51.0, 55.0, 48.0] {
            vib.extend(sweep(1.9, &saw(8), 0.2, |t| m + 0.4 * (2.0 * std::f64::consts::PI * 5.5 * t).sin()));
            vib.resize(vib.len() + 4800, 0.0);
        }
        let k = run(&text, 4, vec![("lead", vib)], Fake::default());
        assert!(k.problems.is_empty(), "{}", lines_of(&k));
    }

    #[test]
    fn a_glide_between_two_written_notes_is_not_a_wrong_note() {
        let text = format!("{HEAD}{PLUGIN}{}{}", plugin_track("bass"), note_clip("bass", 1, 2, "1 . ~5 . | 5 . ~1 ."));
        // C to G through every note between them in a quarter of a second, and back
        let x = sweep(4.0, &saw(8), 0.2, |t| {
            let up = ((t - 0.9) / 0.25).clamp(0.0, 1.0);
            let down = ((t - 2.9) / 0.25).clamp(0.0, 1.0);
            36.0 + 7.0 * (up - down)
        });
        let k = run(&text, 2, vec![("bass", x)], Fake::default());
        assert!(k.problems.is_empty(), "{}", lines_of(&k));
        assert!(k.lines.contains(&"key of the stems: bass in key".to_string()), "{}", lines_of(&k));
    }

    #[test]
    fn a_tail_over_a_key_change_passes_and_a_part_left_in_the_old_key_does_not() {
        let head = "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 8\nsections = [{ name = \"a\", bars = [1, 2] }, { name = \"b\", bars = [3, 6], key = \"E major\" }]\n";
        let text = format!("{head}\n[samples.v]\nfrom = \"v.wav\"\n\n[[tracks]]\nname = \"pad\"\n{}", audio_clip("pad", 1, 6, "v", ""));
        // C minor in a, E major in b; the echo carries C and G two bars into b
        let dry = bars_of(&[48.0, 55.0, 52.0, 56.0, 59.0, 52.0]);
        let wet = echo(&dry, 1.0, 0.7, 0.0);
        let quiet = Fake::default().with("v", vec![0.0; 48000], None);
        let k = run(&text, 6, vec![("pad", wet)], quiet);
        assert!(k.problems.is_empty(), "{}", lines_of(&k));
        // the same pad still playing C and G through all of b
        let stuck = bars_of(&[48.0, 55.0, 48.0, 55.0, 48.0, 55.0]);
        let quiet = Fake::default().with("v", vec![0.0; 48000], None);
        let k = run(&text, 6, vec![("pad", stuck)], quiet);
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        assert!(k.problems[0].line.starts_with("out of key: bars 3-6: pad: it sounds ") && k.problems[0].line.contains("not in E major"), "{}", lines_of(&k));
        assert!(k.lines.contains(&"key of the stems: pad OUT (bars 3-6)".to_string()), "{}", lines_of(&k));
    }

    #[test]
    fn drums_and_noise_are_found_by_what_they_measure_and_a_held_808_is_checked() {
        let text = format!(
            "{HEAD}{PLUGIN}\n[samples.d]\nfrom = \"d.wav\"\n\n[[tracks]]\nname = \"groove\"\n\n[[tracks]]\nname = \"up\"\n\n[[tracks]]\nname = \"kick\"\n{}{}{}{}{}",
            plugin_track("drums"),
            audio_clip("groove", 1, 4, "d", ""),
            audio_clip("up", 1, 4, "d", ""),
            audio_clip("kick", 1, 4, "d", ""),
            // a drum plugin: its notes choose the drum, they are not pitches
            note_clip("drums", 1, 4, "1 - n3 - | 1 - n3 -")
        );
        // kicks, noise snares and hats under a name that says nothing
        let mut groove = vec![];
        for i in 0..16 {
            kick(&mut groove, i as f64 * 0.5, 50.0);
            if i % 2 == 1 {
                let at = (i as f64 * 0.5 * 48000.0) as usize;
                for (j, v) in noise(7200, 3 + i).iter().enumerate() {
                    groove[at + j] += 0.4 * v * (-(j as f32) / 2400.0).exp();
                }
            }
        }
        // a riser: a tone that climbs three octaves, with noise
        let mut up = sweep(8.0, &saw(6), 0.2, |t| 48.0 + 4.5 * t);
        for (v, n) in up.iter_mut().zip(noise(8 * 48000, 9)) {
            *v += 0.05 * n;
        }
        // an 808 that holds F# for most of each bar
        let mut sub = vec![];
        for bar in 0..4 {
            kick(&mut sub, bar as f64 * 2.0, 46.25);
            note(&mut sub, bar as f64 * 2.0, 1.6, 30.0, &[1.0, 0.3], 0.5, 0.0);
        }
        let hits = groove.clone();
        let k = run(&text, 4, vec![("groove", groove), ("up", up), ("kick", sub), ("drums", hits)], Fake::default().with("d", vec![0.0; 48000], None));
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        assert!(k.problems[0].line.starts_with("out of key: bars 1-4: kick: it sounds F#, not in C minor"), "{}", lines_of(&k));
        assert!(k.lines.contains(&"key of the stems: groove no clear pitch, up no clear pitch, kick OUT (bars 1-4), drums no clear pitch".to_string()), "{}", lines_of(&k));
        // the drum plugin's notes are not listed as notes outside the key
        assert!(k.lines.contains(&"notes outside the key: none".to_string()), "{}", lines_of(&k));
    }

    #[test]
    fn notes_written_outside_the_key_are_listed_per_track() {
        let text = format!("{HEAD}{PLUGIN}{}{}{}", plugin_track("lead"), note_clip("lead", 1, 2, "1 . n3 . | 5 . #4 ."), note_clip("lead", 3, 4, "1 . n3 . | 5 . #4 ."));
        // the track plays what is written: the sound is not flagged a second time
        let x = bars_of(&[48.0, 55.0, 48.0, 55.0]);
        let mut y = vec![];
        for bar in 0..4 {
            let (a, b) = if bar % 2 == 0 { (48.0, 52.0) } else { (55.0, 54.0) };
            note(&mut y, bar as f64 * 2.0, 0.95, a, &saw(8), 0.2, 0.0);
            note(&mut y, bar as f64 * 2.0 + 1.0, 0.95, b, &saw(8), 0.2, 0.0);
        }
        drop(x);
        let k = run(&text, 4, vec![("lead", y)], Fake::default());
        assert_eq!(k.problems.len(), 1, "{}", lines_of(&k));
        assert_eq!(
            k.problems[0].line,
            "notes outside the key: bars 1-4: lead: E1 at 1:3, F#1 at 2:3 in the clips at bars 1, 3 are not in C minor; change them (roll lead 1 ..., or clip set lead 1 notes=), for a key change set key= on the clip or its section and write the notes in that key, or keep them if they are meant"
        );
        assert!(k.lines.contains(&"notes outside the key: lead 2 (bars 1-4)".to_string()), "{}", lines_of(&k));
    }

    #[test]
    fn samples_are_read_as_the_clip_plays_them() {
        let mut one = vec![];
        note(&mut one, 0.0, 1.0, 36.0, &saw(8), 0.3, 0.4);
        // a loop in D dorian: D, F, A, B, C, B
        let mut dorian = vec![];
        for (i, m) in [50.0, 53.0, 57.0, 59.0, 60.0, 59.0].iter().enumerate() {
            note(&mut dorian, i as f64, 0.95, *m, &saw(8), 0.2, 0.0);
        }
        let mut hiss = noise(5 * 48000, 5);
        hiss.iter_mut().for_each(|v| *v *= 0.2);
        let mut tom = vec![];
        note(&mut tom, 0.0, 1.5, 49.0, &[1.0, 0.4], 0.4, 0.0);
        let mut snare = noise(12000, 2);
        snare.iter_mut().enumerate().for_each(|(i, v)| *v *= 0.5 * (-(i as f32) / 3000.0).exp());
        let samples = || {
            Fake::default()
                .with("bass", one.clone(), Some(36.0))
                .with("bass^1000000", one.clone(), Some(37.0))
                .with("bass%2000000", one.clone(), Some(38.0))
                .with("loop", dorian.clone(), None)
                .with("air", hiss.clone(), None)
                .with("blip", one.clone(), None)
                .with("tom_low", tom.clone(), Some(49.0))
                .with("snare", snare.clone(), Some(52.3))
        };
        let tracks = "\n[samples.bass]\nfrom = \"bass.wav\"\n\n[samples.loop]\nfrom = \"loop.wav\"\n\n[samples.air]\nfrom = \"air.wav\"\n\n[samples.blip]\nfrom = \"blip.wav\"\n\n[samples.tom_low]\nfrom = \"tom_low.wav\"\n\n[samples.snare]\nfrom = \"snare.wav\"\n\n[[tracks]]\nname = \"sub\"\n\n[[tracks]]\nname = \"toms\"\n";
        let clips = format!(
            "{}{}{}{}{}{}{}{}",
            audio_clip("sub", 1, 1, "bass", ""),
            audio_clip("sub", 2, 2, "bass", "pitch = 1.0"),
            audio_clip("sub", 3, 3, "bass", "transpose = 2.0"),
            audio_clip("sub", 4, 4, "loop", ""),
            audio_clip("sub", 5, 5, "air", ""),
            audio_clip("sub", 6, 6, "blip", ""),
            audio_clip("toms", 7, 7, "tom_low", ""),
            audio_clip("toms", 8, 8, "snare", "")
        );
        let k = run(&format!("{HEAD}{tracks}{clips}"), 8, vec![], samples());
        assert_eq!(
            k.lines[0],
            "key of the samples: bass C2, bass pitch 1 C#2 OUT, bass transpose 2 D2, loop holds C, D, F, A, B OUT, air no clear pitch, blip no pitch read, tom_low C#3 OUT",
            "{}",
            lines_of(&k)
        );
        let lines: Vec<&str> = k.problems.iter().map(|p| p.line.as_str()).collect();
        assert_eq!(lines.len(), 3, "{}", lines_of(&k));
        assert!(lines[0].starts_with("out of key: bar 2: sub: bass pitch 1 measures C#2: not in C minor: pitch -1.00 puts it on C; add that to the clip (clip set sub 2 transpose=)"), "{}", lines[0]);
        assert!(lines[1].starts_with("out of key: bar 4: sub: loop holds A, B, not in C minor ("), "{}", lines[1]);
        assert!(lines[2].starts_with("out of key: bar 7: toms: tom_low measures C#3: not in C minor"), "{}", lines[2]);
        // the same loop in a song in D dorian is in key: a mode is judged by its own notes
        let k = run(&format!("{}{tracks}{clips}", HEAD.replace("C minor", "D dorian")), 8, vec![], samples());
        assert!(k.lines[0].contains("loop holds C, D, F, A, B,"), "{}", lines_of(&k));
        // and in D minor (the same root, another mode) the B is out
        let k = run(&format!("{}{tracks}{clips}", HEAD.replace("C minor", "D minor")), 8, vec![], samples());
        assert!(k.problems.iter().any(|p| p.line.starts_with("out of key: bar 4: sub: loop holds B, not in D minor")), "{}", lines_of(&k));
    }

    #[test]
    fn a_song_with_no_key_is_not_checked() {
        let text = format!("{}{PLUGIN}{}{}", HEAD.replace("key = \"C minor\"\n", ""), plugin_track("lead"), note_clip("lead", 1, 2, "1 . . ."));
        let song = Song::loads(&text, None);
        // a note clip needs a key to load at all: an audio song is what has none
        let text = format!("{}\n[samples.v]\nfrom = \"v.wav\"\n\n[[tracks]]\nname = \"vox\"\n{}", HEAD.replace("key = \"C minor\"\n", ""), audio_clip("vox", 1, 2, "v", ""));
        drop(song);
        let k = run(&text, 2, vec![("vox", bars_of(&[61.0, 66.0]))], Fake::default().with("v", bars_of(&[61.0, 66.0]), None));
        assert_eq!(k.lines, vec!["key: not checked, the song has no key".to_string()]);
        assert!(k.problems.is_empty() && k.checked);
    }
}
