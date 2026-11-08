//! `apply <sample> [<new name>]`: a sample's edits written into a new audio file, and a new song
//! sample that plays that file. The original sample and its source file are never changed.
//!
//! The file is the sample as it plays now (a 32-bit float WAV, nothing rounded). A `chop` edit at
//! the end of the chain is kept on the new sample, so its slices and their settings carry over.

use super::cmds::resolve_from;
use super::{bad, CmdError, Session, CR};
use crate::song::Song;
use std::path::PathBuf;

const RENDER_SAMPLE: &str = "apply_render";
const USAGE: &str = "apply <sample> [<new name>]";

/// The folder that holds applied renders: `samples/applied` in a project, or `<song>.applied`
/// beside a loose song file.
fn folder(s: &Session) -> PathBuf {
    if crate::layout::is_project(&s.path) {
        return s.path.parent().map(|p| p.to_path_buf()).unwrap_or_default().join("samples").join("applied");
    }
    let name = s.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let stem = name.strip_suffix(".song.toml").or_else(|| name.strip_suffix(".toml")).unwrap_or(&name).to_string();
    s.path.with_file_name(format!("{stem}.applied"))
}

fn free_name(song: &Song, base: &str) -> String {
    if !song.samples.contains_key(base) {
        return base.to_string();
    }
    (2..).map(|n| format!("{base}_{n}")).find(|n| !song.samples.contains_key(n)).unwrap()
}

pub(super) fn c_apply(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if a.is_empty() || a.len() > 2 {
        return bad(USAGE);
    }
    let src = a[0].clone();
    if src.contains('.') {
        return bad(format!("Apply works on a whole sample, not a slice: apply {}", src.split('.').next().unwrap_or(&src)));
    }
    let song = s.need()?;
    let sd = song.sample(&src)?.clone();
    let target = match a.get(1) {
        Some(n) => {
            if song.samples.contains_key(n) {
                return bad(format!("There is already a sample named {n}. Apply never replaces a sample: pick another name."));
            }
            n.clone()
        }
        None => free_name(song, &format!("{src}_applied")),
    };
    // a chop edit at the end only marks slices: the file is made without it and the new sample keeps it
    let mut edits = sd.edits.clone();
    let mut tail = vec![];
    while edits.last().is_some_and(|e| e.starts_with("chop ")) {
        tail.insert(0, edits.pop().unwrap());
    }
    if edits.is_empty() {
        return bad(format!("{src} has no edits to apply."));
    }

    let mut scratch = song.clone();
    scratch.set_sample(RENDER_SAMPLE, &sd.from, edits)?;
    let dir = folder(s);
    std::fs::create_dir_all(&dir).map_err(|e| CmdError::Bad(format!("apply: {}: {e}", dir.display())))?;
    let tmp = dir.join(format!(".render_{src}.wav"));
    let be = s.backends.clone();
    let built = be.borrow_mut().samples.write_wav32(&scratch, RENDER_SAMPLE, &tmp);
    if let Err(e) = built {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.into());
    }
    let bytes = std::fs::read(&tmp).map_err(|e| CmdError::Bad(format!("apply: {}: {e}", tmp.display())))?;
    let mut n = 1;
    let out = loop {
        let f = dir.join(format!("{src}_{n}.wav"));
        if !f.exists() {
            std::fs::rename(&tmp, &f).map_err(|e| CmdError::Bad(format!("apply: {}: {e}", f.display())))?;
            break f;
        }
        // the same sound again: the file is already there
        if std::fs::read(&f).map(|b| b == bytes).unwrap_or(false) {
            let _ = std::fs::remove_file(&tmp);
            break f;
        }
        n += 1;
    };
    let from = resolve_from(s, &out.to_string_lossy())?;

    let song = s.need_mut()?;
    let slices = if tail.is_empty() { vec![] } else { sd.slices.clone() };
    song.set_sample(&target, &from, tail)?;
    if !slices.is_empty() {
        song.set_slice_settings(&target, slices)?;
    }
    let file = from.rsplit('/').next().unwrap_or(&from).to_string();
    Ok(vec![format!("applied {src} into {target}: {file}")])
}
