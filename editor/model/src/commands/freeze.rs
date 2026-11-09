//! `track freeze|unfreeze|bounce`: a plain track's effects output rendered to a WAV in the project
//! and played in place of the live track.
//!
//! A frozen track keeps its clips, instrument and effects in the song and plays the `frozen`
//! sample instead, so its plugins and instruments are not run. The fader, pan, mute, sends, duck
//! and volume or pan automation stay live. While the track is frozen, no command may change what
//! the render was made from (`guard`). Unfreeze clears the key; the WAV stays, so undo still has it.
//!
//! Bounce replaces the track's clips with one audio clip of the same render and drops what is
//! now baked into it (instrument, effects, effect automation, pattern rows).

use super::cmds::resolve_from;
use super::{bad, CmdError, Session, CR};
use crate::song::{Clip, Song, Track};
use std::path::PathBuf;

const RENDER_SAMPLE: &str = "track_render";
pub(super) const WORDS: [&str; 3] = ["freeze", "unfreeze", "bounce"];

/// The folder that holds frozen and bounced tracks' renders: `samples/frozen` in a project, or
/// `<song>.frozen` beside a loose song file.
fn folder(s: &Session) -> PathBuf {
    if crate::layout::is_project(&s.path) {
        return s.path.parent().map(|p| p.to_path_buf()).unwrap_or_default().join("samples").join("frozen");
    }
    let name = s.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.strip_suffix(".song.toml").or_else(|| name.strip_suffix(".toml")).unwrap_or(&name).to_string();
    s.path.with_file_name(format!("{stem}.frozen"))
}

/// A sample name no other sample has: `<base>` or `<base>_2`, `<base>_3` ...
fn free_sample_name(song: &Song, base: &str) -> String {
    if !song.samples.contains_key(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base}_{n}")).find(|n| !song.samples.contains_key(n)).unwrap()
}

/// Render `track` (bars 1 to the end of the song, with the tail) into its folder under a name no
/// other render uses, so history entries keep pointing at their own audio. An identical render
/// reuses its file. Returns the `from` text for the song. A failed render changes nothing.
fn render(s: &mut Session, track: &str, verb: &str) -> CR<String> {
    let song = s.need()?;
    let t = song.track(track)?;
    if t.kind != "track" {
        return bad(format!("track {verb} {track}: it is a {} track; only plain tracks can be rendered in place", t.kind));
    }
    if !t.frozen.is_empty() {
        return bad(format!("{track} is frozen; unfreeze it first: track unfreeze {track}"));
    }
    if song.plugin_uses().iter().any(|u| u.1 == track && song.plugins.get(&u.0).is_some_and(|p| p.multi_out)) {
        return bad(format!("{track} has a plugin with its outputs on; turn them off first: outputs {track} off"));
    }
    if crate::pattern::flat(song).map_err(CmdError::Bad)?.clips_on(track).is_empty() {
        return bad(format!("track {verb} {track}: it has no clips to render"));
    }
    let bars = song.info.bars;
    // only the target track plays in this render, so other tracks' frozen state does not matter
    let mut scratch = song.clone();
    for x in scratch.tracks.iter_mut() {
        x.frozen.clear();
    }
    scratch.set_sample(RENDER_SAMPLE, "resample", vec![format!("resample track {track} 1-{bars}")])?;
    let dir = folder(s);
    std::fs::create_dir_all(&dir).map_err(|e| CmdError::Bad(format!("track {verb}: {}: {e}", dir.display())))?;
    let tmp = dir.join(format!(".render_{track}.wav"));
    let be = s.backends.clone();
    let _ = s.plugins.borrow_mut().render_notes();
    let built = be.borrow_mut().samples.write_wav32(&scratch, RENDER_SAMPLE, &tmp);
    if let Err(e) = built {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    // a plugin that is missing or that failed plays silence: never freeze that
    let notes = s.plugins.borrow_mut().render_notes();
    if let Some(n) = notes.first() {
        let _ = std::fs::remove_file(&tmp);
        return bad(format!("track {verb} {track}: {n}; nothing was rendered"));
    }
    let bytes = std::fs::read(&tmp).map_err(|e| CmdError::Bad(format!("track {verb}: {}: {e}", tmp.display())))?;
    let mut n = 1;
    let out = loop {
        let f = dir.join(format!("{track}_{n}.wav"));
        if !f.exists() {
            std::fs::rename(&tmp, &f).map_err(|e| CmdError::Bad(format!("track {verb}: {}: {e}", f.display())))?;
            break f;
        }
        if std::fs::read(&f).map(|b| b == bytes).unwrap_or(false) {
            let _ = std::fs::remove_file(&tmp);
            break f;
        }
        n += 1;
    };
    resolve_from(s, &out.to_string_lossy())
}

fn last_word(from: &str) -> &str {
    from.rsplit('/').next().unwrap_or(from)
}

fn freeze(s: &mut Session, track: &str) -> CR<Vec<String>> {
    let from = render(s, track, "freeze")?;
    let song = s.need_mut()?;
    let name = free_sample_name(song, &format!("{track}_frozen"));
    song.set_sample(&name, &from, vec![])?;
    let bars = song.info.bars;
    let sample = name.clone();
    song.set_track(track, move |t| t.frozen = sample)?;
    Ok(vec![format!("froze {track}: bars 1-{bars} play {}; its clips, instrument and effects are kept", last_word(&from))])
}

fn unfreeze(s: &mut Session, track: &str) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    let name = song.track(track)?.frozen.clone();
    if name.is_empty() {
        return bad(format!("{track} is not frozen"));
    }
    song.set_track(track, |t| t.frozen = String::new())?;
    song.remove_sample(&name)?;
    Ok(vec![format!("unfroze {track}: it plays live again")])
}

fn bounce(s: &mut Session, track: &str) -> CR<Vec<String>> {
    let from = render(s, track, "bounce")?;
    let song = s.need_mut()?;
    let name = free_sample_name(song, &format!("{track}_bounce"));
    song.set_sample(&name, &from, vec![])?;
    let bars = song.info.bars;
    let replaced = song.clips_on(track).len();
    // what the render already contains goes, or it would play twice
    song.clips.retain(|c| c.track != track);
    song.automation.retain(|a| !(a.track == track && a.fx.is_some()));
    song.automation_clips.retain(|c| !(c.track == track && c.fx.is_some()));
    song.set_track(track, |t| {
        t.fx.clear();
        t.instrument.clear();
    })?;
    for p in song.patterns.iter_mut() {
        p.rows.retain(|r| r.track != track);
    }
    song.drop_unused_plugins();
    song.add_clip(Clip::new(track, [1, bars], &name))?;
    Ok(vec![format!("bounced {track}: {replaced} clip{} became one audio clip over bars 1-{bars}, {}", if replaced == 1 { "" } else { "s" }, last_word(&from))])
}

pub(super) fn run(s: &mut Session, word: &str, track: &str) -> CR<Vec<String>> {
    match word {
        "freeze" => freeze(s, track),
        "unfreeze" => unfreeze(s, track),
        _ => bounce(s, track),
    }
}

/// What a frozen track's render was made from, in a form two songs can be compared by.
fn content(song: &Song, t: &Track) -> Vec<String> {
    let name = t.name.as_str();
    let mut out: Vec<String> = vec![format!("{:?}", t.fx), format!("{:?}", t.instrument)];
    let mut clips: Vec<String> = song.clips.iter().filter(|c| c.track == name).map(|c| format!("{c:?}{}", song.clip_note_stamp(c))).collect();
    clips.sort();
    out.extend(clips);
    let mut lanes: Vec<String> = song.automation.iter().filter(|a| a.track == name && a.fx.is_some()).map(|a| format!("{a:?}")).collect();
    lanes.extend(song.automation_clips.iter().filter(|c| c.track == name && c.fx.is_some()).map(|c| format!("{c:?}")));
    lanes.sort();
    out.extend(lanes);
    for (k, _, _) in song.plugin_uses().into_iter().filter(|(_, tn, _)| tn == name) {
        out.push(format!("{k} {:?}", song.plugins.get(&k)));
    }
    let mut samples: Vec<&str> = song.clips.iter().filter(|c| c.track == name).map(|c| c.sample.split('.').next().unwrap_or("")).collect();
    samples.push(t.frozen.as_str());
    samples.sort();
    samples.dedup();
    for n in samples {
        out.push(format!("{n} {:?}", song.samples.get(n)));
    }
    out
}

/// The song-wide things a render depends on.
fn timing(song: &Song) -> String {
    format!("{:?} {:?} {:?} {:?}", song.info.bpm, song.info.bars, song.tempos, song.sigs)
}

/// A frozen track's content must not change: Err names the track. Only tracks frozen before and
/// after with the same sample are checked, so a rename (its content under a new name) goes through.
pub(super) fn guard(old: &Song, new: &Song) -> Result<(), String> {
    for t in old.tracks.iter().filter(|t| !t.frozen.is_empty()) {
        let Some(n) = new.tracks.iter().find(|x| x.name == t.name && x.frozen == t.frozen) else { continue };
        if content(old, t) != content(new, n) || timing(old) != timing(new) {
            return Err(format!("{} is frozen; unfreeze it first: track unfreeze {}", t.name, t.name));
        }
    }
    Ok(())
}
