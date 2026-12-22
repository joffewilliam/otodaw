//! Maps a render file to its bars and asks `engine::mix_check` about it, for `done` here and for
//! the `levels` tool in `editor/core`. Also the key check `measure` and a render with stems leave
//! behind (`KeyCheck`), the notes written outside the key, and what `done` says about both.

use crate::song::Song;
use crate::changes::ChangesLog;
use engine::mix_check::{self, Bars};
use engine::stem_balance as mix_stem;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The mark `done` writes when it stops the turn once.
pub const DONE_STOPPED: &str = "done stopped";

/// The bars a render covers, from the label in its file name (`<song>_all.wav`,
/// `<song>_b1-8.wav` or `<song>_<section>.wav`, as `render` names them). `None` for another file.
pub fn render_bars(song: &Song, name: &str, mix: &Path) -> Option<Bars> {
    let stem = mix.file_stem()?.to_string_lossy().to_string();
    let label = stem.strip_prefix(&format!("{name}_"))?;
    let (first, last) = if label == "all" {
        (1, song.info.bars)
    } else if let Some(sec) = song.info.sections.iter().find(|s| s.name == label) {
        (sec.bars[0], sec.bars[1])
    } else {
        let (a, b) = label.strip_prefix('b')?.split_once('-')?;
        (a.parse().ok()?, b.parse().ok()?)
    };
    if first < 1 || last < first {
        return None;
    }
    let start = song.bar_time(first as f64);
    let starts = (first..=last + 1).map(|b| song.bar_time(b as f64) - start).collect();
    Some(Bars { first, starts })
}

/// The line `done` adds when the last render has problems. It never stops the turn.
pub fn done_line(song: &Song, name: &str, renders: &[PathBuf]) -> Option<String> {
    let (mix, stems) = mix_check::last_render(renders)?;
    let bars = render_bars(song, name, &mix);
    let problems = mix_check::check_file(&mix, stems.as_deref(), bars.as_ref()).ok()?;
    mix_check::done_line(&problems)
}

/// The kind of a line `done` stops for: its first words, up to the colon (`too loud`,
/// `part never changes`, `no render of`).
pub fn line_kind(line: &str) -> String {
    line.split(':').next().unwrap_or("").split_whitespace().take(3).collect::<Vec<_>>().join(" ")
}

/// The mark of a `done` that stopped for lines of these kinds.
pub fn stopped_mark(kinds: &BTreeSet<String>) -> String {
    format!("{DONE_STOPPED}: {}", kinds.iter().cloned().collect::<Vec<_>>().join("|"))
}

/// What a turn did, from the changes log.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TurnScope {
    /// Tracks this turn added or gave new clips or an instrument.
    pub built: BTreeSet<String>,
    /// Every track this turn changed in any way.
    pub touched: BTreeSet<String>,
    /// When this turn last changed the song.
    pub last_change: Option<String>,
    /// The kinds of line (`line_kind`) a `done` of this turn already stopped for: each kind
    /// stops `done` once.
    pub shown: BTreeSet<String>,
    /// Tracks whose notes, sample, instrument or plugin this turn changed: what can change the
    /// pitch they play.
    pub pitch: BTreeSet<String>,
    /// Samples this turn added, replaced or edited.
    pub pitch_samples: BTreeSet<String>,
    /// This turn changed the song's key or a section's key: every track is checked again.
    pub pitch_all: bool,
    /// When this turn last made one of those changes.
    pub last_pitch_change: Option<String>,
    /// A `done` of this turn stopped, and the song has not changed since.
    pub unchanged_since_stop: bool,
}

/// Clip fields that leave the pitch alone, as the changes log names them.
const NOT_PITCH: [&str; 14] = ["swing", "accent", "gain", "fade in", "fade out", "fade curve", "velocity", "release", "muted", "pan", "filter", "filter q", "name", "color"];
/// Track settings that leave the pitch alone: the ends of their subjects in the changes log.
const MIX_ONLY: [&str; 10] = [" volume", " pan", " job", " swing", " accent", " color", " output", " sends", " sidechain", " effects"];
/// Words in an effect chain or an automated parameter that mean the pitch moves.
const PITCH_WORDS: [&str; 7] = ["pitch", "tune", "transpose", "octave", "semi", "shift", "vocoder"];

fn names_pitch(text: &str) -> bool {
    let t = text.to_lowercase();
    PITCH_WORDS.iter().any(|w| t.contains(w))
}

/// Whether one change to a track can change the pitch it plays.
fn changes_pitch(track: &str, subject: &str, detail: &str) -> bool {
    if subject.starts_with("pattern ") {
        return !subject.ends_with(" swing");
    }
    if subject == track {
        return detail == "unmuted";
    }
    if subject.ends_with(" clips") {
        return !detail.starts_with("removed");
    }
    if subject.contains(" clip in ") {
        // `notes a -> b, gain -3 -> 0`: the field is what stands before the old value
        return detail.split(", ").any(|bit| {
            let field = bit.split(" -> ").next().unwrap_or("");
            !NOT_PITCH.iter().any(|n| field == *n || field.strip_prefix(n).is_some_and(|rest| rest.starts_with(' ')))
        });
    }
    if subject.ends_with(" automation") || subject.ends_with(" automation clip") {
        return names_pitch(subject);
    }
    if subject.ends_with(" effects") {
        return names_pitch(detail);
    }
    if subject == format!("track {track}") || MIX_ONLY.iter().any(|e| subject.ends_with(e)) {
        return false;
    }
    // the instrument, or a plugin's preset, state or parameters
    true
}

/// The scope of `who`'s turn so far: its own rows after its last `done`.
pub fn turn_scope(log: &ChangesLog, who: &str) -> TurnScope {
    let mut t = TurnScope::default();
    for r in log.turn_rows(who) {
        if let Some(kinds) = r.mark.as_deref().and_then(|m| m.strip_prefix(DONE_STOPPED)) {
            t.shown.extend(kinds.trim_start_matches(": ").split('|').filter(|k| !k.is_empty()).map(str::to_string));
            t.unchanged_since_stop = true;
        }
        if r.mark.is_some() {
            continue;
        }
        if !r.changed.is_empty() {
            t.unchanged_since_stop = false;
        }
        if !r.changed.is_empty() && t.last_change.as_deref() < Some(r.time.as_str()) {
            t.last_change = Some(r.time.clone());
        }
        for c in &r.changed {
            let names: Vec<String> = c.touched.iter().filter_map(|x| x.strip_prefix("track:").map(str::to_string)).collect();
            t.touched.extend(names.iter().cloned());
            let adds_sound = c.detail == "added" || (c.detail.starts_with("added ") && c.subject.ends_with(" clips")) || c.subject.ends_with(" instrument");
            let mut pitch = false;
            for n in &names {
                if changes_pitch(n, &c.subject, &c.detail) {
                    t.pitch.insert(n.clone());
                    pitch = true;
                }
            }
            for x in &c.touched {
                if let Some(n) = x.strip_prefix("sample:").filter(|_| c.detail != "removed") {
                    t.pitch_samples.insert(n.to_string());
                    pitch = true;
                }
            }
            if c.subject == "song key" || (c.subject == "song" && c.detail == "started") || (c.subject.starts_with("section ") && c.detail.starts_with("key ")) {
                t.pitch_all = true;
                pitch = true;
            }
            if pitch && t.last_pitch_change.as_deref() < Some(r.time.as_str()) {
                t.last_pitch_change = Some(r.time.clone());
            }
            if adds_sound {
                t.built.extend(names);
            }
        }
    }
    t
}

/// The tracks the song actually plays: they have an unmuted clip, a placed pattern plays them, or
/// a playing layer track sends notes to them.
pub(crate) fn playing(song: &Song) -> BTreeSet<&str> {
    let mut plays: BTreeSet<&str> = BTreeSet::new();
    for c in song.clips.iter().filter(|c| !c.mute) {
        plays.insert(c.track.as_str());
        if !c.pattern.is_empty() {
            if let Some(p) = song.patterns.iter().find(|p| p.name == c.pattern) {
                plays.extend(p.rows.iter().map(|r| r.track.as_str()));
                plays.extend(p.notes.iter().map(|n| n.track.as_str()));
            }
        }
    }
    let layered: Vec<&str> = song
        .tracks
        .iter()
        .filter(|t| !t.layer.is_empty() && plays.contains(t.name.as_str()))
        .flat_map(|t| t.layer.iter().filter_map(|child| child.get("track").map(|v| v.str())))
        .filter_map(|n| song.tracks.iter().find(|x| x.name == n).map(|x| x.name.as_str()))
        .collect();
    plays.extend(layered);
    plays
}

/// The problem lines of this turn for `done`: loud tracks it touched from a render newer than its
/// last change, and the key of the tracks whose pitch it changed (`key_lines`). Nothing else, so
/// a small edit stays small. What a turn that built the song is judged by is in `quality`.
pub fn turn_lines(song: &Song, name: &str, renders: &[PathBuf], t: &TurnScope, key: Option<&KeyCheck>) -> Vec<String> {
    let mut out = turn_mix_lines(song, name, renders, t);
    out.extend(key_lines(song, t, key));
    out
}

fn turn_mix_lines(song: &Song, name: &str, renders: &[PathBuf], t: &TurnScope) -> Vec<String> {
    let mut out = vec![];
    let render = mix_check::last_stems_render(renders).filter(|(_, _, when)| newer(when, t));
    match render {
        // nothing touched, nothing to read: stems of a long song take seconds
        Some(_) if t.touched.is_empty() => {}
        Some((mix, stems, _)) => {
            let bars = render_bars(song, name, &mix);
            let plain: HashSet<String> = song.tracks.iter().filter(|t| t.kind == "track").map(|t| t.name.clone()).collect();
            for f in mix_stem::check_with(&stems, bars.as_ref(), &stated_jobs(song), &plain, &crate::quality::track_facts(song)) {
                if f.tracks.iter().any(|n| t.touched.contains(n)) {
                    out.push(f.problem.line());
                }
            }
        }
        None if t.built.iter().any(|n| playing(song).contains(n.as_str())) => out.push(NO_RENDER.to_string()),
        None => {}
    }
    out
}

/// What `done` says when a turn added sound and nothing was rendered with stems since.
pub const NO_RENDER: &str = "no stems newer than this turn's changes: send levels all (or render all stems), then done";
/// The same for a turn that built the song: the whole song has to be in the render.
pub const NO_WHOLE_RENDER: &str = "no render of the whole song with stems newer than this turn's changes, so the song is not checked: send levels all (or render all stems), then done";

/// The render was written after the turn's last change.
fn newer(when: &std::time::SystemTime, t: &TurnScope) -> bool {
    let w: chrono::DateTime<chrono::Local> = (*when).into();
    t.last_change.as_deref().is_none_or(|c| w.format("%Y-%m-%d %H:%M:%S").to_string().as_str() >= c)
}

/// The turn built at least half of the tracks the song plays: `done` judges the whole song.
pub fn built_most(song: &Song, t: &TurnScope) -> bool {
    let plays = playing(song);
    let built = plays.iter().filter(|p| t.built.contains(**p)).count();
    built > 0 && built * 2 >= plays.len()
}

/// The last render with stems, for a `done` that judges the whole song.
pub enum WholeRender {
    /// The mix, its stems folder and its bars: all of the song, written after the last change.
    Fresh(PathBuf, PathBuf, Bars),
    /// There is one, but it is older than the last change or not of the whole song.
    Stale,
    /// The song was never rendered with stems.
    Never,
}

pub fn whole_render(song: &Song, name: &str, renders: &[PathBuf], t: &TurnScope) -> WholeRender {
    let Some((mix, stems, when)) = mix_check::last_stems_render(renders) else { return WholeRender::Never };
    match render_bars(song, name, &mix) {
        Some(b) if newer(&when, t) && b.first == 1 && b.starts.len() as i64 - 1 == song.info.bars => WholeRender::Fresh(mix, stems, b),
        _ => WholeRender::Stale,
    }
}

/// The jobs the agent gave the song's tracks.
pub fn stated_jobs(song: &Song) -> HashMap<String, String> {
    song.tracks.iter().filter(|t| !t.job.is_empty()).map(|t| (t.name.clone(), t.job.clone())).collect()
}

// ---------------------------------------------------------------- key

/// The file the last key check is kept in, in the song's outputs folder.
pub const KEY_CHECK_FILE: &str = "key_check.json";

/// One problem the key check found on a track, as the line `measure` lists under problems.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyProblem {
    pub track: String,
    pub line: String,
}

/// The key check of one `measure` or one render with stems: the report's key lines and the
/// problems among them. Kept beside the renders so `done` and `levels` read the last one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeyCheck {
    /// When it ran, written as the changes log writes its times.
    pub time: String,
    /// The render's file name; empty when `measure` ran it.
    pub mix: String,
    pub first: i64,
    pub last: i64,
    /// False when the renderer in use has no key check: nothing was looked at.
    pub checked: bool,
    pub lines: Vec<String>,
    pub problems: Vec<KeyProblem>,
}

impl KeyCheck {
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let v = serde_json::json!({
            "time": self.time,
            "mix": self.mix,
            "first": self.first,
            "last": self.last,
            "checked": self.checked,
            "lines": self.lines,
            "problems": self.problems.iter().map(|p| serde_json::json!({"track": p.track, "line": p.line})).collect::<Vec<_>>(),
        });
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        std::fs::write(path, serde_json::to_string_pretty(&v).unwrap_or_default()).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The saved check, or None when there is none or it does not read.
    pub fn load(path: &Path) -> Option<KeyCheck> {
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
        let text = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        let list = |k: &str| v.get(k).and_then(|x| x.as_array()).cloned().unwrap_or_default();
        Some(KeyCheck {
            time: text("time")?,
            mix: text("mix")?,
            first: v.get("first")?.as_i64()?,
            last: v.get("last")?.as_i64()?,
            checked: v.get("checked")?.as_bool()?,
            lines: list("lines").iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
            problems: list("problems")
                .iter()
                .filter_map(|p| Some(KeyProblem { track: p.get("track")?.as_str()?.to_string(), line: p.get("line")?.as_str()?.to_string() }))
                .collect(),
        })
    }

    /// The lines `levels` prints for the render file named `mix`, written at `written` (as the
    /// changes log writes times): the key lines and the key problems, or one line that says the
    /// key was not checked on it. The check is this render's own (a render with stems), or a
    /// `measure` that ran after the file was written.
    pub fn render_lines(check: Option<&KeyCheck>, mix: &str, has_stems: bool, written: &str) -> Vec<String> {
        let fits = |c: &&KeyCheck| c.checked && if c.mix.is_empty() { c.time.as_str() >= written } else { has_stems && c.mix == mix };
        match check.filter(fits) {
            None => vec!["key: not checked on this render; send levels all, or levels with bars or a section (levels 9-16)".to_string()],
            Some(c) => {
                let mut out = c.lines.clone();
                if !c.problems.is_empty() {
                    out.push(format!("key problems ({}):", c.problems.len()));
                    out.extend(c.problems.iter().map(|p| format!("  - {}", p.line)));
                }
                out
            }
        }
    }
}

/// Whether a track's notes are pitches. The instrument it loads decides when it can: a drum
/// sampler, a drum kit, a percussion instrument or a synth drum preset plays drums (its notes
/// choose the drum); an instrument file that plays pitches, pitches. Otherwise a track named as
/// drums plays drums (a drum plugin's notes choose the drum).
pub fn plays_pitches(song: &Song, track: &str) -> bool {
    let Some(t) = song.tracks.iter().find(|t| t.name == track) else { return true };
    match loads_drums(song, track) {
        Some(drums) => !drums,
        None => !crate::theory::names_drum(&[&t.name, &t.group]),
    }
}

/// Whether the instrument a track loads plays drums, when the instrument says: Some(true) for the
/// drum sampler, a drum kit file, a generated percussion instrument, a synth preset of the
/// Drums group and a plugin preset whose own name names a drum (`Discover Percussion/Timpani -
/// Short Hits`, `Percussion/Kick 909ish`); Some(false) for an instrument file or a generated
/// instrument that plays pitches. None for the rest (a plugin with another preset or none, the
/// synth with another preset or none, no instrument).
pub fn loads_drums(song: &Song, track: &str) -> Option<bool> {
    let p = song.instrument(track)?;
    if p.id == "builtin:drums" {
        return Some(true);
    }
    if let Some(g) = crate::builtin::generated(&p.id) {
        return Some(g.family == "percussion");
    }
    if crate::builtin::file_id(&p.id).is_some() {
        let lib = crate::instfile::library();
        return lib.of_plugin(&p.id).map(|d| d.kind == crate::instfile::Kind::Kit);
    }
    if p.id == "builtin:synth" && instruments::synth::presets::info(&p.preset).is_some_and(|i| i.group == "Drums") {
        return Some(true);
    }
    if preset_names_drum(&p.preset) {
        return Some(true);
    }
    None
}

/// A preset whose own name (the part after its folders) names a drum: `Timpani - Short Hits`,
/// `Untuned Percussion - Hits`, `Kick 909ish`. The folder says nothing, because libraries file
/// pitched sounds under percussion too (`Discover Percussion/Celeste - Short Sustained`). A name
/// is cut into words at anything that is not a letter, and a plural `s` is dropped.
fn preset_names_drum(preset: &str) -> bool {
    const DRUMS: [&str; 16] =
        ["drum", "kick", "snare", "hat", "hihat", "cymbal", "tom", "clap", "timpani", "tympani", "taiko", "percussion", "perc", "tambourine", "shaker", "gong"];
    let name = preset.rsplit_once('/').map_or(preset, |(_, n)| n);
    name.split(|c: char| !c.is_alphabetic()).map(str::to_lowercase).any(|w| {
        let one = w.strip_suffix('s').unwrap_or(&w);
        DRUMS.contains(&w.as_str()) || DRUMS.contains(&one)
    })
}

/// The notes of a track's note clips that are outside the key they read against.
#[derive(Clone, Debug, PartialEq)]
pub struct OutsideNotes {
    pub track: String,
    pub key: String,
    /// `F#2 at 1:3, B2 at 2:1`: the notes, placed from the start of the clip.
    pub text: String,
    /// How many notes that is.
    pub count: usize,
    /// The first bar of each clip that holds them.
    pub at: Vec<i64>,
    /// The bars those clips cover, first to last.
    pub bars: [i64; 2],
}

impl OutsideNotes {
    /// The line `measure` lists under problems.
    pub fn line(&self) -> String {
        let shown: Vec<String> = self.at.iter().take(4).map(|b| b.to_string()).collect();
        let more = if self.at.len() > 4 { format!(" and {} more", self.at.len() - 4) } else { String::new() };
        let clips = if self.at.len() == 1 { format!("the clip at bar {}", shown[0]) } else { format!("the clips at bars {}{more}", shown.join(", ")) };
        format!(
            "notes outside the key: {}: {}: {} in {clips} {} not in {}; change them (roll {} {} ..., or clip set {} {} notes=), for a key change set key= on the clip or its section and write the notes in that key, or keep them if they are meant",
            bars_text(self.bars[0], self.bars[1]),
            self.track,
            self.text,
            if self.count == 1 { "is" } else { "are" },
            self.key,
            self.track,
            self.at[0],
            self.track,
            self.at[0]
        )
    }
}

fn bars_text(a: i64, b: i64) -> String {
    if a == b {
        format!("bar {a}")
    } else {
        format!("bars {a}-{b}")
    }
}

/// The notes written outside the key in bars first..=last, per track and note text, from the
/// clips alone: nothing is rendered. `song` has no pattern clips (`pattern::flat`). Muted clips
/// and tracks, and tracks whose notes are not pitches, are left out, and so is the raised 7th of a
/// minor key while the chord on its 5th or its raised 7th sounds (the E of C7 in F minor).
pub fn notes_outside(song: &Song, first: i64, last: i64) -> Vec<OutsideNotes> {
    let mut out: Vec<OutsideNotes> = vec![];
    let mut leading: Option<crate::harmony::Leading> = None;
    for c in song.clips.iter().filter(|c| c.is_note() && !c.mute && c.bars[0] <= last && c.bars[1] >= first) {
        if song.tracks.iter().any(|t| t.name == c.track && t.mute) || !plays_pitches(song, &c.track) {
            continue;
        }
        let key_text = song.clip_key(c);
        let (Ok(key), Ok(r)) = (crate::roll::Key::parse(key_text), song.clip_roll(c)) else { continue };
        let mut found = crate::roll::outside(&r.notes, &key, c.octave);
        if key.steps.contains(&3) && found.iter().any(|(_, m)| (m - key.root).rem_euclid(12) == 11) {
            let l = leading.get_or_insert_with(|| crate::harmony::Leading::read(song));
            let start = crate::commands::repeats::clip_span(&song.timing(), c).0;
            found.retain(|(t, m)| (m - key.root).rem_euclid(12) != 11 || !l.fits(start + *t as f64 / crate::roll::TICKS_PER_BEAT as f64, key.root));
        }
        if found.is_empty() {
            continue;
        }
        let text = crate::roll::outside_text_on(&song.clip_meter(c), &found);
        match out.iter_mut().find(|o| o.track == c.track && o.key == key_text && o.text == text) {
            Some(o) => {
                o.at.push(c.bars[0]);
                o.bars = [o.bars[0].min(c.bars[0]), o.bars[1].max(c.bars[1])];
            }
            None => out.push(OutsideNotes { track: c.track.clone(), key: key_text.to_string(), text, count: found.len(), at: vec![c.bars[0]], bars: c.bars }),
        }
    }
    for o in &mut out {
        o.at.sort();
    }
    out
}

/// The tracks whose stems the notes or audio of `track` reach: itself, or for a layer track the
/// tracks it sends its notes to.
fn sounds_on(song: &Song, track: &str) -> Vec<String> {
    match song.tracks.iter().find(|t| t.name == track) {
        Some(t) if !t.layer.is_empty() => crate::layer::links(t).map(|l| l.into_iter().map(|k| k.track).collect()).unwrap_or_default(),
        _ => vec![track.to_string()],
    }
}

/// The tracks that play `sample` or one of its slices: in a clip, or as a sampler's sound.
fn tracks_of_sample(song: &Song, sample: &str) -> Vec<String> {
    let is = |n: &str| n == sample || n.strip_prefix(sample).is_some_and(|rest| rest.starts_with('.'));
    let mut out: Vec<String> = song.clips.iter().filter(|c| is(&c.sample)).map(|c| c.track.clone()).collect();
    out.extend(song.tracks.iter().filter(|t| song.instrument(&t.name).is_some_and(|p| p.samples.iter().any(|n| is(n)))).map(|t| t.name.clone()));
    out
}

/// What `done` says about the key: the notes this turn left outside it, and the key problems of
/// the tracks whose pitch this turn changed, from a key check newer than those changes. When no
/// check is that new, or it leaves out bars those tracks play, one line that asks for it.
pub fn key_lines(song: &Song, t: &TurnScope, check: Option<&KeyCheck>) -> Vec<String> {
    let Ok(flat) = crate::pattern::flat(song) else { return vec![] };
    let s: &Song = &flat;
    if s.info.key.is_empty() && s.info.sections.iter().all(|x| x.key.is_empty()) {
        return vec![];
    }
    let plays = playing(s);
    let mut tracks: BTreeSet<String> = BTreeSet::new();
    if t.pitch_all {
        tracks.extend(plays.iter().map(|n| n.to_string()));
    }
    for n in t.pitch.iter().cloned().chain(t.pitch_samples.iter().flat_map(|x| tracks_of_sample(s, x))) {
        tracks.extend(sounds_on(s, &n));
        tracks.insert(n);
    }
    tracks.retain(|n| plays.contains(n.as_str()) && s.tracks.iter().any(|x| x.name == *n && x.kind == "track" && !x.mute));
    if tracks.is_empty() {
        return vec![];
    }
    let mut out: Vec<String> = notes_outside(s, 1, s.info.bars).iter().filter(|o| tracks.contains(&o.track)).map(OutsideNotes::line).collect();
    // a layer track has no sound of its own: what is heard is the tracks it sends its notes to
    tracks.retain(|n| s.tracks.iter().any(|x| x.name == *n && x.layer.is_empty()));
    if tracks.is_empty() || check.is_some_and(|c| !c.checked) {
        return out;
    }
    // the bars those tracks play: their own clips, and the clips of the layer tracks above them
    let feeds = |c: &crate::song::Clip| !c.mute && sounds_on(s, &c.track).iter().any(|n| tracks.contains(n));
    let lo = s.clips.iter().filter(|c| feeds(c)).map(|c| c.bars[0]).min().unwrap_or(1).max(1);
    let hi = s.clips.iter().filter(|c| feeds(c)).map(|c| c.bars[1]).max().unwrap_or(1).min(s.info.bars.max(1));
    match check.filter(|c| t.last_pitch_change.as_deref().is_none_or(|at| c.time.as_str() >= at) && c.first <= lo && c.last >= hi) {
        // the check has the notes outside the key too
        Some(c) => {
            let more: Vec<String> = c.problems.iter().filter(|p| tracks.contains(&p.track) && !out.contains(&p.line)).map(|p| p.line.clone()).collect();
            out.extend(more);
        }
        None => out.push(format!(
            "key not checked since this turn's changes to {} ({}): send levels all (or measure all), then done",
            tracks.iter().cloned().collect::<Vec<_>>().join(", "),
            bars_text(lo, hi)
        )),
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stop_is_kept_by_the_kind_of_its_lines() {
        assert_eq!(line_kind("too loud: bars 17-20: epiano: 74% of the energy"), "too loud");
        assert_eq!(line_kind("part never changes: bass plays the same 4 bars"), "part never changes");
        assert_eq!(line_kind(NO_WHOLE_RENDER), "no render of");
        let d = std::env::temp_dir().join(format!("render-check-kinds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let log = ChangesLog { path: d.join("changes.jsonl") };
        log.mark("claude", &stopped_mark(&["no render of".to_string()].into()));
        log.mark("claude", &stopped_mark(&["no render of".to_string(), "too loud".to_string()].into()));
        let t = turn_scope(&log, "claude");
        assert_eq!(t.shown.iter().map(String::as_str).collect::<Vec<_>>(), ["no render of", "too loud"]);
        // nothing changed since the stop
        assert!(t.unchanged_since_stop);
        // a done that went through starts a new turn
        log.mark("claude", "done");
        assert!(turn_scope(&log, "claude").shown.is_empty());
        assert!(!turn_scope(&log, "claude").unchanged_since_stop);
        let _ = std::fs::remove_dir_all(&d);
    }

    fn song() -> Song {
        let text = "[song]\nname = \"t\"\nbpm = 120.0\nbars = 32\nsections = [ { name = \"drop\", bars = [9, 16] } ]\n";
        Song::loads(text, None).unwrap_or_else(|e| panic!("{e:?}"))
    }

    #[test]
    fn a_range_a_section_and_all_give_their_bars() {
        let s = song();
        let bars = render_bars(&s, "t", Path::new("x/t_b5-8.wav")).unwrap();
        assert_eq!(bars.first, 5);
        assert_eq!(bars.starts.len(), 5);
        assert!((bars.starts[1] - 2.0).abs() < 1e-9, "{bars:?}");
        assert_eq!(render_bars(&s, "t", Path::new("t_drop.wav")).unwrap().first, 9);
        let all = render_bars(&s, "t", Path::new("t_all.wav")).unwrap();
        assert_eq!((all.first, all.starts.len()), (1, 33));
        assert_eq!(render_bars(&s, "t", Path::new("other.wav")), None);
        assert_eq!(render_bars(&s, "t", Path::new("t_nothing.wav")), None);
    }

    fn song_with(fx: &str) -> Song {
        let text = format!(
            "[song]\nname = \"t\"\nbpm = 120.0\nbars = 8\n\n[[tracks]]\nname = \"pad\"\n{fx}\n\n[[tracks]]\nname = \"kick\"\nfx = [\"eq lowcut 30Hz\"]\n\n[[clips]]\ntrack = \"pad\"\nbars = [1, 8]\nsample = \"a\"\n\n[[clips]]\ntrack = \"kick\"\nbars = [1, 8]\nsample = \"a\"\n\n[samples.a]\nfrom = \"a.wav\"\n"
        );
        Song::loads(&text, None).unwrap_or_else(|e| panic!("{e:?}"))
    }

    fn set_of(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|s| s.to_string()).collect()
    }

    /// 16 s of 16-bit stereo at 48 kHz.
    fn write_wav(path: &Path, f: impl Fn(f64) -> f64) {
        let frames = 48000u32 * 16;
        let bytes = frames * 4;
        let mut w: Vec<u8> = vec![];
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + bytes).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&48000u32.to_le_bytes());
        w.extend_from_slice(&192000u32.to_le_bytes());
        w.extend_from_slice(&4u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&bytes.to_le_bytes());
        for i in 0..frames {
            let v = (f(i as f64 / 48000.0) * 32000.0) as i16;
            w.extend_from_slice(&v.to_le_bytes());
            w.extend_from_slice(&v.to_le_bytes());
        }
        std::fs::write(path, w).unwrap();
    }

    fn scope(last_change: &str, built: &[&str], touched: &[&str]) -> TurnScope {
        TurnScope { built: set_of(built), touched: set_of(touched), last_change: Some(last_change.to_string()), ..TurnScope::default() }
    }

    #[test]
    fn the_loud_line_needs_a_track_this_turn_touched_and_a_render_newer_than_its_changes() {
        let d = std::env::temp_dir().join(format!("render-check-turn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("t_all_stems")).unwrap();
        let tau = 2.0 * std::f64::consts::PI;
        write_wav(&d.join("t_all.wav"), |t| 0.5 * (tau * 440.0 * t).sin());
        write_wav(&d.join("t_all_stems").join("kick.wav"), |t| {
            let t = t % 0.5;
            0.3 * (-t * 26.0).exp() * (tau * 55.0 * t).sin()
        });
        write_wav(&d.join("t_all_stems").join("pad.wav"), |t| 0.9 * (tau * 440.0 * t).sin());
        let song = song_with("fx = [\"eq lowcut 120Hz\"]");
        let renders = [d.clone()];
        let old = "2000-01-01 00:00:00";
        let later = "2999-01-01 00:00:00";

        let lines = turn_lines(&song, "t", &renders, &scope(old, &[], &["pad"]), None);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].starts_with("too loud: bars 1-") && lines[0].contains("pad:"), "{lines:?}");
        // a turn that changed something else isn't told about the pad
        assert!(turn_lines(&song, "t", &renders, &scope(old, &[], &["kick"]), None).is_empty());
        // the render is older than the turn: a turn that only changed a level has nothing to run
        assert!(turn_lines(&song, "t", &renders, &scope(later, &[], &["pad"]), None).is_empty());
        // a turn that added sound has to render
        let lines = turn_lines(&song, "t", &renders, &scope(later, &["pad"], &["pad"]), None);
        assert!(lines.len() == 1 && lines[0].starts_with("no stems newer"), "{lines:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_changes_that_can_move_the_pitch_count() {
        for (subject, detail) in [
            ("lead clips", "added 2 in bars 1-8"),
            ("lead clips", "moved to bars 9-16"),
            ("lead clip in bar 3", "notes 1 . 5 . -> 1 . 4 ."),
            ("lead clip in bar 3", "gain -3 -> 0, transpose 0 -> 2"),
            ("lead clip in bar 3", "sample a -> b"),
            ("lead clip in bar 3", "unmuted"),
            ("lead", "unmuted"),
            ("lead instrument", "none -> Serum"),
            ("lead Serum", "new state"),
            ("lead Serum", "Osc A semi 0 -> 7"),
            ("lead effects", "added pitchfix speed=50ms"),
            ("lead Serum pitch automation", "added"),
            ("pattern drop", "notes changed"),
            ("pattern drop placement", "bars 9-16"),
        ] {
            assert!(changes_pitch("lead", subject, detail), "{subject}: {detail}");
        }
        for (subject, detail) in [
            ("lead clips", "removed 2 in bars 1-8"),
            ("lead clip in bar 3", "gain -3 -> 0"),
            ("lead clip in bar 3", "fade in 0 -> 20, pan 0 -> 0.5, muted"),
            ("lead clip in bar 3", "filter 0 -> 800, filter q 0.7 -> 2"),
            ("lead", "muted"),
            ("lead", "raw on purpose: dry"),
            ("track lead", "added"),
            ("lead volume", "0 dB -> -3 dB"),
            ("lead sends", "verb -12"),
            ("lead effects", "added eq lowcut 120Hz"),
            ("lead volume automation", "added"),
            ("pattern drop swing", "0 -> 20"),
        ] {
            assert!(!changes_pitch("lead", subject, detail), "{subject}: {detail}");
        }
    }

    #[test]
    fn a_key_check_saves_and_loads_and_prints_for_its_own_render() {
        let d = std::env::temp_dir().join(format!("render-check-key-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let k = KeyCheck {
            time: "2026-01-02 03:04:05".into(),
            mix: "t_all.wav".into(),
            first: 1,
            last: 8,
            checked: true,
            lines: vec!["notes outside the key: none".into(), "key of the stems: lead OUT (bars 1-8)".into()],
            problems: vec![KeyProblem { track: "lead".into(), line: "out of key: bars 1-8: lead: it sounds C#".into() }],
        };
        let f = d.join("outputs").join(KEY_CHECK_FILE);
        k.save(&f).unwrap();
        assert_eq!(KeyCheck::load(&f), Some(k.clone()));
        assert_eq!(KeyCheck::load(&d.join("none.json")), None);
        std::fs::write(&f, "{ not json").unwrap();
        assert_eq!(KeyCheck::load(&f), None);
        let shown = vec!["notes outside the key: none", "key of the stems: lead OUT (bars 1-8)", "key problems (1):", "  - out of key: bars 1-8: lead: it sounds C#"];
        let at = "2026-01-02 03:04:05";
        assert_eq!(KeyCheck::render_lines(Some(&k), "t_all.wav", true, at), shown);
        // another render, one of the same name without stems, no check at all, or a renderer
        // with no key check: one line says so
        let not = vec!["key: not checked on this render; send levels all, or levels with bars or a section (levels 9-16)".to_string()];
        assert_eq!(KeyCheck::render_lines(Some(&k), "t_b1-4.wav", true, at), not);
        assert_eq!(KeyCheck::render_lines(Some(&k), "t_all.wav", false, at), not);
        assert_eq!(KeyCheck::render_lines(None, "t_all.wav", true, at), not);
        assert_eq!(KeyCheck::render_lines(Some(&KeyCheck { checked: false, ..k.clone() }), "t_all.wav", true, at), not);
        // a measure that ran after the render was written counts; one from before it does not
        let measured = KeyCheck { mix: String::new(), ..k.clone() };
        assert_eq!(KeyCheck::render_lines(Some(&measured), "t_all.wav", false, "2026-01-02 03:04:00"), shown);
        assert_eq!(KeyCheck::render_lines(Some(&measured), "t_all.wav", true, "2026-01-02 03:04:06"), not);
        let _ = std::fs::remove_dir_all(&d);
    }

    const KEYED: &str = "[song]\nname = \"t\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 16\n
[samples.a]\nfrom = \"a.wav\"\n
[plugins.s1]\nname = \"Test sine\"\nid = \"vst3:internal:sine\"\nformat = \"vst3\"\n
[plugins.s2]\nname = \"Test sine\"\nid = \"vst3:internal:sine\"\nformat = \"vst3\"\n
[plugins.d1]\nname = \"Drum sampler\"\nid = \"builtin:drums\"\nformat = \"builtin\"\nsamples = [\"a\"]\n
[[tracks]]\nname = \"lead\"\ninstrument = \"s1\"\n
[[tracks]]\nname = \"both\"\nlayer = [{ track = \"lead\" }]\n
[[tracks]]\nname = \"pads\"\ninstrument = \"d1\"\n
[[tracks]]\nname = \"vox\"\n
[[tracks]]\nname = \"off\"\ninstrument = \"s2\"\nmute = true\n
[[clips]]\ntrack = \"lead\"\nbars = [1, 2]\nsample = \"\"\nnotes = \"1 . n3 . | 5 . #4 .\"\n
[[clips]]\ntrack = \"lead\"\nbars = [5, 6]\nsample = \"\"\nnotes = \"1 . n3 . | 5 . #4 .\"\n
[[clips]]\ntrack = \"lead\"\nbars = [9, 10]\nsample = \"\"\nnotes = \"1 . 3 . | 5 . 7 .\"\n
[[clips]]\ntrack = \"lead\"\nbars = [11, 12]\nsample = \"\"\nmute = true\nnotes = \"n3 . . .\"\n
[[clips]]\ntrack = \"both\"\nbars = [13, 14]\nsample = \"\"\nnotes = \"1 . . .\"\n
[[clips]]\ntrack = \"pads\"\nbars = [1, 2]\nsample = \"\"\nnotes = \"1 - n3 -\"\n
[[clips]]\ntrack = \"off\"\nbars = [1, 2]\nsample = \"\"\nnotes = \"n3 . . .\"\n
[[clips]]\ntrack = \"vox\"\nbars = [3, 8]\nsample = \"a\"\n";

    fn keyed() -> Song {
        Song::loads(KEYED, None).unwrap_or_else(|e| panic!("{e:?}"))
    }

    #[test]
    fn notes_outside_the_key_are_found_per_track_without_a_render() {
        let s = keyed();
        // the muted clip, the muted track and the drum sampler's pads are left out
        let found = notes_outside(&s, 1, 16);
        assert_eq!(found.len(), 1, "{found:?}");
        let o = &found[0];
        assert_eq!((o.track.as_str(), o.key.as_str(), o.text.as_str(), o.count), ("lead", "C minor", "E1 at 1:3, F#1 at 2:3", 2));
        assert_eq!((o.at.clone(), o.bars), (vec![1, 5], [1, 6]));
        assert_eq!(
            o.line(),
            "notes outside the key: bars 1-6: lead: E1 at 1:3, F#1 at 2:3 in the clips at bars 1, 5 are not in C minor; change them (roll lead 1 ..., or clip set lead 1 notes=), for a key change set key= on the clip or its section and write the notes in that key, or keep them if they are meant"
        );
        // only the clips in the bars asked for
        assert_eq!(notes_outside(&s, 5, 8)[0].at, vec![5]);
        assert!(notes_outside(&s, 7, 16).is_empty());
        assert!(!plays_pitches(&s, "pads") && plays_pitches(&s, "lead") && plays_pitches(&s, "vox"));
    }

    fn pitch_scope(at: &str, tracks: &[&str]) -> TurnScope {
        TurnScope { pitch: set_of(tracks), touched: set_of(tracks), last_pitch_change: Some(at.to_string()), last_change: Some(at.to_string()), ..TurnScope::default() }
    }

    fn check(time: &str, first: i64, last: i64) -> KeyCheck {
        KeyCheck {
            time: time.into(),
            first,
            last,
            checked: true,
            problems: vec![
                KeyProblem { track: "vox".into(), line: "out of key: bars 3-8: vox: it sounds C#".into() },
                KeyProblem { track: "lead".into(), line: "out of tune: bars 1-10: lead: 40 cents flat".into() },
            ],
            ..KeyCheck::default()
        }
    }

    #[test]
    fn done_reads_the_key_of_the_tracks_whose_pitch_the_turn_changed() {
        let s = keyed();
        let at = "2026-01-02 03:04:05";
        let (before, after) = ("2026-01-02 03:04:04", "2026-01-02 03:04:05");
        // a turn that changed no pitch has no key lines, whatever the check holds
        assert!(key_lines(&s, &TurnScope { touched: set_of(&["vox"]), ..TurnScope::default() }, Some(&check(after, 1, 16))).is_empty());
        // no check, an old one, or one that leaves out bars the track plays: it is asked for
        let ask = "key not checked since this turn's changes to vox (bars 3-8): send levels all (or measure all), then done";
        assert_eq!(key_lines(&s, &pitch_scope(at, &["vox"]), None), vec![ask]);
        assert_eq!(key_lines(&s, &pitch_scope(at, &["vox"]), Some(&check(before, 1, 16))), vec![ask]);
        assert_eq!(key_lines(&s, &pitch_scope(at, &["vox"]), Some(&check(after, 1, 4))), vec![ask]);
        // a check that is new enough and covers them: the problems of that track only
        assert_eq!(key_lines(&s, &pitch_scope(at, &["vox"]), Some(&check(after, 3, 8))), vec!["out of key: bars 3-8: vox: it sounds C#"]);
        // the notes outside the key come from the clips, checked or not
        let lines = key_lines(&s, &pitch_scope(at, &["lead"]), Some(&check(after, 1, 16)));
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("notes outside the key: bars 1-6: lead: ") && lines[1] == "out of tune: bars 1-10: lead: 40 cents flat", "{lines:?}");
        let lines = key_lines(&s, &pitch_scope(at, &["lead"]), None);
        assert!(lines.len() == 2 && lines[1].starts_with("key not checked since this turn's changes to lead (bars 1-14)"), "{lines:?}");
        // a renderer with no key check: the notes are all there is to say
        let lines = key_lines(&s, &pitch_scope(at, &["lead"]), Some(&KeyCheck { checked: false, ..check(before, 1, 1) }));
        assert!(lines.len() == 1 && lines[0].starts_with("notes outside the key"), "{lines:?}");
        // a layer track's notes sound on the track it sends them to
        let lines = key_lines(&s, &pitch_scope(at, &["both"]), Some(&check(after, 1, 16)));
        assert!(lines.iter().any(|l| l == "out of tune: bars 1-10: lead: 40 cents flat"), "{lines:?}");
        // an edited sample: the tracks that play it
        let sample = TurnScope { pitch_samples: set_of(&["a"]), last_pitch_change: Some(at.to_string()), ..TurnScope::default() };
        assert_eq!(key_lines(&s, &sample, Some(&check(after, 1, 16))), vec!["out of key: bars 3-8: vox: it sounds C#"]);
        // a new key: every track that plays, and not the muted one
        let all = TurnScope { pitch_all: true, last_pitch_change: Some(at.to_string()), ..TurnScope::default() };
        let lines = key_lines(&s, &all, None);
        assert!(lines.last().unwrap().starts_with("key not checked since this turn's changes to lead, pads, vox (bars 1-14)"), "{lines:?}");
        // a muted track, and a song with no key, are not checked
        assert!(key_lines(&s, &pitch_scope(at, &["off"]), None).is_empty());
        let mut none = keyed();
        none.info.key = String::new();
        assert!(key_lines(&none, &pitch_scope(at, &["vox"]), None).is_empty());
    }
}
