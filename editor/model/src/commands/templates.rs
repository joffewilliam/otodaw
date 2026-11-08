//! `template save|new|list|remove`: songs kept as starting points.
//!
//! A template is a song file, `<name>.template.toml`, in the user's templates folder (beside the
//! settings file) or in the factory folder (`tools/music/templates`, made from the built-in
//! instruments only). Saving writes the song as it is, with nothing rendered: frozen tracks are
//! thawed and samples that are files of the project (rendered, bounced, consolidated or recorded
//! audio) are left out with the clips that play them. A new song from a template is the template
//! under the new song's name.

use super::{bad, CmdError, Session, CR};
use crate::song::Song;
use std::path::PathBuf;

pub const EXT: &str = ".template.toml";
const AUDIO_EXTS: [&str; 7] = ["wav", "flac", "ogg", "mp3", "aif", "aiff", "opus"];

/// The user's templates folder: `templates` beside the settings file.
pub fn user_folder(s: &Session) -> PathBuf {
    let file = s.env.settings.file.clone().unwrap_or_else(crate::settings::settings_file);
    file.parent().map(|p| p.to_path_buf()).unwrap_or_default().join("templates")
}

/// The factory templates folder.
pub fn factory_folder(s: &Session) -> PathBuf {
    factory_dir(&s.env)
}

/// The folder of the templates that ship with the app.
pub fn factory_dir(env: &super::Env) -> PathBuf {
    env.music().join("templates")
}

/// A template name that is also a safe file name.
fn check_name(name: &str) -> CR<String> {
    let n = name.trim();
    if n.is_empty() || n.chars().count() > 60 || n.starts_with('.') || n.ends_with('.') || n.chars().any(|c| c.is_control() || "\\/:*?\"<>|".contains(c)) {
        return bad("A template name has 1 to 60 characters and none of \\ / : * ? \" < > |.");
    }
    Ok(n.to_string())
}

/// (name, path, factory) of every template in these two folders, factory ones first, each folder
/// by name. A user template with a factory name replaces it.
pub fn list_in(user_dir: PathBuf, factory_dir: PathBuf) -> Vec<(String, PathBuf, bool)> {
    let read = |dir: PathBuf, factory: bool| -> Vec<(String, PathBuf, bool)> {
        let mut v: Vec<(String, PathBuf, bool)> = match std::fs::read_dir(&dir) {
            Ok(d) => d
                .flatten()
                .filter_map(|e| {
                    let f = e.file_name().to_string_lossy().into_owned();
                    f.strip_suffix(EXT).map(|n| (n.to_string(), e.path(), factory))
                })
                .collect(),
            Err(_) => vec![],
        };
        v.sort_by_key(|a| a.0.to_lowercase());
        v
    };
    let user = read(user_dir, false);
    let mut out: Vec<(String, PathBuf, bool)> = read(factory_dir, true).into_iter().filter(|f| !user.iter().any(|u| u.0.eq_ignore_ascii_case(&f.0))).collect();
    out.extend(user);
    out
}

/// (name, path, factory) of every template of this session.
pub fn all(s: &Session) -> Vec<(String, PathBuf, bool)> {
    list_in(user_folder(s), factory_folder(s))
}

fn find(s: &Session, name: &str) -> CR<(String, PathBuf, bool)> {
    let list = all(s);
    match list.iter().find(|t| t.0.eq_ignore_ascii_case(name.trim())) {
        Some(t) => Ok(t.clone()),
        None => bad(format!(
            "There is no template {name}. Templates: {}.",
            if list.is_empty() { "none".to_string() } else { list.iter().map(|t| t.0.clone()).collect::<Vec<_>>().join(", ") }
        )),
    }
}

/// Whether a sample's `from` is an audio file (a path), not a library id.
fn is_file(from: &str) -> bool {
    let ext = from.rsplit('.').next().unwrap_or("").to_lowercase();
    from.contains('.') && (from.contains('/') || from.contains('\\') || from.contains(':')) && AUDIO_EXTS.contains(&ext.as_str())
}

/// The song as a template keeps it. -> the song and how many project audio files were left out.
fn stripped(song: &Song) -> CR<(Song, usize)> {
    let mut t = song.clone();
    for tr in t.tracks.iter_mut() {
        tr.frozen = String::new();
    }
    let gone: Vec<String> = t.samples.values().filter(|d| is_file(&d.from)).map(|d| d.name.clone()).collect();
    let base = |s: &str| s.split('.').next().unwrap_or("").to_string();
    t.clips.retain(|c| !gone.contains(&base(&c.sample)));
    for p in t.patterns.iter_mut() {
        p.rows.retain(|r| !gone.contains(&base(&r.sample)));
    }
    for n in &gone {
        t.samples.shift_remove(n);
    }
    t.validate()?;
    Ok((t, gone.len()))
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

fn save(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let force = a.iter().any(|w| w == "force");
    let rest: Vec<&String> = a.iter().filter(|w| *w != "force").collect();
    let [name] = rest[..] else { return bad("template save <name> [force]") };
    let name = check_name(name)?;
    let (t, left_out) = stripped(s.need()?)?;
    let dir = user_folder(s);
    let path = dir.join(format!("{name}{EXT}"));
    if path.exists() && !force {
        return bad(format!("There is a template {name} already; add force to replace it."));
    }
    std::fs::create_dir_all(&dir).map_err(|e| CmdError::Bad(format!("{}: {e}", dir.display())))?;
    crate::durable::write_beside(&path, t.dumps().as_bytes()).map_err(CmdError::Bad)?;
    let mut line = format!("saved template {name}: {} track{}, {} clip{}", t.tracks.len(), plural(t.tracks.len()), t.clips.len(), plural(t.clips.len()));
    if left_out > 0 {
        line.push_str(&format!("; left out {left_out} audio file{} of the project and the clips that play {}", plural(left_out), if left_out == 1 { "it" } else { "them" }));
    }
    Ok(vec![line])
}

fn new(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let force = a.iter().any(|w| w == "force");
    let rest: Vec<&String> = a.iter().filter(|w| *w != "force").collect();
    let [name] = rest[..] else { return bad("template new <name> [force]") };
    if s.path.exists() && !force {
        return bad(format!("{} already exists; add force to start over (undo brings it back)", crate::song::file_name(&s.path)));
    }
    let (tname, path, _) = find(s, name)?;
    let text = std::fs::read_to_string(&path).map_err(|e| CmdError::Bad(format!("{}: {e}", path.display())))?;
    let mut song = Song::loads(&text, Some(&s.path))?;
    song.info.name = s.name.clone();
    song.validate()?;
    let line = format!("new song from template {tname} -> {}", s.path.display());
    s.song = Some(song);
    Ok(vec![line])
}

fn list(s: &mut Session) -> CR<Vec<String>> {
    let list = all(s);
    if list.is_empty() {
        return Ok(vec!["no templates".into()]);
    }
    Ok(list.into_iter().map(|(n, _, factory)| format!("{n}{}", if factory { " (factory)" } else { "" })).collect())
}

fn remove(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let [name] = a else { return bad("template remove <name>") };
    let (tname, path, factory) = find(s, name)?;
    if factory {
        return bad(format!("{tname} is a factory template; it can't be removed."));
    }
    std::fs::remove_file(&path).map_err(|e| CmdError::Bad(format!("{}: {e}", path.display())))?;
    Ok(vec![format!("removed template {tname}")])
}

pub(super) fn c_template(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    match a.first().map(|w| w.as_str()) {
        Some("save") => save(s, &a[1..]),
        Some("new") => new(s, &a[1..]),
        Some("list") | None => list(s),
        Some("remove") => remove(s, &a[1..]),
        Some(w) => bad(format!("template {w}: template save <name> | new <name> | list | remove <name>")),
    }
}
