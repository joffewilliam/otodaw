//! `consolidate clip=<index,...>`: audio clips of one track rendered into one new sample, and
//! one clip in their place.
//!
//! The render has what the clips themselves do: gain, fades (and their curve), stretch, reverse,
//! loop, start offset, and the tempo of the bars they sit in. It has nothing of the track: no
//! effects, no fader, no pan, no sends, no duck, no automation. Clips on the track that are not
//! selected stay as they are and are not in the render. The new clip runs from the first bar of
//! the selected clips to the last bar any of them reaches.

use super::cmds::resolve_from;
use super::{bad, CmdError, Session, CR};
use crate::song::{Clip, Song};
use std::path::PathBuf;

const RENDER_SAMPLE: &str = "consolidate_render";

/// The folder that holds consolidated renders: `samples/consolidated` in a project, or
/// `<song>.consolidated` beside a loose song file.
fn folder(s: &Session) -> PathBuf {
    if crate::layout::is_project(&s.path) {
        return s.path.parent().map(|p| p.to_path_buf()).unwrap_or_default().join("samples").join("consolidated");
    }
    let name = s.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.strip_suffix(".song.toml").or_else(|| name.strip_suffix(".toml")).unwrap_or(&name).to_string();
    s.path.with_file_name(format!("{stem}.consolidated"))
}

fn free_sample_name(song: &Song, base: &str) -> String {
    if !song.samples.contains_key(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base}_{n}")).find(|n| !song.samples.contains_key(n)).unwrap()
}

fn ids_of(a: &[String]) -> CR<Vec<usize>> {
    let [w] = a else { return bad("consolidate clip=<index,...> (the clip list, as in clip remove)") };
    let Some(v) = w.strip_prefix("clip=") else { return bad("consolidate clip=<index,...> (the clip list, as in clip remove)") };
    let mut ids = vec![];
    for part in v.split(',') {
        match part.trim().parse::<usize>() {
            Ok(i) => ids.push(i),
            Err(_) => return bad(format!("'{v}' is not a clip index or a list of them (clip=3 or clip=3,7,12)")),
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

pub(super) fn c_consolidate(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    s.need()?;
    let ids = ids_of(a)?;
    let song = s.need()?;
    for i in &ids {
        if *i >= song.clips.len() {
            return bad(format!("There is no clip [{i}]. The clip list has {} clip{}.", song.clips.len(), if song.clips.len() == 1 { "" } else { "s" }));
        }
    }
    if let Some(i) = ids.iter().find(|i| song.clips[**i].notes.is_some()) {
        return bad(format!("Consolidate works on audio clips. Clip [{i}] is a note clip."));
    }
    let mut tracks: Vec<&str> = ids.iter().map(|i| song.clips[*i].track.as_str()).collect();
    tracks.dedup();
    tracks.sort_unstable();
    tracks.dedup();
    if tracks.len() > 1 {
        return bad(format!("Consolidate needs clips on one track. These are on {}.", tracks.join(" and ")));
    }
    let track = tracks[0].to_string();
    let t = song.track(&track)?;
    if !t.frozen.is_empty() {
        return bad(format!("{track} is frozen; unfreeze it first: track unfreeze {track}"));
    }
    let picked: Vec<Clip> = ids.iter().map(|i| song.clips[*i].clone()).collect();
    let first = picked.iter().map(|c| c.bars[0]).min().unwrap();
    let last = picked.iter().map(|c| c.bars[1]).max().unwrap();
    let count = picked.len();

    // the render: a copy of the song with only these clips on the track and nothing of the track's own
    let mut scratch = song.clone();
    for x in scratch.tracks.iter_mut() {
        x.frozen.clear();
    }
    scratch.clips = picked;
    scratch.automation.retain(|l| l.track != track);
    scratch.patterns.clear();
    scratch.set_track(&track, |t| {
        t.fx.clear();
        t.instrument.clear();
    })?;
    scratch.set_sample(RENDER_SAMPLE, "resample", vec![format!("resample track {track} {first}-{last}")])?;
    let dir = folder(s);
    std::fs::create_dir_all(&dir).map_err(|e| CmdError::Bad(format!("consolidate: {}: {e}", dir.display())))?;
    let tmp = dir.join(format!(".render_{track}.wav"));
    let be = s.backends.clone();
    let built = be.borrow_mut().samples.write_wav32(&scratch, RENDER_SAMPLE, &tmp);
    if let Err(e) = built {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    let bytes = std::fs::read(&tmp).map_err(|e| CmdError::Bad(format!("consolidate: {}: {e}", tmp.display())))?;
    let mut n = 1;
    let out = loop {
        let f = dir.join(format!("{track}_{first}-{last}_{n}.wav"));
        if !f.exists() {
            std::fs::rename(&tmp, &f).map_err(|e| CmdError::Bad(format!("consolidate: {}: {e}", f.display())))?;
            break f;
        }
        if std::fs::read(&f).map(|b| b == bytes).unwrap_or(false) {
            let _ = std::fs::remove_file(&tmp);
            break f;
        }
        n += 1;
    };
    let from = resolve_from(s, &out.to_string_lossy())?;

    let song = s.need_mut()?;
    let name = free_sample_name(song, &format!("{track}_consolidated"));
    song.set_sample(&name, &from, vec![])?;
    let keep: Vec<Clip> = std::mem::take(&mut song.clips).into_iter().enumerate().filter(|(i, _)| !ids.contains(i)).map(|(_, c)| c).collect();
    song.clips = keep;
    // the render already has every clip's own fades, so the new clip adds none
    let mut one = Clip::new(&track, [first, last], &name);
    one.fade_in_ms = crate::song::Num::f(0.0);
    one.fade_out_ms = crate::song::Num::f(0.0);
    song.add_clip(one)?;
    let file = from.rsplit('/').next().unwrap_or(&from).to_string();
    Ok(vec![format!(
        "consolidated {count} clip{} on {track} into one clip over bars {first}-{last}: {name}, {file}",
        if count == 1 { "" } else { "s" }
    )])
}
