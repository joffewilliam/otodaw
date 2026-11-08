//! The `favourite` and `tag` commands: the user's own stars and tags on library samples. They are
//! kept in `sample-tags.json` beside the settings file (`crate::userlib`), not in the song, so
//! they are not song changes and need no song. Rust only (tools/music/daw/parity/additions.py).

use super::cmds::{resolve_library_id, rget};
use super::*;
use crate::userlib::{clean_tag, UserLib};

fn load(s: &Session) -> CR<(UserLib, std::path::PathBuf)> {
    let file = s.env.user_lib_file();
    let u = UserLib::load(&file).map_err(CmdError::Bad)?;
    Ok((u, file))
}

/// The full id of a library sample named by its id or a unique end of it.
fn sample_id(s: &Session, text: &str) -> CR<String> {
    match resolve_library_id(s, text)? {
        Some(rec) => Ok(rget(&rec, "id")?.str()),
        None => bad(format!("'{text}' is not a library id (find lists ids)")),
    }
}

fn save(s: &Session, u: &UserLib, file: &std::path::Path) -> CR<()> {
    if s.dry {
        return Ok(());
    }
    u.save(file).map_err(CmdError::Bad)
}

pub(super) fn c_favourite(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let (mut u, file) = load(s)?;
    if a.is_empty() {
        if u.favourites.is_empty() {
            return Ok(vec!["no favourites".into()]);
        }
        let mut out = vec![format!("{} favourite{}:", u.favourites.len(), if u.favourites.len() == 1 { "" } else { "s" })];
        out.extend(u.favourites.iter().map(|i| format!("  {i}")));
        return Ok(out);
    }
    let on = match a.get(1).map(|x| py::lower(x)).as_deref() {
        None => true,
        Some("off") if a.len() == 2 => false,
        _ => return bad("use: favourite <library id> [off] or favourite"),
    };
    if a.len() > 2 {
        return bad("use: favourite <library id> [off] or favourite");
    }
    let id = sample_id(s, &a[0])?;
    let changed = u.set_favourite(&id, on);
    if changed {
        save(s, &u, &file)?;
    }
    Ok(vec![match (on, changed) {
        (true, true) => format!("{id} is a favourite"),
        (true, false) => format!("{id} is already a favourite"),
        (false, true) => format!("{id} is not a favourite any more"),
        (false, false) => format!("{id} was not a favourite"),
    }])
}

fn words(a: &[String]) -> CR<Vec<String>> {
    let mut out: Vec<String> = vec![];
    for w in a {
        let t = clean_tag(w).map_err(CmdError::Bad)?;
        if !out.contains(&t) {
            out.push(t);
        }
    }
    Ok(out)
}

pub(super) fn c_tag(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let (mut u, file) = load(s)?;
    let Some(sub) = a.first().map(|x| py::lower(x)) else {
        let counts = u.tag_counts();
        if counts.is_empty() {
            return Ok(vec!["no tags".into()]);
        }
        let mut out = vec![format!("{} tag{}:", counts.len(), if counts.len() == 1 { "" } else { "s" })];
        out.extend(counts.iter().map(|(t, n)| format!("  {t}  {n} sample{}", if *n == 1 { "" } else { "s" })));
        return Ok(out);
    };
    let usage = "use: tag add|remove <library id> <word> ..., tag show <library id>, tag samples <word> or tag";
    match sub.as_str() {
        "add" | "remove" => {
            if a.len() < 3 {
                return bad(usage);
            }
            let id = sample_id(s, &a[1])?;
            let tags = words(&a[2..])?;
            let (mut did, mut kept) = (vec![], vec![]);
            for t in &tags {
                let changed = if sub == "add" { u.add_tag(&id, t) } else { u.remove_tag(&id, t) };
                if changed { did.push(t.clone()) } else { kept.push(t.clone()) }
            }
            if !did.is_empty() {
                save(s, &u, &file)?;
            }
            let mut line = format!("{id}: {} {}", if sub == "add" { "added" } else { "removed" }, if did.is_empty() { "nothing".to_string() } else { did.join(" ") });
            if !kept.is_empty() {
                line.push_str(&format!(" ({} {})", kept.join(" "), if sub == "add" { "already there" } else { "not there" }));
            }
            Ok(vec![line])
        }
        "show" => {
            if a.len() != 2 {
                return bad(usage);
            }
            let id = sample_id(s, &a[1])?;
            let t = u.tags_of(&id);
            Ok(vec![format!("{id}: {}{}", if t.is_empty() { "no tags".to_string() } else { t.join(" ") }, if u.is_favourite(&id) { " (favourite)" } else { "" })])
        }
        "samples" => {
            if a.len() != 2 {
                return bad(usage);
            }
            let t = clean_tag(&a[1]).map_err(CmdError::Bad)?;
            let ids = u.with_tag(&t);
            if ids.is_empty() {
                return Ok(vec![format!("no samples tagged {t}")]);
            }
            let mut out = vec![format!("{} sample{} tagged {t}:", ids.len(), if ids.len() == 1 { "" } else { "s" })];
            out.extend(ids.iter().map(|i| format!("  {i}")));
            Ok(out)
        }
        _ => bad(usage),
    }
}
