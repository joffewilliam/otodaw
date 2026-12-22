//! Every command of commands.py: same syntax, output text and errors.

use super::copychange::NoteChange;
use super::*;
use crate::fx;
use crate::py::PyVal;
use crate::sidefiles::OptionDef;
use crate::song::{name_ok, AutoPoint, Bend, Clip, FxRef, Lfo, Num, Section, SongInfo, Track, LFO_RATES, LFO_SHAPES, SIDECHAIN_DEFAULTS};
use crate::theory::{key_note, note_name, NOTE_NAMES, TOKENS_PER_BAR};
use crate::timing::Timing;
use indexmap::IndexMap;

type Fn = fn(&mut Session, &[String]) -> CR<Vec<String>>;

/// One command: its name, usage lines, examples and help text.
pub struct Cmd {
    pub name: &'static str,
    pub usage: &'static [&'static str],
    pub examples: &'static [&'static str],
    pub about: &'static str,
    /// Changes the song (runs on a copy; saved with an undo snapshot when it changed).
    pub mutates: bool,
    /// Writes files beside the song (undo, notes, offers): takes the lock too.
    pub writes: bool,
    pub f: Fn,
}

pub static ALIASES: &[(&str, &str)] = &[
    ("tracks", "track"),
    ("clips", "clip"),
    ("samples", "sample"),
    ("favourites", "favourite"),
    ("favorite", "favourite"),
    ("favorites", "favourite"),
    ("sections", "section"),
    ("auto", "automate"),
    ("automation", "automate"),
    ("?", "help"),
    ("ls", "show"),
    ("grid", "show"),
    ("play", "audition"),
    ("sc", "sidechain"),
    ("pat", "pattern"),
];

pub fn lookup(word: &str) -> Option<&'static Cmd> {
    let w = py::lower(word);
    let name = ALIASES.iter().find(|(a, _)| *a == w).map(|(_, n)| *n).unwrap_or(w.as_str());
    COMMANDS.iter().find(|c| c.name == name)
}

fn st(x: &str) -> String {
    x.to_string()
}

fn pl(n: usize) -> &'static str {
    if n != 1 {
        "s"
    } else {
        ""
    }
}

fn fl_has(a: &Args, f: &str) -> bool {
    a.fl.contains(f)
}

fn base_of(name: &str) -> &str {
    name.split('.').next().unwrap()
}

fn last_part(from: &str) -> &str {
    from.rsplit('/').next().unwrap()
}

// ---------------------------------------------------------------- song and sections
fn own_genres(s: &Session) -> PathBuf {
    s.env.projects().join(crate::genres::FOLDER)
}

/// The genre's file. A genre with no file is an error: the agent writes one, it doesn't pick
/// another genre. A file the agent wrote has to be complete.
fn genre_file(s: &Session, genre: &str) -> CR<PathBuf> {
    if !crate::genres::valid_id(genre) {
        return bad(format!("bad genre name '{genre}': use lower-case letters, digits and _"));
    }
    let own = own_genres(s);
    let gfile = crate::genres::file_in(&s.env.genres(), &own, genre);
    if !gfile.exists() {
        let names = crate::genres::names(&[&s.env.genres(), &own]);
        return bad(format!(
            "no genre file {genre}; genres: {}. Don't use another genre in its place: look this one up on the web and write its file (genre template).",
            names.join(", ")
        ));
    }
    if gfile.starts_with(&own) {
        let text = py::read_text(&gfile).map_err(|e| CmdError::Bad(e.to_string()))?;
        let problems = crate::genres::problems(&text, genre);
        if !problems.is_empty() {
            return bad(format!("{}: {}", gfile.display(), problems.join("; ")));
        }
    }
    Ok(gfile)
}

fn c_genre(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let words: Vec<&str> = a.iter().map(String::as_str).collect();
    match words.as_slice() {
        [] => Ok(vec![format!("genres: {}", crate::genres::names(&[&s.env.genres(), &own_genres(s)]).join(", "))]),
        ["template"] => {
            let file = s.env.genres().parent().map(|p| p.join("template.toml")).unwrap_or_default();
            let text = py::read_text(&file).map_err(|e| CmdError::Bad(e.to_string()))?;
            let own = own_genres(s);
            std::fs::create_dir_all(&own).map_err(|e| CmdError::Bad(e.to_string()))?;
            let mut out = vec![format!("Write the new genre to {}, as <id>.toml, then run genre check <id>.", own.display())];
            out.extend(text.lines().map(String::from));
            Ok(out)
        }
        ["show", id] => {
            let text = py::read_text(&genre_file(s, id)?).map_err(|e| CmdError::Bad(e.to_string()))?;
            Ok(crate::genres::summary(&text, id).map_err(CmdError::Bad)?.lines().map(String::from).collect())
        }
        ["show", id, part] => {
            let text = py::read_text(&genre_file(s, id)?).map_err(|e| CmdError::Bad(e.to_string()))?;
            let part = part.trim_matches(['[', ']']).to_lowercase();
            if part == "all" {
                return Ok(crate::genres::all_part(&text, id, 1).map_err(CmdError::Bad)?.lines().map(String::from).collect());
            }
            match crate::genres::part(&text, &part) {
                Some(t) => Ok(t.lines().map(String::from).collect()),
                None => bad(format!("genre {id} has no part '{part}'; parts: {}, all (genre show {id} <part>)", crate::genres::parts(&text).join(", "))),
            }
        }
        ["show", id, all, n] if all.eq_ignore_ascii_case("all") => {
            let text = py::read_text(&genre_file(s, id)?).map_err(|e| CmdError::Bad(e.to_string()))?;
            let Ok(n) = n.parse::<usize>() else { return bad(format!("genre show {id} all <n>: n is the part, a number")) };
            Ok(crate::genres::all_part(&text, id, n).map_err(CmdError::Bad)?.lines().map(String::from).collect())
        }
        ["check", id] => Ok(vec![format!("{id}: ok, {}", genre_file(s, id)?.display())]),
        _ => bad("use: genre, genre show <id>, genre show <id> <part>, genre show <id> all [<n>], genre template or genre check <id>"),
    }
}

/// 'riddim_01: riddim, 140 BPM, F minor, 86 bars (147.4 s)'; what is not set yet says so.
pub(crate) fn song_line(song: &Song) -> String {
    let i = &song.info;
    let bpm = i.bpm.filter(|b| b.v != 0.0);
    let parts = [
        if i.genre.is_empty() { st("no genre yet") } else { i.genre.clone() },
        match bpm {
            Some(b) => format!("{} BPM", py::g(b.v)),
            None => st("no BPM yet"),
        },
        if i.key.is_empty() { st("no key yet") } else { i.key.clone() },
        format!("{} bars", i.bars) + &if bpm.is_some() { format!(" ({} s)", py::f(if song.steady() { i.bars as f64 * song.bar_s() } else { song.length_s() }, 1)) } else { String::new() },
    ];
    format!("{}: {}", i.name, parts.join(", "))
}

fn c_new(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let x = split_args(a, &["force"], Some(&["key", "bpm", "bars", "genre"]))?;
    if let Some(p) = x.pos.first() {
        return bad(format!("unexpected '{p}'"));
    }
    if s.path.exists() && !fl_has(&x, "force") {
        return bad(format!("{} already exists; add force to start over (undo brings it back)", crate::song::file_name(&s.path)));
    }
    let genre = x.kv.get("genre").cloned().unwrap_or_default();
    let bpm = if let Some(b) = x.kv.get("bpm") {
        Some(num(b, "bpm", &["bpm"], Some(40.0), Some(300.0))?)
    } else if !genre.is_empty() {
        let gfile = genre_file(s, &genre)?;
        let text = py::read_text(&gfile).map_err(|e| CmdError::Bad(e.to_string()))?;
        let g: toml::Table = text.parse().map_err(|e: toml::de::Error| CmdError::Bad(e.to_string()))?;
        Some(match g.get("tempo").and_then(|t| t.get("bpm")).and_then(|b| b.get("common")) {
            Some(toml::Value::Integer(i)) => *i as f64,
            Some(toml::Value::Float(f)) => *f,
            Some(_) => return Err(CmdError::Internal("TypeError: float() argument must be a string or a real number (at commands.py:677)".into())),
            None => 120.0,
        })
    } else {
        None
    };
    if !genre.is_empty() {
        genre_file(s, &genre)?;
    }
    let bars_txt = x.kv.get("bars").cloned().unwrap_or_else(|| "8".into());
    let bars = num(&bars_txt, "bars", &[], Some(1.0), Some(2000.0))? as i64;
    let key = x.kv.get("key").cloned().unwrap_or_default();
    let info = SongInfo { name: s.name.clone(), genre, bpm: bpm.filter(|b| *b != 0.0).map(Num::f), key, bars, sections: vec![] };
    let song = Song::new(info, Some(s.path.clone()));
    song.validate()?;
    let line = format!("new song {} -> {}", song_line(&song), s.path.display());
    s.song = Some(song);
    Ok(vec![line])
}

fn c_song(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    s.need()?;
    let x = split_args(a, &[], Some(&["bpm", "key", "bars", "genre", "name"]))?;
    if let Some(p) = x.pos.first() {
        return bad(format!("unexpected '{p}'; use key=value"));
    }
    let has_clips = !s.need()?.clips.is_empty();
    let bpm = match x.kv.get("bpm") {
        Some(b) if py::strip(b).is_empty() => {
            if has_clips {
                return bad("the song has clips: it keeps a BPM (give a number)");
            }
            Some(None)
        }
        Some(b) => Some(Some(Num::f(num(b, "bpm", &["bpm"], None, None)?))),
        None => None,
    };
    let bars = match x.kv.get("bars") {
        Some(b) => Some(num(b, "bars", &[], None, None)? as i64),
        None => None,
    };
    if let Some(g) = x.kv.get("genre") {
        let g = py::strip(g);
        if !g.is_empty() {
            genre_file(s, &g)?;
        }
    }
    let get = |k: &str| x.kv.get(k).map(|v| py::strip(v).to_string());
    let (key, genre, name) = (get("key"), get("genre"), get("name"));
    let song = s.need_mut()?;
    if bpm.is_some() || bars.is_some() || key.is_some() || genre.is_some() || name.is_some() {
        song.set_song(name, genre, bpm, key, bars)?;
    }
    Ok(vec![format!(
        "song {}, {} tracks, {} samples, {} clips",
        song_line(song),
        song.tracks.len(),
        song.samples.len(),
        song.clips.len()
    )])
}

fn sections_line(song: &Song) -> Vec<String> {
    if song.info.sections.is_empty() {
        return vec![st("no sections yet")];
    }
    vec![format!(
        "sections: {}",
        song.info.sections.iter().map(|x| format!("{} {}-{}{}", x.name, x.bars[0], x.bars[1], if x.key.is_empty() { String::new() } else { format!(" key {}", x.key) })).collect::<Vec<_>>().join(", ")
    )]
}

fn c_section(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    if a.first().map(|x| x == "remove").unwrap_or(false) {
        for n in &a[1..] {
            song.remove_section(n)?;
        }
        let mut out = vec![format!("removed section {}", a[1..].join(", "))];
        out.extend(sections_line(song));
        return Ok(out);
    }
    // a name alone shows that section
    if let [name] = a {
        return match song.info.sections.iter().find(|x| &x.name == name) {
            Some(x) => Ok(vec![format!("section {}: bars {}-{}{}", x.name, x.bars[0], x.bars[1], if x.key.is_empty() { String::new() } else { format!(", key {}", x.key) })]),
            None => bad(format!(
                "no section '{name}'; {}. To name bars: section {name} <bars>, like section {name} 9-16",
                sections_line(song).join("")
            )),
        };
    }
    let key_of = |t: &str| t.strip_prefix("key=").map(|k| if k == "none" { String::new() } else { k.to_string() });
    let r2 = rx!(r"\A(\d+)-(\d+)\z");
    let r1 = rx!(r"\A(\d+)\z");
    let mut i = 0;
    while i < a.len() {
        let n = &a[i];
        let Some(b) = a.get(i + 1) else { return bad("give pairs of <name> <bars>, like: section intro 1-8 drop 9-24") };
        if key_of(n).is_some() {
            return bad("key= goes after a section: section drop 9-24 key=\"E major\"");
        }
        // `section <name> key=...` sets or clears the key of a section that exists
        if let Some(k) = key_of(b) {
            song.set_section_key(n, &k)?;
            i += 2;
            continue;
        }
        let bars = if let Some(m) = r2.captures(b) {
            [m[1].parse::<i64>().unwrap_or(i64::MAX), m[2].parse::<i64>().unwrap_or(i64::MAX)]
        } else if let Some(m) = r1.captures(b) {
            let v = m[1].parse::<i64>().unwrap_or(i64::MAX);
            [v, v]
        } else {
            return bad(format!("section {n}: bars '{b}' should be like 9-16"));
        };
        song.set_section(n, bars)?;
        i += 2;
        if let Some(k) = a.get(i).and_then(|t| key_of(t)) {
            song.set_section_key(n, &k)?;
            i += 1;
        }
    }
    Ok(sections_line(song))
}

// ---------------------------------------------------------------- tempo and time signatures
pub(crate) fn tempo_line(song: &Song) -> String {
    let mut parts = vec![match song.info.bpm.filter(|b| b.v != 0.0) {
        Some(b) => format!("bar 1 {} BPM", py::g(b.v)),
        None => st("no BPM yet"),
    }];
    let mut from = 1;
    for t in &song.tempos {
        parts.push(if t.ramp { format!("bar {} {} BPM (ramp from bar {from})", t.bar, py::g(t.bpm.v)) } else { format!("bar {} {} BPM", t.bar, py::g(t.bpm.v)) });
        from = t.bar;
    }
    format!("tempo: {}", parts.join(", "))
}

pub(crate) fn signature_line(song: &Song) -> String {
    let mut parts = vec![];
    if song.sigs.first().map(|s| s.bar != 1).unwrap_or(true) {
        parts.push(st("bar 1 4/4"));
    }
    parts.extend(song.sigs.iter().map(|s| format!("bar {} {}/{}", s.bar, s.num, s.den)));
    format!("time signature: {}", parts.join(", "))
}

fn bar_arg(t: &str, what: &str) -> CR<i64> {
    match t.parse::<i64>() {
        Ok(b) if b >= 1 => Ok(b),
        _ => bad(format!("{what}: '{t}' is not a bar number (1, 2, 3 ...)")),
    }
}

fn c_tempo(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    match a {
        [] => {}
        [m, from, to, b] if m == "move" && to == "to" => {
            let (from, b) = (bar_arg(from, "tempo move")?, bar_arg(b, "tempo move")?);
            let Some(t) = song.tempos.iter().find(|t| t.bar == from).copied() else { return bad(format!("no tempo change at bar {from}")) };
            if from != b {
                let backup = song.clone();
                song.set_tempo(from, None, false)?;
                if let Err(e) = song.set_tempo(b, Some(t.bpm), t.ramp) {
                    *song = backup;
                    return Err(e.into());
                }
            }
        }
        [bar, v] => {
            let bar = bar_arg(bar, "tempo")?;
            if py::lower(v) == "off" {
                song.set_tempo(bar, None, false)?;
            } else {
                let bpm = num(v, "bpm", &["bpm"], None, None)?;
                song.set_tempo(bar, Some(Num::f(bpm)), false)?;
            }
        }
        [bar, v, r] if py::lower(r) == "ramp" => {
            let bar = bar_arg(bar, "tempo")?;
            let bpm = num(v, "bpm", &["bpm"], None, None)?;
            song.set_tempo(bar, Some(Num::f(bpm)), true)?;
        }
        _ => return bad("use: tempo <bar> <bpm> [ramp], tempo <bar> off or tempo move <bar> to <bar>"),
    }
    Ok(vec![tempo_line(song)])
}

fn c_signature(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    match a {
        [] => {}
        [m, from, to, b] if m == "move" && to == "to" => {
            let (from, b) = (bar_arg(from, "signature move")?, bar_arg(b, "signature move")?);
            let Some(t) = song.sigs.iter().find(|t| t.bar == from).copied() else { return bad(format!("no time signature change at bar {from}")) };
            if from != b {
                let backup = song.clone();
                song.set_signature(from, None)?;
                if let Err(e) = song.set_signature(b, Some((t.num, t.den))) {
                    *song = backup;
                    return Err(e.into());
                }
            }
        }
        [bar, v] => {
            let bar = bar_arg(bar, "signature")?;
            if py::lower(v) == "off" {
                song.set_signature(bar, None)?;
            } else {
                let r = rx!(r"\A(\d+)/(\d+)\z");
                let Some(m) = r.captures(v) else { return bad(format!("signature: '{v}' should be like 7/8")) };
                let (n, d) = (m[1].parse::<i64>().unwrap_or(i64::MAX), m[2].parse::<i64>().unwrap_or(i64::MAX));
                song.set_signature(bar, Some((n, d)))?;
            }
        }
        _ => return bad("use: signature <bar> <n>/<d>, signature <bar> off or signature move <bar> to <bar>"),
    }
    Ok(vec![signature_line(song)])
}

// ---------------------------------------------------------------- song markers
pub(crate) fn marker_line(song: &Song) -> String {
    if song.markers.is_empty() {
        return "markers: none".to_string();
    }
    let parts: Vec<String> = song.markers.iter().map(|m| format!("bar {} {}", m.bar, py::json_str(&m.name, false))).collect();
    format!("markers: {}", parts.join(", "))
}

fn c_marker(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    match a {
        [] => {}
        [m, from, to, b] if m == "move" && to == "to" => {
            let (from, b) = (bar_arg(from, "marker move")?, bar_arg(b, "marker move")?);
            song.move_marker(from, b)?;
        }
        [bar, v] => {
            let bar = bar_arg(bar, "marker")?;
            if py::lower(v) == "off" {
                song.set_marker(bar, None)?;
            } else {
                song.set_marker(bar, Some(v.clone()))?;
            }
        }
        _ => return bad("use: marker <bar> <name>, marker <bar> off or marker move <bar> to <bar>"),
    }
    Ok(vec![marker_line(song)])
}

// ---------------------------------------------------------------- library
fn empty_val(v: &PyVal) -> bool {
    matches!(v, PyVal::None) || matches!(v, PyVal::List(l) if l.is_empty()) || matches!(v, PyVal::Str(x) if x.is_empty())
}

fn c_find(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if a.is_empty() {
        return bad("say what to look for, like: find 808");
    }
    if a[0] == "plugin" || a[0] == "plugins" {
        return super::plugins::list_lines(s, &a[1..]);
    }
    let be = s.backends.clone();
    let mut be = be.borrow_mut();
    let lib = &mut be.library;
    let mut kw = lib.parse_query(a)?;
    if matches!(kw.get("kind"), Some(PyVal::Str(k)) if k.to_lowercase().starts_with("instrument")) {
        return bad("find lists samples; for an instrument use: instruments <the sound the part needs>");
    }
    let mut note = String::new();
    let song_key = s.song.as_ref().map(|x| x.info.key.clone()).filter(|k| !k.is_empty());
    if !kw.get("key").map(|v| v.truthy()).unwrap_or(false) {
        if let Some(k) = &song_key {
            kw.insert("key".into(), PyVal::Str(k.clone()));
            note = format!(" (in {k}; key=any for every key)");
        }
    }
    if matches!(kw.get("key"), Some(PyVal::Str(k)) if ["any", "none", "all"].contains(&k.as_str())) {
        kw.insert("key".into(), PyVal::None);
    }
    if !kw.contains_key("limit") {
        kw.insert("limit".into(), PyVal::Int(10));
    }
    kw.retain(|_, v| !empty_val(v));
    let mut found = lib.search(&kw)?;
    if found.total == 0 && !note.is_empty() {
        kw.shift_remove("key");
        found = lib.search(&kw)?;
        note = format!(" (none in {}; these are in other keys: tune or pitch them)", song_key.unwrap());
    }
    let (rows, total) = (&found.rows, found.total);
    let said: Vec<String> = if found.unused.is_empty() { vec![] } else { vec![format!("No name and no measurement matched: {}. Say it another way.", found.unused.join(", "))] };
    if total == 0 {
        let mut out = vec![if said.is_empty() { format!("no match{note}; try fewer words") } else { format!("no match{note}") }];
        out.extend(said);
        return Ok(out);
    }
    let num = |k: &str| kw.get(k).and_then(PyVal::as_num).map_or(0, |v| v.max(0.0) as usize);
    let (limit, page) = (num("limit"), num("page").max(1));
    if rows.is_empty() {
        // a page after the last one
        let mut out = vec![format!("no rows on page {page}{note}: the last page is {}", (total + limit - 1) / limit.max(1))];
        out.extend(said);
        return Ok(out);
    }
    let show_tune = kw.get("key").map(|v| v.truthy()).unwrap_or(false);
    let table = lib.table(rows, show_tune)?;
    let first = if limit > 0 { (page - 1) * limit + 1 } else { 1 };
    let mut out = vec![if rows.len() < total {
        format!("{first}-{} of {total} samples that fit{note}:", first + rows.len() - 1)
    } else if total == 1 {
        format!("1 sample that fits{note}:")
    } else {
        format!("{total} samples that fit{note}:")
    }];
    out.extend(table.split('\n').map(|x| x.to_string()));
    out.extend(said);
    if limit > 0 && page * limit < total {
        let asked: Vec<String> = a.iter().filter(|x| !x.to_lowercase().starts_with("page=")).cloned().collect();
        out.push(format!("Next rows: find {} page={}", super::join_tokens(&asked), page + 1));
    }
    Ok(out)
}

/// A library id, or a unique tail of one ('sparky_808_eb'). -> record or None.
pub(super) fn resolve_library_id(s: &Session, text: &str) -> CR<Option<PyVal>> {
    let be = s.backends.clone();
    let mut be = be.borrow_mut();
    let lib = &mut be.library;
    if let Some(r) = lib.get(text)? {
        if r.truthy() {
            return Ok(Some(r));
        }
    }
    let ids = lib.ids()?;
    let low = py::lower(text);
    let mut hits: Vec<&String> = ids.iter().filter(|i| py::lower(i).ends_with(&format!("/{low}"))).collect();
    if hits.is_empty() {
        hits = ids.iter().filter(|i| py::lower(i).contains(&low)).collect();
    }
    if hits.len() == 1 {
        return Ok(lib.get(hits[0])?);
    }
    if hits.len() > 1 {
        return bad(format!(
            "'{text}' matches {} library samples ({}{}); give more of the id",
            hits.len(),
            hits.iter().take(4).map(|h| h.as_str()).collect::<Vec<_>>().join(", "),
            if hits.len() > 4 { ", ..." } else { "" }
        ));
    }
    Ok(None)
}

/// `rec[k]` (KeyError when missing).
pub(super) fn rget<'a>(rec: &'a PyVal, k: &str) -> CR<&'a PyVal> {
    rec.get(k).ok_or_else(|| CmdError::Bad(k.to_string()))
}

/// `f"{v:.{n}f}"` of a record value.
fn rf(v: &PyVal, n: usize, line: u32) -> CR<String> {
    match v {
        PyVal::Int(i) => Ok(py::f(*i as f64, n)),
        PyVal::Float(x) => Ok(py::f(*x, n)),
        PyVal::Bool(b) => Ok(py::f(*b as i64 as f64, n)),
        PyVal::None => Err(CmdError::Internal(format!("TypeError: unsupported format string passed to NoneType.__format__ (at commands.py:{line})"))),
        PyVal::Str(_) => bad("Unknown format code 'f' for object of type 'str'"),
        PyVal::List(_) => Err(CmdError::Internal(format!("TypeError: unsupported format string passed to list.__format__ (at commands.py:{line})"))),
        PyVal::Dict(_) => Err(CmdError::Internal(format!("TypeError: unsupported format string passed to dict.__format__ (at commands.py:{line})"))),
    }
}

fn or_dash(v: Option<&PyVal>) -> String {
    match v {
        Some(x) if x.truthy() => x.str(),
        _ => "-".into(),
    }
}

/// `export midi <file> [<bars>]`: the song's notes as a Standard MIDI file.
/// `export wav16|wav|wav32f|mp3|flac|ogg [<bars>] [folder=<dir>] [stems=...] [rate=<Hz>] [dither=off|tpdf] [kbps=<n>] [loop]`: the song's audio.
fn c_export(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    s.need()?;
    const USAGE: &str = "export midi <file> [<bars>] | export wav16|wav|wav32f|mp3|flac|ogg [<bars>] [folder=<dir>] [stems=none|outputs|tracks] [rate=<Hz>] [dither=off|tpdf] [kbps=<n>] [loop|loop=<seconds>]";
    let Some(word) = a.first().map(|w| w.as_str()) else { return bad(USAGE) };
    if word != "midi" {
        return export_audio(s, word, &a[1..]);
    }
    if a.len() < 2 || a.len() > 3 {
        return bad("export midi <file> [<bars>]");
    }
    let song = s.song.as_ref().unwrap();
    let (first, last) = match a.get(2) {
        Some(w) => {
            let (f, l, _) = parse_where(w, song)?;
            (f, l)
        }
        None => (1, song.info.bars),
    };
    let m = crate::midifile::export(song, first, last).map_err(CmdError::Bad)?;
    let mut path = std::path::PathBuf::from(&a[1]);
    if path.extension().is_none() {
        path.set_extension("mid");
    }
    if path.parent().map(|p| p.as_os_str().is_empty()).unwrap_or(true) {
        path = s.layout().renders.join("export").join(path);
    }
    if let Some(d) = path.parent() {
        io(std::fs::create_dir_all(d))?;
    }
    io(std::fs::write(&path, &m.bytes))?;
    let n = m.notes;
    Ok(vec![format!(
        "wrote {n} note{} on {} track{}, bars {first}-{last}: {}",
        if n == 1 { "" } else { "s" },
        m.tracks,
        if m.tracks == 1 { "" } else { "s" },
        path.display()
    )])
}

/// The tail of `export ... loop` when no length is given, in seconds (`songrender::looped`).
const LOOP_TAIL_S: f64 = 10.0;
/// The longest tail of `export ... loop=<seconds>`.
const LOOP_TAIL_MAX_S: f64 = 60.0;

/// `export <format> [<bars>] [folder=<dir>] [stems=...] [loop]`: render the song once and write
/// the mix (and the stems) with the measure report, as File > Export audio does. With `loop`, the
/// files are the bars as a seamless loop: only what the bars play, rendered on past the last bar
/// for `loop=` seconds (10 by default), that tail added onto the start. The song stays as it is.
fn export_audio(s: &mut Session, word: &str, a: &[String]) -> CR<Vec<String>> {
    use crate::export::{Dither, ExportOptions, ExportSpec, Format, NoCtl, Stems};
    let format = match word {
        "wav16" => Format::Wav16,
        "wav" => Format::Wav24,
        "wav32f" => Format::Wav32f,
        "mp3" => Format::Mp3,
        "flac" => Format::Flac,
        "ogg" => Format::Ogg,
        _ => return bad(format!("export {word}: the formats are midi, wav16, wav, wav32f, mp3, flac and ogg")),
    };
    let song = s.song.as_ref().unwrap();
    let (mut first, mut last) = (1, song.info.bars);
    let mut folder = None;
    let mut stems = Stems::None;
    let mut ranged = false;
    let mut options = ExportOptions::default();
    let mut loop_tail_s = None;
    for w in a {
        if w == "loop" {
            loop_tail_s = Some(LOOP_TAIL_S);
        } else if let Some(v) = w.strip_prefix("loop=") {
            let t = v.to_ascii_lowercase();
            let s = t.trim_end_matches('s').parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0 && *x <= LOOP_TAIL_MAX_S);
            let Some(s) = s else { return bad(format!("loop= is the seconds of tail added onto the start: more than 0, at most {}", py::g(LOOP_TAIL_MAX_S))) };
            loop_tail_s = Some(s);
        } else if let Some(v) = w.strip_prefix("rate=") {
            let t = v.to_ascii_lowercase();
            let t = t.trim_end_matches("hz").trim_end_matches('k');
            let hz = t.parse::<f64>().ok().filter(|x| x.is_finite() && *x > 0.0).map(|x| if x < 1000.0 { x * 1000.0 } else { x });
            let Some(hz) = hz else { return bad("rate= is a number of Hz or kHz: 44100, 48000, 88200 or 96000 (44.1, 48, 88.2 or 96)") };
            options.rate = Some(hz.round() as u32);
        } else if let Some(v) = w.strip_prefix("dither=") {
            options.dither = Some(match v {
                "off" => Dither::Off,
                "tpdf" => Dither::Tpdf,
                _ => return bad("dither= is off or tpdf"),
            });
        } else if let Some(v) = w.strip_prefix("kbps=") {
            let Ok(k) = v.parse::<u32>() else { return bad("kbps= is a number: 128, 192, 256 or 320") };
            options.kbps = Some(k);
        } else if let Some(v) = w.strip_prefix("folder=") {
            folder = Some(std::path::PathBuf::from(v));
        } else if let Some(v) = w.strip_prefix("stems=") {
            stems = match v {
                "none" => Stems::None,
                "outputs" => Stems::Outputs,
                "tracks" => Stems::Tracks,
                _ => return bad("stems= is none, outputs or tracks"),
            };
        } else if !ranged && !w.contains('=') {
            let (f, l, _) = parse_where(w, song)?;
            (first, last) = (f, l);
            ranged = true;
        } else {
            return bad(format!("export {word}: unexpected '{w}'; export {word} [<bars>] [folder=<dir>] [stems=none|outputs|tracks] [rate=<Hz>] [dither=off|tpdf] [kbps=<n>] [loop|loop=<seconds>]"));
        }
    }
    let dir = folder.unwrap_or_else(|| s.layout().renders.join("export"));
    options.resolve(format).map_err(|e| CmdError::Bad(format!("export {word}: {e}")))?;
    let spec = ExportSpec { name: s.name.clone(), format, first, last, stems, dir, options, loop_tail_s };
    // a loop renders only what its bars play: the tail after them is what the next pass hears
    let cut = if loop_tail_s.is_some() { Some(super::loop_song(s, first, last)?) } else { None };
    let be = s.backends.clone();
    let _ = s.plugins.borrow_mut().render_notes();
    let song = cut.as_ref().unwrap_or_else(|| s.song.as_ref().unwrap());
    let report = be.borrow_mut().render.export(song, &spec, &mut NoCtl).map_err(|e| CmdError::Bad(e.to_string()))?;
    let mut out = vec![format!(
        "exported bars {}-{} as {} ({} s, {} LUFS, true peak {} dBTP): {}",
        report.first,
        report.last,
        word,
        crate::py::f(report.audio_s, 1),
        crate::py::f(report.lufs, 1),
        crate::py::f(report.true_peak, 1),
        report.files.first().map(|f| f.display().to_string()).unwrap_or_default()
    )];
    let n = report.files.len().saturating_sub(2);
    if n > 0 {
        out.push(format!("{n} stem file{}", pl(n)));
    }
    out.extend(s.plugins.borrow_mut().render_notes());
    Ok(out)
}

fn c_audition(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if a.is_empty() {
        return bad("name a song sample or a library id");
    }
    let name = &a[0];
    if s.song.as_ref().map(|x| x.samples.contains_key(base_of(name))).unwrap_or(false) {
        let info = sample_info(s, name)?;
        let out_dir = s.layout().renders.join("audition");
        std::fs::create_dir_all(&out_dir).map_err(|e| CmdError::Bad(e.to_string()))?;
        let f = out_dir.join(format!("{}.wav", name.replace('.', "_")));
        let be = s.backends.clone();
        be.borrow_mut().samples.write_wav(s.song.as_ref().unwrap(), name, &f)?;
        return Ok(vec![info, format!("wrote {}", f.display())]);
    }
    let Some(rec) = resolve_library_id(s, name)? else {
        let have = match &s.song {
            Some(x) => {
                let mut v: Vec<&String> = x.samples.keys().collect();
                v.sort();
                v.iter().map(|k| k.as_str()).collect::<Vec<_>>().join(", ")
            }
            None => "none".into(),
        };
        return bad(format!("'{name}' is not a song sample ({have}) or a library id (find lists ids)"));
    };
    let mut tune = String::new();
    if let Some(song) = s.song.as_ref().filter(|x| !x.info.key.is_empty()) {
        if rec.get("root_midi").map(|v| !matches!(v, PyVal::None)).unwrap_or(false) && rget(&rec, "kind")?.str() == "one_shot" {
            let rm = rec.get("root_midi").unwrap().as_num().ok_or_else(|| CmdError::Bad("could not convert string to float".into()))?;
            let kn = key_note(Some(rm), &song.info.key)?;
            tune = if kn.is_empty() { format!("; in {}", song.info.key) } else { format!("; {kn}") };
        }
    }
    let loud = rec.get("loudness").cloned().unwrap_or(PyVal::Float(f64::NAN));
    let line1 = format!(
        "{}: {} ({}), {} {}, {} s, peak {} dBFS, loudness {} LUFS",
        rget(&rec, "id")?.str(),
        rget(&rec, "name")?.str(),
        rget(&rec, "pack")?.str(),
        rget(&rec, "kind")?.str(),
        rget(&rec, "type")?.str(),
        rf(rget(&rec, "length_s")?, 2, 778)?,
        rf(rget(&rec, "peak_db")?, 1, 778)?,
        rf(&loud, 1, 813)?
    );
    let centroid = match rec.get("centroid_hz") {
        Some(v) if v.truthy() => v.clone(),
        _ => PyVal::Int(0),
    };
    let tags = match rget(&rec, "tags")? {
        PyVal::List(l) => l.iter().map(|t| t.str()).collect::<Vec<_>>().join(" "),
        PyVal::Str(t) => t.chars().map(|c| c.to_string()).collect::<Vec<_>>().join(" "),
        o => o.str(),
    };
    let line2 = format!(
        "key {}, root {}, bpm {}, brightness {} Hz, {}, tags {}{}",
        or_dash(rec.get("key")),
        or_dash(rec.get("root_note")),
        or_dash(rec.get("bpm")),
        rf(&centroid, 0, 815)?,
        rec.get("stereo").map(|v| v.str()).unwrap_or_default(),
        tags,
        tune
    );
    let mut out = vec![line1, line2];
    if let Some(u) = rec.get("use") {
        if u.truthy() {
            out.push(format!("use: {}", u.str()));
        }
    }
    Ok(out)
}

/// Build a song sample (or slice) and describe it in one line.
pub(crate) fn sample_info(s: &mut Session, name: &str) -> CR<String> {
    let song = s.need()?;
    s.renderer()?;
    let be = s.backends.clone();
    let mut be = be.borrow_mut();
    let smp = be.samples.build(song, name)?;
    let took = smp.build_s;
    let base = base_of(name);
    let sr = smp.sr as f64;
    let secs = smp.frames as f64 / sr;
    let pk = smp.peak_db;
    let mut parts = vec![format!("{} s ({} beats)", py::f(secs, 2), py::f(secs / song.beat_s(), 2))];
    if !name.contains('.') && !smp.slices.is_empty() {
        let lens: Vec<f64> = smp.slices.iter().map(|(a, b)| (*b as f64 - *a as f64) / sr / song.beat_s()).collect();
        let mx = lens.iter().cloned().fold(f64::NEG_INFINITY, f64::max);
        let mn = lens.iter().cloned().fold(f64::INFINITY, f64::min);
        let same = mx - mn < 0.02;
        parts.push(format!(
            "{} slices (0-{}){}",
            smp.slices.len(),
            smp.slices.len() - 1,
            if same { format!(" of {} beats", py::fmt_g_prec(lens[0], 2, false)) } else { String::new() }
        ));
    }
    let drum = looks_drum(&[name, last_part(&song.sample(base)?.from)]);
    if secs > 4.0 {
        let k = be.samples.chroma_key(song, name)?;
        match k.pc {
            Some(pc) if k.corr >= 0.6 => {
                // in the song's key or not: by the sound's own notes against the scale
                let read = if drum || song.info.key.is_empty() { None } else { be.samples.pitch_classes(song, name)? };
                let fits = match read.filter(|r| r.pitched >= crate::theory::CLEAR_PITCH) {
                    None => String::new(),
                    Some(r) => {
                        let scale = crate::theory::scale_mask(&song.info.key)?;
                        if crate::theory::outside_share(&r.pcs, &scale) < crate::theory::OUT_OF_KEY {
                            format!(" (in {})", song.info.key)
                        } else {
                            let out = crate::theory::strong_pcs(&crate::theory::unexplained(&r.pcs, &scale), 0.15);
                            format!(" (not {}: {} {} outside it)", song.info.key, crate::theory::pc_names(&out), if out.len() == 1 { "is" } else { "are" })
                        }
                    }
                };
                parts.push(format!("key reads {} {}{}", NOTE_NAMES[pc.rem_euclid(12) as usize], k.mode, fits));
            }
            _ => parts.push(st("no clear key")),
        }
    } else {
        let root = if secs >= 0.09 { be.samples.root_midi(song, name)? } else { None };
        match root {
            Some(r) => {
                let kn = if song.info.key.is_empty() { String::new() } else { key_note(Some(r), &song.info.key)? };
                parts.push(format!("root {}{}", note_name(Some(r), true), if !kn.is_empty() && !drum { format!(" ({kn})") } else { String::new() }));
            }
            None => parts.push(st("no clear pitch")),
        }
    }
    parts.push(format!("peak {} dBFS", py::pf(pk, 1)));
    if pk > 0.05 {
        parts.push(st("over 0 dBFS: add normalize or lower the clip gain"));
    }
    if took > 2.0 {
        parts.push(format!("built in {} s", py::f(took, 1)));
    }
    Ok(format!("{name}: {}", parts.join(", ")))
}

/// ['tune', 'D#1', 'trim', '0', '1.8s,', 'fade', 'out', '40ms'] -> ['tune D#1', 'trim 0 1.8s', 'fade out 40ms'].
/// A new edit starts at an edit name or after a comma.
pub fn split_edits(tokens: &[String]) -> Vec<String> {
    let mut edits: Vec<String> = vec![];
    let mut cur: Vec<String> = vec![];
    for t in tokens {
        if t == "," {
            if !cur.is_empty() {
                edits.push(cur.join(" "));
                cur.clear();
            }
            continue;
        }
        let end = t.ends_with(',') && !t.contains('=');
        let t = if end { t.trim_end_matches(',').to_string() } else { t.clone() };
        // `part <a> <b> reverse|gain|fade|normalize`: that word belongs to the part
        let in_part = cur.len() == 3 && cur[0] == "part";
        if crate::edit::is_op(&t) && !cur.is_empty() && !in_part {
            edits.push(cur.join(" "));
            cur.clear();
        }
        cur.push(t);
        if end {
            edits.push(cur.join(" "));
            cur.clear();
        }
    }
    if !cur.is_empty() {
        edits.push(cur.join(" "));
    }
    edits
}

/// A sample source: a file or a library id. A file inside a project folder is kept relative to it
/// (`samples/scream.wav`), so the project still plays when the folder moves; other files get
/// their full path.
pub(super) fn resolve_from(s: &Session, text: &str) -> CR<String> {
    if text == "resample" {
        return Ok(text.into());
    }
    let p = paths::pyp(text);
    let folder = if crate::layout::is_project(&s.path) { s.path.parent().map(|f| f.to_path_buf()) } else { None };
    let cands: Vec<PathBuf> = if p.is_absolute() {
        vec![p.clone()]
    } else {
        let mut v: Vec<PathBuf> = folder.iter().map(|f| f.join(&p)).collect();
        v.extend([std::env::current_dir().unwrap_or_default().join(&p), s.env.repo.join(&p), s.env.music().join(&p)]);
        v
    };
    for c in cands {
        if c.is_file() {
            let c = paths::resolve(&c);
            if let Some(f) = &folder {
                if let Some(rel) = relative_to(&c, &paths::resolve(f)) {
                    return Ok(rel);
                }
            }
            return Ok(paths::posix(&c));
        }
    }
    // a catalogue instrument is not a sample: say what loads an instrument
    let not_a_sample = |name: &str| {
        let words = name.replace(['_', '-'], " ");
        bad(format!("'instrument/{name}' is an instrument, not a sample: sample can't load it. Put an instrument on a track with: track set <track> instrument=\"<name>\" (instruments {words} lists the names)"))
    };
    if let Some(name) = text.strip_prefix("instrument/") {
        return not_a_sample(name);
    }
    if let Some(rec) = resolve_library_id(s, text)? {
        let id = rget(&rec, "id")?.str();
        if rec.get("kind").map(PyVal::str).as_deref() == Some("instrument") {
            return not_a_sample(id.trim_start_matches("instrument/"));
        }
        return Ok(id);
    }
    bad(format!("'{text}' is not a file or a library id (find lists ids; quote paths with spaces)"))
}

/// PurePath.relative_to(...).as_posix(), None when `p` is not inside `base`. Windows paths
/// compare without case, as pathlib does there.
fn relative_to(p: &Path, base: &Path) -> Option<String> {
    let norm = |c: std::path::Component| {
        let t = c.as_os_str().to_string_lossy().into_owned();
        if cfg!(windows) {
            t.replace('/', "\\").to_lowercase()
        } else {
            t
        }
    };
    let pc: Vec<std::path::Component> = p.components().collect();
    let bc: Vec<std::path::Component> = base.components().collect();
    if bc.len() > pc.len() || !bc.iter().zip(&pc).all(|(a, b)| norm(*a) == norm(*b)) {
        return None;
    }
    let rest: Vec<String> = pc[bc.len()..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    Some(if rest.is_empty() { ".".into() } else { rest.join("/") })
}

fn sample_line(n: &str, from: &str, edits: &[String]) -> String {
    format!("{n}: {}{}", last_part(from), if edits.is_empty() { String::new() } else { format!(" | {}", edits.join(", ")) })
}

fn c_sample(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need()?;
    if a.is_empty() {
        if song.samples.is_empty() {
            return Ok(vec![st("no samples yet (find, then sample <name> <id>)")]);
        }
        return Ok(song.samples.iter().map(|(n, sd)| sample_line(n, &sd.from, &sd.edits)).collect());
    }
    if a[0] == "remove" {
        let song = s.need_mut()?;
        for n in &a[1..] {
            song.remove_sample(n)?;
        }
        return Ok(vec![format!("removed sample {}", a[1..].join(", "))]);
    }
    let name = a[0].clone();
    if a.len() == 1 {
        if let Err(e) = song.sample(&name) {
            // not a song sample yet: the command that adds one
            let base = name.split('.').next().unwrap_or(&name);
            return bad(format!(
                "{e}. sample {base} alone shows a sample the song has. To add it: sample {base} <library id or file> (find {} lists the library ids)",
                base.replace(['_', '-'], " ")
            ));
        }
        return Ok(vec![sample_info(s, &name)?]);
    }
    if a[1] == "+" || a[1] == "add" {
        let sd = song.sample(&name)?.clone();
        let mut e = sd.edits.clone();
        e.extend(split_edits(&a[2..]));
        s.need_mut()?.set_sample(&name, &sd.from, e)?;
    } else if a[1] == "edits" {
        let sd = song.sample(&name)?.clone();
        s.need_mut()?.set_sample(&name, &sd.from, split_edits(&a[2..]))?;
    } else {
        let src = a[1].clone();
        if song.samples.contains_key(&src) && src != name {
            let other = song.samples[&src].clone();
            let mut e = other.edits.clone();
            e.extend(split_edits(&a[2..]));
            s.need_mut()?.set_sample(&name, &other.from, e)?;
        } else if src == "resample" && a.get(2).map(|x| x.as_str()) != Some("resample") {
            let mut t = vec![st("resample")];
            t.extend(a[2..].iter().cloned());
            s.need_mut()?.set_sample(&name, "resample", split_edits(&t))?;
        } else {
            let from = resolve_from(s, &src)?;
            s.need_mut()?.set_sample(&name, &from, split_edits(&a[2..]))?;
        }
    }
    let sd = s.need()?.sample(&name)?.clone();
    let head = format!("sample {name} = {}{}", last_part(&sd.from), if sd.edits.is_empty() { String::new() } else { format!(" | {}", sd.edits.join(", ")) });
    let mut out = vec![head, sample_info(s, &name)?];
    out.extend(super::slice::words_after_chop(s, &name)?);
    Ok(out)
}

fn c_synth(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need()?;
    if a.is_empty() {
        if song.info.genre.is_empty() {
            return Ok(vec![st("no genre yet: synth sounds come from the genre (song genre=riddim)")]);
        }
        let f = s.env.music().join("sound_recipes").join(format!("{}.toml", song.info.genre));
        if !f.exists() {
            return Ok(vec![format!("no synth sounds for the genre '{}' yet", song.info.genre)]);
        }
        let text = py::read_text(&f).map_err(|e| CmdError::Bad(e.to_string()))?;
        let rec: toml::Table = text.parse().map_err(|e: toml::de::Error| CmdError::Bad(e.to_string()))?;
        return Ok(synth_parts(&rec));
    }
    if a.len() < 2 {
        return bad("give a name and a part, like: synth growl1 growl");
    }
    let (name, part) = (a[0].clone(), a[1].clone());
    let rest = &a[2..];
    let k = rest.iter().position(|t| crate::edit::is_op(t)).unwrap_or(rest.len());
    let x = split_args(&rest[..k], &[], Some(&["recipe", "note", "beats", "seed"]))?;
    let mut spec = vec![st("resample"), st("synth"), part];
    for (key, v) in &x.kv {
        spec.push(format!("{key}={v}"));
    }
    if !x.pos.is_empty() {
        spec.push(format!("words={}", x.pos.join(",")));
    }
    let mut edits = vec![spec.join(" ")];
    edits.extend(split_edits(&rest[k..]));
    s.need_mut()?.set_sample(&name, "resample", edits)?;
    let t0 = std::time::Instant::now();
    let line = sample_info(s, &name)?;
    let mut out = vec![format!("synth {name}: {} ({} s)", spec[2..].join(" "), py::f(t0.elapsed().as_secs_f64(), 1)), line];
    out.extend(super::slice::words_after_chop(s, &name)?);
    Ok(out)
}

/// A genre's sounds file as `synth` lists it, in file order: each synth part with its recipes,
/// the drum pieces, and each instrument part with its instruments.
fn synth_parts(rec: &toml::Table) -> Vec<String> {
    let mut out = vec![];
    for (part, v) in rec {
        match (part.as_str(), v) {
            ("drums", toml::Value::Table(t)) => out.push(format!("drums: {}", t.keys().map(|k| format!("drums.{k}")).collect::<Vec<_>>().join(", "))),
            ("instruments", toml::Value::Table(t)) => {
                for (p, ids) in t {
                    let ids: Vec<&str> = ids.as_array().map(|a| a.iter().filter_map(|x| x.as_str()).collect()).unwrap_or_default();
                    out.push(format!("{p}: {}", ids.join(", ")));
                }
            }
            (_, toml::Value::Table(t)) => out.push(format!("{part}: {}", t.keys().map(|k| k.as_str()).collect::<Vec<_>>().join(", "))),
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------- tracks
enum TV {
    F(f64),
    S(String),
    B(bool),
    Swing(Option<Num>),
    Accent(Vec<Num>),
}

/// `swing=<50-80>|none`.
fn swing_arg(v: &str) -> CR<Option<Num>> {
    if v == "none" {
        return Ok(None);
    }
    super::patterns::parse_swing(v).map(Some)
}

/// `accent="1 .6 .8 .6"|none`: velocity scales, one a step.
fn accent_arg(v: &str) -> CR<Vec<Num>> {
    if v == "none" {
        return Ok(vec![]);
    }
    let words: Vec<&str> = v.split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).collect();
    let oops = || format!("accent= is a list of velocity scales from 0 to {}, one a step (like accent=\"1 .6 .8 .6\"), or none; got '{v}'", py::g(crate::song::ACCENT_MAX));
    if words.is_empty() || words.len() > crate::song::ACCENT_LEN_MAX {
        return bad(oops());
    }
    let mut out = vec![];
    for w in words {
        match py::parse_float(w) {
            Some(x) if (0.0..=crate::song::ACCENT_MAX).contains(&x) => out.push(Num::f(x)),
            _ => return bad(oops()),
        }
    }
    Ok(out)
}

/// `key="E major"|none` on a clip.
fn key_arg(v: &str) -> CR<String> {
    if v == "none" {
        return Ok(String::new());
    }
    crate::song::key_root_mode(v).map_err(CmdError::Bad)?;
    Ok(v.to_string())
}

/// The swing and accent words of a listing.
fn feel_bits(bits: &mut Vec<String>, swing: Option<Num>, accent: &[Num]) {
    if let Some(s) = swing {
        bits.push(format!("swing {}", py::g(s.v)));
    }
    if !accent.is_empty() {
        bits.push(format!("accent {}", accent.iter().map(|a| py::g(a.v)).collect::<Vec<_>>().join(" ")));
    }
}

fn track_kw(kv: &IndexMap<String, String>, fl: &BTreeSet<String>) -> CR<IndexMap<&'static str, TV>> {
    let mut kw: IndexMap<&'static str, TV> = IndexMap::new();
    for (k, v) in kv {
        match k.as_str() {
            "vol" | "volume" | "volume_db" | "db" => {
                kw.insert("volume_db", TV::F(num(v, "volume", &["db"], Some(-120.0), Some(12.0))?));
            }
            "pan" => {
                kw.insert("pan", TV::F(track_pan(v)?));
            }
            "polarity" => {
                kw.insert("polarity", TV::B(match v.as_str() {
                    "on" | "true" => true,
                    "off" | "false" => false,
                    _ => return bad(format!("polarity '{v}': use on or off")),
                }));
            }
            "stereo" | "stereo_sep" => {
                kw.insert("stereo_sep", TV::F(num(v.trim_end_matches('%'), "stereo", &[], Some(-100.0), Some(100.0))?));
            }
            "swing" => {
                kw.insert("swing", TV::Swing(swing_arg(v)?));
            }
            "accent" => {
                kw.insert("accent", TV::Accent(accent_arg(v)?));
            }
            "job" => {
                if !["", "none"].contains(&v.as_str()) && engine::stem_balance::Job::stated(v).is_none() {
                    return bad(format!("job '{v}': use kick, drum, hat, bass, vocal, lead, pad or none"));
                }
                kw.insert("job", TV::S(if v == "none" { String::new() } else { v.clone() }));
            }
            "raw" => {
                kw.insert("raw", TV::S(if ["", "none"].contains(&py::strip(v)) { String::new() } else { py::strip(v).to_string() }));
            }
            "group" => {
                kw.insert("group", TV::S(if ["", "none", "master"].contains(&v.as_str()) { String::new() } else { v.clone() }));
            }
            "color" | "colour" => {
                let c = if ["", "none", "default"].contains(&v.as_str()) { String::new() } else { v.to_ascii_lowercase() };
                if !crate::song::color_ok(&c) {
                    return bad(format!("color '{v}': use #rrggbb, or color=none"));
                }
                kw.insert("color", TV::S(c));
            }
            _ => return bad(format!("unknown track option '{k}='; use vol=, pan=, group=, color=, job=, raw=, mute or unmute")),
        }
    }
    if fl.contains("mute") {
        kw.insert("mute", TV::B(true));
    }
    if fl.contains("unmute") {
        kw.insert("mute", TV::B(false));
    }
    Ok(kw)
}

fn apply_track(t: &mut Track, kw: &IndexMap<&'static str, TV>) {
    for (k, v) in kw {
        match (*k, v) {
            ("volume_db", TV::F(x)) => t.volume_db = Num::f(*x),
            ("pan", TV::F(x)) => t.pan = Num::f(*x),
            ("group", TV::S(x)) => t.group = x.clone(),
            ("color", TV::S(x)) => t.color = x.clone(),
            ("job", TV::S(x)) => t.job = x.clone(),
            ("raw", TV::S(x)) => t.raw = x.clone(),
            ("mute", TV::B(x)) => t.mute = *x,
            ("polarity", TV::B(x)) => t.polarity = *x,
            ("stereo_sep", TV::F(x)) => t.stereo_sep = Num::f(*x),
            ("swing", TV::Swing(x)) => t.swing = *x,
            ("accent", TV::Accent(x)) => t.accent = x.clone(),
            _ => {}
        }
    }
}

/// `group=<name>` on `track add` and `track set`: makes the group track when no track has that
/// name. -> the reply line that says so. A name another kind of track has is refused.
fn ensure_group(song: &mut Song, track: &str, kw: &IndexMap<&'static str, TV>) -> CR<Option<String>> {
    let Some(TV::S(g)) = kw.get("group") else { return Ok(None) };
    if g.is_empty() {
        return Ok(None);
    }
    if g == track {
        return bad(format!("group={g}: a track can't feed itself"));
    }
    if song.has_track(g) {
        let kind = song.track(g)?.kind.clone();
        if kind != "group" {
            let what = if kind == "track" { "a plain track".to_string() } else { format!("a {kind} track") };
            return bad(format!("group={g}: '{g}' is {what}, not a group. Use another name for the group (group=<new name> makes it), or send to it: send {track} {g} <dB>"));
        }
        return Ok(None);
    }
    let mut t = Track::new(g);
    t.kind = st("group");
    song.add_track(t)?;
    Ok(Some(format!("made group {g} (it had no track; {track} feeds it)")))
}

fn track_line(song: &Song, t: &Track) -> String {
    let mut bits: Vec<String> = vec![if t.kind != "track" { t.kind.clone() } else { String::new() }];
    bits.push(format!("vol {} dB", py::pg(t.volume_db.v)));
    if t.pan.v != 0.0 {
        bits.push(format!("pan {}", py::pg(t.pan.v)));
    }
    if t.mute {
        bits.push(st("muted"));
    }
    if !t.color.is_empty() {
        bits.push(format!("color {}", t.color));
    }
    if t.polarity {
        bits.push(st("polarity flipped"));
    }
    if t.stereo_sep.v != 0.0 {
        bits.push(format!("stereo {}%", py::pg(t.stereo_sep.v)));
    }
    feel_bits(&mut bits, t.swing, &t.accent);
    if !t.job.is_empty() {
        bits.push(format!("job {}", t.job));
    }
    if !t.raw.is_empty() {
        bits.push(format!("raw on purpose: {}", t.raw));
    }
    if let Some((p, b)) = t.output_source() {
        bits.push(format!("plays {p} output {b}"));
    }
    bits.push(format!("-> {}", if t.group.is_empty() { "master" } else { &t.group }));
    if !t.sends.is_empty() {
        bits.push(format!("sends {}", t.sends.iter().map(|(r, d)| format!("{r} {} dB{}", py::pg(d.v), if t.pre_sends.contains(r) { " pre" } else { "" })).collect::<Vec<_>>().join(", ")));
    }
    if !t.sidechain.is_empty() {
        let depth = t.sidechain.get("depth_db").and_then(|v| v.as_num()).unwrap_or(6.0);
        bits.push(format!("ducked by {} {} dB", t.sc_from().unwrap_or_default(), py::g(depth)));
    }
    if !t.instrument.is_empty() {
        if let Some(p) = song.plugins.get(&t.instrument) {
            bits.push(format!("instrument {}", super::plugins::desc_text(p)));
        }
    }
    if !t.layer.is_empty() {
        if let Ok(l) = super::layer::layer_line(song, &t.name) {
            bits.push(format!("layer {}", l.split_once(": ").map(|x| x.1.to_string()).unwrap_or(l)));
        }
    }
    if !t.arp.is_empty() {
        if let Ok(l) = super::layer::arp_line(song, &t.name) {
            bits.push(l.split_once(": ").map(|x| x.1.to_string()).unwrap_or(l));
        }
    }
    if !t.frozen.is_empty() {
        bits.push("frozen".to_string());
    }
    if !t.fx.is_empty() {
        bits.push(format!("fx: {}", t.fx.iter().map(|f| super::plugins::chain_entry(song, f)).collect::<Vec<_>>().join(" | ")));
    }
    let n = song.clips_on(&t.name).len();
    if t.kind == "track" {
        bits.push(format!("{n} clip{}", pl(n)));
    }
    format!("{}: {}", t.name, bits.into_iter().filter(|b| !b.is_empty()).collect::<Vec<_>>().join(", "))
}

fn c_track(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    if a.is_empty() {
        let v: Vec<String> = song.tracks.iter().map(|t| track_line(song, t)).collect();
        return Ok(if v.is_empty() { vec![st("no tracks yet")] } else { v });
    }
    let mut a: Vec<String> = a.to_vec();
    let mut sub = a[0].clone();
    // `track mute <track>` and `track unmute <track>` are `track set <track> mute|unmute`; a
    // track called mute keeps the name when the next word isn't a track
    if (sub == "mute" || sub == "unmute") && a.len() >= 2 && (!song.has_track(&sub) || song.has_track(&a[1])) {
        let mut b = vec![st("set"), a[1].clone(), sub.clone()];
        b.extend(a[2..].iter().cloned());
        a = b;
        sub = st("set");
    }
    if super::freeze::WORDS.contains(&sub.as_str()) && a.len() == 2 && (!song.has_track(&sub) || song.has_track(&a[1])) {
        let name = a[1].clone();
        return super::freeze::run(s, &sub, &name);
    }
    if super::layer::WORDS.contains(&sub.as_str()) && a.len() >= 2 && (!song.has_track(&sub) || song.has_track(&a[1])) {
        return super::layer::run(s, &sub.clone(), &a);
    }
    if !["add", "set", "remove", "rename", "move"].contains(&sub.as_str()) {
        if song.has_track(&sub) {
            if a.len() == 1 {
                return Ok(vec![track_line(song, song.track(&sub)?)]);
            }
            sub = st("set");
            a.insert(0, st("set"));
        } else if sub == "mute" || sub == "unmute" || super::freeze::WORDS.contains(&sub.as_str()) {
            return bad(format!("track {sub} needs a track name: track {sub} <track>"));
        } else {
            return bad(format!("no track '{sub}'; add it with: track add {sub}"));
        }
    }
    if a.len() < 2 {
        return bad(format!("track {sub} needs a track name"));
    }
    let name = a[1].clone();
    // instrument="<instrument name>", instrument=plugin:"<name>" [format=], or instrument=synth|drums|sampler [preset=] [sample=]
    // [pads=] [pad<n>=]: after the track's other options
    let mut inst: Option<String> = None;
    let mut inst_fmt: Option<String> = None;
    let mut inst_opts: Vec<String> = vec![];
    if sub == "add" || sub == "set" {
        let mut keep = a[..2].to_vec();
        for w in &a[2..] {
            let lw = py::lower(w);
            let pad = lw.split_once('=').map(|(k, _)| k.len() > 3 && k.starts_with("pad") && k[3..].chars().all(|c| c.is_ascii_digit())).unwrap_or(false);
            if lw.starts_with("instrument=") {
                inst = Some(w["instrument=".len()..].to_string());
            } else if lw.starts_with("format=") {
                inst_fmt = Some(w["format=".len()..].to_string());
            } else if lw.starts_with("preset=") || lw.starts_with("sample=") || lw.starts_with("pads=") || pad {
                inst_opts.push(w.clone());
            } else {
                keep.push(w.clone());
            }
        }
        if inst_fmt.is_some() && inst.is_none() {
            return bad("format= goes with instrument=plugin:\"<name>\"");
        }
        if let (Some(o), None) = (inst_opts.first(), &inst) {
            // preset= alone on a track with a plugin instrument loads the plugin's preset
            let hosted = s.need()?.instrument(&a[1]).map(|p| !p.is_builtin()).unwrap_or(false);
            if hosted && sub == "set" && inst_opts.len() == 1 && py::lower(o).starts_with("preset=") {
                let preset = format!("preset={}", py::strip(&o["preset=".len()..]));
                let mut out = vec![];
                if keep.len() > 2 {
                    out.extend(c_track(s, &keep)?);
                }
                out.extend(super::plugins::plugin_set(s, &a[1], None, &[preset])?);
                return Ok(out);
            }
            return bad(format!("'{o}' goes with instrument=synth, drums or sampler, or with a track's plugin instrument"));
        }
        a = keep;
    }
    if let Some(v) = inst {
        let only = a.len() == 2;
        let mut out = vec![];
        let mut made_group = None;
        if sub == "add" {
            let x = split_args(&a[2..], &["mute", "unmute"], None)?;
            if let Some(p) = x.pos.first() {
                return bad(format!("unexpected '{p}'"));
            }
            let kw = track_kw(&x.kv, &x.fl)?;
            let mut t = Track::new(&name);
            apply_track(&mut t, &kw);
            if !s.need()?.has_track(&name) {
                made_group = ensure_group(s.need_mut()?, &name, &kw)?;
            }
            s.need_mut()?.add_track(t)?;
        } else if !only {
            let x = split_args(&a[2..], &["mute", "unmute"], None)?;
            if let Some(p) = x.pos.first() {
                return bad(format!("unexpected '{p}'"));
            }
            let kw = track_kw(&x.kv, &x.fl)?;
            s.need()?.track(&name)?;
            made_group = ensure_group(s.need_mut()?, &name, &kw)?;
            s.need_mut()?.set_track(&name, |t| apply_track(t, &kw))?;
        }
        out.extend(super::plugins::set_instrument(s, &name, &v, inst_fmt.as_deref(), &inst_opts)?);
        let song = s.need()?;
        out.insert(0, format!("{}{}", if sub == "add" { "added " } else { "" }, track_line(song, song.track(&name)?)));
        out.extend(made_group);
        return Ok(out);
    }
    let song = s.need_mut()?;
    match sub.as_str() {
        "add" => {
            let x = split_args(&a[2..], &["mute", "unmute"], None)?;
            if let Some(p) = x.pos.first() {
                return bad(format!("unexpected '{p}'"));
            }
            let kw = track_kw(&x.kv, &x.fl)?;
            let mut t = Track::new(&name);
            apply_track(&mut t, &kw);
            let made = if song.has_track(&name) { None } else { ensure_group(song, &name, &kw)? };
            song.add_track(t)?;
            Ok(std::iter::once(format!("added {}", track_line(song, song.track(&name)?))).chain(made).collect())
        }
        "set" => {
            let x = split_args(&a[2..], &["mute", "unmute"], None)?;
            if let Some(p) = x.pos.first() {
                return bad(format!("unexpected '{p}'"));
            }
            let kw = track_kw(&x.kv, &x.fl)?;
            if kw.is_empty() {
                return bad("nothing to set; use vol=, pan=, group=, color=, mute or unmute");
            }
            song.track(&name)?;
            let made = ensure_group(song, &name, &kw)?;
            song.set_track(&name, |t| apply_track(t, &kw))?;
            Ok(std::iter::once(track_line(song, song.track(&name)?)).chain(made).collect())
        }
        "remove" => {
            let n = song.clips_on(&name).len();
            song.remove_track(&name, a[2..].iter().any(|x| x == "clips"))?;
            Ok(vec![format!("removed track {name}{}", if n > 0 { format!(" and its {n} clips") } else { String::new() })])
        }
        "move" => {
            // the order of the track list: rows in the editor, `show` and `track` list in this order
            let usage = "track move <name> before|after <track>, or track move <name> first|last";
            let at = a.get(2).map(|x| x.as_str());
            let other = a.get(3).cloned();
            let i = song.tracks.iter().position(|t| t.name == name).ok_or_else(|| CmdError::Bad(format!("no track '{name}'")))?;
            let t = song.tracks.remove(i);
            let j = match (at, &other) {
                (Some("first"), None) => 0,
                (Some("last"), None) => song.tracks.len(),
                (Some(w @ ("before" | "after")), Some(o)) => {
                    if *o == name {
                        song.tracks.insert(i, t);
                        return bad(format!("{name} can't move {w} itself"));
                    }
                    match song.tracks.iter().position(|x| &x.name == o) {
                        Some(k) => k + usize::from(w == "after"),
                        None => {
                            song.tracks.insert(i, t);
                            return bad(format!("no track '{o}'"));
                        }
                    }
                }
                _ => {
                    song.tracks.insert(i, t);
                    return bad(usage);
                }
            };
            song.tracks.insert(j, t);
            let k = song.tracks.iter().position(|x| x.name == name).unwrap();
            let next = |d: isize| song.tracks.get((k as isize + d) as usize).filter(|_| k as isize + d >= 0).map(|x| x.name.clone());
            Ok(vec![match (next(-1), next(1)) {
                (None, _) => format!("moved track {name}: now first"),
                (Some(b), Some(n)) => format!("moved track {name}: now between {b} and {n}"),
                (Some(b), None) => format!("moved track {name}: now last, after {b}"),
            }])
        }
        _ => {
            if a.len() < 3 {
                return bad("track rename <old> <new>");
            }
            song.rename_track(&name, &a[2])?;
            Ok(vec![format!("renamed track {name} to {}", a[2])])
        }
    }
}

fn c_group(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    if a.is_empty() {
        return bad("name the group, like: group drums kick clap");
    }
    let name = a[0].clone();
    if a.len() > 1 && a[1] == "remove" {
        for t in &a[2..] {
            if song.track(t)?.group != name {
                return bad(format!("{t} is not in group {name}"));
            }
            song.set_track(t, |x| x.group = String::new())?;
        }
        return Ok(vec![format!("{} now feed the master", a[2..].join(", "))]);
    }
    let x = split_args(&a[1..], &["mute", "unmute"], None)?;
    let mut made = false;
    if !song.has_track(&name) {
        let kw = track_kw(&x.kv, &x.fl)?;
        let mut t = Track::new(&name);
        t.kind = st("group");
        apply_track(&mut t, &kw);
        song.add_track(t)?;
        made = true;
    } else {
        let kind = song.track(&name)?.kind.clone();
        if kind != "group" {
            return bad(format!("'{name}' is a {kind} track, not a group"));
        }
        if !x.kv.is_empty() || !x.fl.is_empty() {
            let kw = track_kw(&x.kv, &x.fl)?;
            song.set_track(&name, |t| apply_track(t, &kw))?;
        }
    }
    for t in &x.pos {
        let n = name.clone();
        song.set_track(t, move |x| x.group = n)?;
    }
    let kids: Vec<&str> = song.children(&name).iter().map(|t| t.name.as_str()).collect();
    let g = song.track(&name)?;
    Ok(vec![format!(
        "{}group {name}: {} -> {}, vol {} dB",
        if made { "made " } else { "" },
        if kids.is_empty() { "no tracks yet".to_string() } else { kids.join(", ") },
        if g.group.is_empty() { "master" } else { &g.group },
        py::pg(g.volume_db.v)
    )])
}

/// `ungroup <group>`: the group's tracks go to where the group fed (the master or its own group),
/// keeping their places in the track list, and the group track goes with its effects and lanes.
/// All of it or nothing: a group another track keys a sidechain on stays as it was.
fn c_ungroup(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    if a.len() != 1 {
        return bad("ungroup <group>");
    }
    let name = a[0].clone();
    let g = song.track(&name)?;
    if g.kind != "group" {
        return bad(format!("'{name}' is a {} track, not a group", g.kind));
    }
    let parent = g.group.clone();
    let kids: Vec<String> = song.children(&name).iter().map(|t| t.name.clone()).collect();
    let mut next = song.clone();
    for k in &kids {
        let p = parent.clone();
        next.set_track(k, move |x| x.group = p)?;
    }
    next.remove_track(&name, true)?;
    *song = next;
    let to = if parent.is_empty() { "master".to_string() } else { format!("group {parent}") };
    Ok(vec![if kids.is_empty() { format!("removed group {name}") } else { format!("ungrouped {name}: {} -> {to}", kids.join(", ")) }])
}

fn c_return(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    if a.is_empty() {
        return bad("name the return, like: return verb reverb size=60% wet=100%");
    }
    let name = a[0].clone();
    let vol: Vec<&String> = a[1..].iter().filter(|x| py::lower(x).starts_with("vol=")).collect();
    let spec = a[1..].iter().filter(|x| !vol.contains(x)).cloned().collect::<Vec<_>>().join(" ");
    let mut kvm: IndexMap<String, String> = IndexMap::new();
    for v in &vol {
        let (k, val) = v.split_once('=').unwrap();
        kvm.insert(k.to_string(), val.to_string());
    }
    let kw = track_kw(&kvm, &BTreeSet::new())?;
    let mut fxl: Vec<String> = vec![];
    if !spec.is_empty() {
        let spec = fx::with_beats(&spec, song.tempo())?;
        fx::parse(&spec)?;
        fxl = vec![spec];
    }
    if song.has_track(&name) {
        let t = song.track(&name)?;
        if t.kind != "return" {
            return bad(format!("'{name}' is a {} track, not a return", t.kind));
        }
        let mut chain = t.fx.clone();
        let add = !fxl.is_empty();
        chain.extend(fxl);
        song.set_track(&name, |t| {
            apply_track(t, &kw);
            if add {
                t.fx = chain;
            }
        })?;
    } else {
        let mut t = Track::new(&name);
        t.kind = st("return");
        t.fx = fxl;
        apply_track(&mut t, &kw);
        song.add_track(t)?;
    }
    Ok(vec![track_line(song, song.track(&name)?)])
}

fn c_send(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    if a.len() < 3 || a.len() > 4 {
        return bad("send <track> <target track> <dB or off> [pre|post]");
    }
    let (me, to) = (&a[0], &a[1]);
    let mut sends = song.track(me)?.sends.clone();
    let mut pre = song.track(me)?.pre_sends.clone();
    let mode = |w: &str| w == "pre" || w == "post";
    if a[2] == "off" {
        if a.len() != 3 {
            return bad("send <track> <target track> off takes nothing after it");
        }
        if !sends.contains_key(to) {
            return bad(format!("{me} has no send to {to}"));
        }
        sends.shift_remove(to);
        pre.shift_remove(to);
        // a lane on the send goes with it
        let lane = crate::song::send_param(to);
        song.automation.retain(|l| !(l.track == *me && l.fx.is_none() && l.param == lane));
        song.automation_clips.retain(|c| !(c.track == *me && c.fx.is_none() && c.param == lane));
    } else {
        // `pre` or `post` alone changes the mode of the send there is; a level sets (or adds) it
        let (db, word) = if mode(&a[2]) {
            if a.len() != 3 {
                return bad("send <track> <target track> <dB or off> [pre|post]");
            }
            if !sends.contains_key(to) {
                return bad(format!("{me} has no send to {to}; give a level: send {me} {to} <dB> {}", a[2]));
            }
            (sends[to], Some(a[2].as_str()))
        } else {
            let db = Num::f(num(&a[2], "send level", &["db"], Some(-120.0), Some(6.0))?);
            let word = a.get(3).map(|w| w.as_str());
            if let Some(w) = word {
                if !mode(w) {
                    return bad(format!("send mode: {w}; use pre or post"));
                }
            }
            (db, word)
        };
        sends.insert(to.clone(), db);
        match word {
            Some("pre") => {
                pre.insert(to.clone());
            }
            Some(_) => {
                pre.shift_remove(to);
            }
            None => {}
        }
    }
    song.set_track(me, |t| {
        t.sends = sends;
        t.pre_sends = pre;
    })?;
    Ok(vec![track_line(song, song.track(me)?)])
}

fn c_sidechain(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    let mut x = split_args_at(a, 1, &["off"], Some(&["depth", "release", "attack", "from"]))?;
    if x.fl.contains("off") {
        for t in &x.pos {
            song.set_track(t, |t| t.sidechain = IndexMap::new())?;
        }
        return Ok(vec![format!("sidechain off on {}", x.pos.join(", "))]);
    }
    if let Some(i) = x.pos.iter().position(|p| p == "from") {
        if i + 1 >= x.pos.len() {
            return bad("from needs the key track");
        }
        x.kv.insert(st("from"), x.pos[i + 1].clone());
        x.pos.drain(i..i + 2);
    }
    let Some(from) = x.kv.get("from").cloned() else { return bad("say which track ducks them: ... from kick") };
    if x.pos.is_empty() {
        return bad("name the tracks to duck");
    }
    let mut sc: IndexMap<String, PyVal> = IndexMap::new();
    sc.insert(st("from"), PyVal::Str(from.clone()));
    if let Some(v) = x.kv.get("depth") {
        sc.insert(st("depth_db"), PyVal::Float(num_db(v, "depth")?));
    }
    if let Some(v) = x.kv.get("release") {
        sc.insert(st("release_ms"), PyVal::Float(num(v, "release", &["ms", "s"], None, None)?));
    }
    if let Some(v) = x.kv.get("attack") {
        sc.insert(st("attack_ms"), PyVal::Float(num(v, "attack", &["ms", "s"], None, None)?));
    }
    for t in &x.pos {
        let c = sc.clone();
        song.set_track(t, move |t| t.sidechain = c)?;
    }
    let full = |k: &str| -> f64 {
        sc.get(k).and_then(|v| v.as_num()).unwrap_or_else(|| SIDECHAIN_DEFAULTS.iter().find(|(n, _)| *n == k).unwrap().1)
    };
    Ok(vec![format!(
        "{} duck {} dB when {from} hits (attack {} ms, release {} ms)",
        x.pos.join(", "),
        py::g(full("depth_db")),
        py::g(full("attack_ms")),
        py::g(full("release_ms"))
    )])
}

// ---------------------------------------------------------------- effects
pub(super) fn fx_lines(song: &Song, track: &str) -> CR<Vec<String>> {
    let t = song.track(track)?;
    if t.fx.is_empty() {
        return Ok(vec![format!("{track}: no effects")]);
    }
    Ok(vec![format!(
        "{track} fx: {}",
        t.fx.iter().enumerate().map(|(i, sp)| format!("{}. {}", i + 1, super::plugins::chain_entry(song, sp))).collect::<Vec<_>>().join(" | ")
    )])
}

pub(super) fn cmd_fx_index_pub(chain: &[String], which: &str) -> CR<usize> {
    cmd_fx_index(chain, which)
}

fn first_word(sp: &str) -> CR<&str> {
    py::split(sp).first().copied().ok_or_else(|| CmdError::Internal("IndexError: list index out of range (at commands.py:1205)".into()))
}

fn cmd_fx_index(chain: &[String], which: &str) -> CR<usize> {
    if rx!(r"\A\d+\z").is_match(which) {
        let i: i64 = which.parse().unwrap_or(i64::MAX);
        if !(1 <= i && i <= chain.len() as i64) {
            return bad(format!("effect {i}: the chain has {} (fx <track> lists them)", chain.len()));
        }
        return Ok((i - 1) as usize);
    }
    let mut hits = vec![];
    for (i, sp) in chain.iter().enumerate() {
        if first_word(sp)? == which {
            hits.push(i);
        }
    }
    if hits.len() != 1 {
        return bad(format!(
            "effect '{which}' is {}",
            if hits.is_empty() { "not in the chain" } else { "in the chain more than once; use its number" }
        ));
    }
    Ok(hits[0])
}

/// A `pitchfix` spec with no `root` or `scale` takes what is missing from the song's key, so the
/// spec in the song says which notes it pulls to. A key mode other than major or minor becomes
/// `scale=custom` with its notes. Any other effect comes back as it is.
fn pitchfix_in_key(spec: &str, key: &str) -> CR<String> {
    let words: Vec<&str> = spec.split_whitespace().collect();
    if words.first() != Some(&"pitchfix") {
        return Ok(spec.to_string());
    }
    let value = |name: &str| words.iter().find_map(|w| w.split_once('=').filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v));
    let (root, scale) = (value("root"), value("scale"));
    // chromatic and custom name their own notes
    if (root.is_some() && scale.is_some()) || matches!(scale, Some("chromatic" | "custom")) {
        return Ok(spec.to_string());
    }
    if key.trim().is_empty() {
        return bad("pitchfix needs the song's key and this song has none. Set it, like: song key=\"A minor\". Or give root= and scale=.");
    }
    let (_, mode) = crate::theory::parse_key(key).map_err(CmdError::Bad)?;
    let (key_pc, _) = crate::theory::scale_pcs(key).map_err(CmdError::Bad)?;
    let root_name = root.map(str::to_string).unwrap_or_else(|| NOTE_NAMES[key_pc as usize].to_string());
    let mut out = spec.to_string();
    if root.is_none() {
        out.push_str(&format!(" root={root_name}"));
    }
    if scale.is_none() {
        if mode == "major" || mode == "minor" {
            out.push_str(&format!(" scale={mode}"));
        } else {
            let root_pc = NOTE_NAMES.iter().position(|n| *n == root_name).ok_or_else(|| CmdError::Bad(format!("root '{root_name}': use one of {}", NOTE_NAMES.join(", "))))? as i64;
            let steps = crate::theory::scale(&mode).unwrap_or(&[]);
            out.push_str(" scale=custom");
            const SWITCHES: [&str; 12] = ["note_c", "note_cs", "note_d", "note_ds", "note_e", "note_f", "note_fs", "note_g", "note_gs", "note_a", "note_as", "note_b"];
            for (pc, name) in SWITCHES.iter().enumerate() {
                let on = steps.iter().any(|s| (root_pc + s) % 12 == pc as i64);
                if !on {
                    out.push_str(&format!(" {name}=0"));
                }
            }
        }
    }
    Ok(out)
}

fn c_fx(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if a.first().map(|x| x == "list" || x == "help").unwrap_or(false) {
        if a.len() > 1 {
            let p = format!("{}:", a[1]);
            let v: Vec<String> = fx::describe().into_iter().filter(|l| l.starts_with(&p)).collect();
            return Ok(if v.is_empty() { vec![format!("no effect {}", a[1])] } else { v });
        }
        return Ok(fx::describe());
    }
    let song = s.need_mut()?;
    if a.is_empty() {
        return bad("name a track, like: fx bass_a add eq lowcut 120Hz");
    }
    let track = a[0].clone();
    let chain = song.track(&track)?.fx.clone();
    if a.len() == 1 {
        return fx_lines(song, &track);
    }
    let (mut sub, mut rest) = (a[1].clone(), a[2..].to_vec());
    if fx::is_effect(&sub) || sub == "plugin" {
        sub = st("add");
        rest = a[1..].to_vec();
    }
    if sub == "add" && rest.first().map(|w| w == "plugin").unwrap_or(false) {
        return super::plugins::fx_add(s, &track, &rest[1..]);
    }
    if sub == "key" {
        return super::plugins::fx_key(s, &track, &rest);
    }
    if sub == "show" {
        return super::controls::fx_show(s, &track, &rest);
    }
    if sub == "set" && rest.len() >= 2 && rest[0] == crate::song::INSTRUMENT_FX {
        if song.track(&track)?.instrument.is_empty() {
            return bad(format!("{track} has no plugin instrument"));
        }
        return super::plugins::plugin_set(s, &track, None, &rest[1..]);
    }
    if sub == "set" && rest.len() >= 2 {
        let i = cmd_fx_index(&chain, &rest[0])?;
        if crate::song::plugin_key_of(&chain[i]).is_some() {
            return super::plugins::plugin_set(s, &track, Some(i), &rest[1..]);
        }
    }
    match sub.as_str() {
        "add" => {
            let mut at = None;
            let mut keep = vec![];
            for x in &rest {
                if py::lower(x).starts_with("at=") {
                    at = Some(num(&x.chars().skip(3).collect::<String>(), "at", &[], None, None)? as i64);
                } else {
                    keep.push(x.clone());
                }
            }
            let spec = pitchfix_in_key(&fx::with_beats(&keep.join(" "), song.tempo())?, &song.info.key)?;
            fx::parse(&spec)?;
            song.add_fx(&track, &spec, at)?;
        }
        "set" => {
            if rest.len() < 2 {
                return bad("fx <track> set <n|effect> <values>");
            }
            let i = cmd_fx_index(&chain, &rest[0])?;
            let vals = &rest[1..];
            let spec = if fx::is_effect(&vals[0]) {
                let sp = pitchfix_in_key(&vals.join(" "), &song.info.key)?;
                fx::parse(&sp)?;
                sp
            } else {
                let mut eff = fx::parse(&chain[i])?;
                let mut pos: Vec<&str> = eff.kind.positional.to_vec();
                for v in vals {
                    let (k, val) = if let Some((k, val)) = v.split_once('=') {
                        (k.to_string(), val.to_string())
                    } else {
                        if pos.is_empty() {
                            return bad(format!("'{v}': name it like param=value ({})", eff.kind.params.iter().map(|p| p.name).collect::<Vec<_>>().join(", ")));
                        }
                        (pos.remove(0).to_string(), v.clone())
                    };
                    let p = eff.param(&k)?;
                    let pv = fx::parse_value_at(&val, p, Some(song.tempo()))?;
                    eff.set(&k, pv)?;
                }
                eff.spec()
            };
            let mut ch = chain.clone();
            ch[i] = spec;
            song.set_fx(&track, ch)?;
        }
        "remove" => {
            if rest.is_empty() {
                return bad("fx <track> remove <n|effect>");
            }
            let i = cmd_fx_index(&chain, &rest[0])?;
            song.remove_fx(&track, &FxRef::N(i as i64 + 1))?;
        }
        "bypass" | "enable" => {
            if rest.len() != 1 {
                return bad(format!("fx <track> {sub} <n|effect>"));
            }
            let i = cmd_fx_index(&chain, &rest[0])?;
            let mut eff = fx::parse(&chain[i])?;
            eff.bypass = sub == "bypass";
            let mut ch = chain.clone();
            ch[i] = eff.spec();
            song.set_fx(&track, ch)?;
        }
        "move" => {
            if rest.len() != 3 || rest[1] != "to" {
                return bad("fx <track> move <n|effect> to <n>");
            }
            let from = cmd_fx_index(&chain, &rest[0])?;
            if !rx!(r"\A\d+\z").is_match(&rest[2]) {
                return bad("fx <track> move <n|effect> to <n>");
            }
            let to = cmd_fx_index(&chain, &rest[2])?;
            song.move_fx(&track, from, to)?;
        }
        "clear" => {
            song.automation.retain(|x| !(x.track == track && x.fx.is_some()));
            song.automation_clips.retain(|x| !(x.track == track && x.fx.is_some()));
            song.set_fx(&track, vec![])?;
        }
        _ => return bad(format!("fx {track} {sub}: use add, set, show, remove, bypass, enable, move, key or clear")),
    }
    fx_lines(song, &track)
}

// ---------------------------------------------------------------- eq bands
// The eq has 8 bands in one effect (fx.rs, docs/model.md "The eq's bands"). Band 1 has the bare
// value names and bands 2 to 8 repeat them as b2_ to b8_. These commands work on a band by its number.

/// The name of band `n`'s value `field` in the eq.
fn eq_key(n: usize, field: &str) -> String {
    if n == 1 {
        field.to_string()
    } else {
        format!("b{n}_{field}")
    }
}

const EQ_GAINLESS: [&str; 3] = ["lowcut", "highcut", "notch"];

fn eq_mode(e: &fx::Effect, n: usize) -> String {
    match e.get(&eq_key(n, "mode")) {
        fx::Val::S(m) => m.clone(),
        fx::Val::F(_) => String::new(),
    }
}

fn eq_on(e: &fx::Effect, n: usize) -> bool {
    matches!(e.get(&eq_key(n, "on")), fx::Val::F(x) if *x > 0.0)
}

/// A band is in use when it is on, or its type, frequency, gain, Q or slope is not the default.
fn eq_used(e: &fx::Effect, n: usize) -> bool {
    eq_on(e, n)
        || ["mode", "freq", "gain", "q", "slope"].iter().any(|f| {
            let k = eq_key(n, f);
            *e.get(&k) != e.kind.param(&k).unwrap().default_val()
        })
}

/// Band `n` back to its defaults; band 1 is then off, since a lone `eq` has band 1 on.
fn eq_clear(e: &mut fx::Effect, n: usize) -> CR<()> {
    for f in ["mode", "freq", "gain", "q", "slope", "on"] {
        let k = eq_key(n, f);
        let d = e.kind.param(&k)?.default_val();
        e.set(&k, d)?;
    }
    if n == 1 {
        e.set("on", fx::Val::F(0.0))?;
    }
    Ok(())
}

/// Set band `n`'s value `field` from command text. An error names the band and the value as the
/// command does, not the effect's `b3_freq`.
fn eq_put(e: &mut fx::Effect, n: usize, field: &str, text: &str) -> CR<()> {
    let k = eq_key(n, field);
    let fix = |m: String| CmdError::Bad(format!("band {n}: {}", m.replace(&k, field)));
    let v = fx::parse_value(text, e.param(&k)?).map_err(fix)?;
    e.set(&k, v).map_err(fix)?;
    Ok(())
}

/// One line for a band: `2. bell 250Hz -3dB q=2 on`.
fn eq_text(e: &fx::Effect, n: usize) -> String {
    let show = |f: &str| {
        let k = eq_key(n, f);
        fx::fmt_value(e.get(&k), e.kind.param(&k).unwrap())
    };
    let mode = eq_mode(e, n);
    let mut parts = vec![format!("{n}."), mode.clone(), show("freq")];
    if !EQ_GAINLESS.contains(&mode.as_str()) {
        parts.push(show("gain"));
    }
    if mode == "lowcut" || mode == "highcut" {
        parts.push(format!("slope={}", show("slope")));
    } else {
        parts.push(format!("q={}", show("q")));
    }
    parts.push(if eq_on(e, n) { "on".into() } else { "off".into() });
    parts.join(" ")
}

fn eq_band_no(w: &str) -> CR<usize> {
    match w.parse::<usize>() {
        Ok(n) if (1..=fx::EQ_BANDS).contains(&n) => Ok(n),
        _ => bad(format!("band '{w}': use a number from 1 to {}", fx::EQ_BANDS)),
    }
}

/// A cut has no gain and no Q, a notch no gain, and only a cut has a slope: a value the band's type
/// would ignore is refused rather than kept.
fn eq_check(e: &fx::Effect, n: usize, given: &[&str]) -> CR<()> {
    let mode = eq_mode(e, n);
    let cut = mode == "lowcut" || mode == "highcut";
    if given.contains(&"gain") && EQ_GAINLESS.contains(&mode.as_str()) {
        return bad(format!("band {n} is a {mode}: it has no gain"));
    }
    if given.contains(&"q") && cut {
        return bad(format!("band {n} is a {mode}: it has no q; slope= sets how steep it is (12, 24, 36 or 48)"));
    }
    if given.contains(&"slope") && !cut {
        return bad(format!("band {n} is a {mode}: slope is for lowcut and highcut"));
    }
    Ok(())
}

fn c_eq(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    if a.is_empty() {
        return bad("name a track, like: eq bass add bell 250Hz -3dB");
    }
    let track = a[0].clone();
    let x = split_args(&a[1..], &[], Some(&["fx", "mode", "freq", "gain", "q", "slope"]))?;
    let mut chain = song.track(&track)?.fx.clone();
    let sub = x.pos.first().map(|w| py::lower(w)).unwrap_or_default();
    let mut done = vec![];
    // `add` on a track with no eq puts one at the end of the chain first (the same undo step)
    let mut made = false;
    let j = match x.kv.get("fx") {
        Some(w) => {
            let i = cmd_fx_index(&chain, w)?;
            if first_word(&chain[i])? != "eq" {
                return bad(format!("effect {w} on {track} is not an eq"));
            }
            i
        }
        None => {
            let hits: Vec<usize> = chain.iter().enumerate().filter(|(_, sp)| py::split(sp).first() == Some(&"eq")).map(|(i, _)| i).collect();
            match hits.len() {
                0 if sub == "add" => {
                    song.add_fx(&track, "eq", None)?;
                    chain = song.track(&track)?.fx.clone();
                    made = true;
                    chain.len() - 1
                }
                0 => return bad(format!("{track} has no eq yet: eq {track} add <mode> <freq> makes one with its first band (eq {track} add lowcut 30Hz)")),
                1 => hits[0],
                n => return bad(format!("{track} has {n} eq effects: name one with fx=<n>")),
            }
        }
    };
    let mut e = fx::parse(&chain[j])?;
    if made {
        // a new eq has band 1 on at its defaults: the band being added takes its place
        eq_clear(&mut e, 1)?;
        done.push(format!("{track} had no eq: added one as effect {}", j + 1));
    }
    match sub.as_str() {
        "" => {
            let lines: Vec<String> = (1..=fx::EQ_BANDS).filter(|n| eq_used(&e, *n)).map(|n| eq_text(&e, n)).collect();
            return Ok(if lines.is_empty() {
                vec![format!("{track} eq {}: no bands (eq {track} add bell 1kHz)", j + 1)]
            } else {
                std::iter::once(format!("{track} eq {}:", j + 1)).chain(lines).collect()
            });
        }
        "add" => {
            if x.pos.len() < 3 || x.pos.len() > 4 || x.kv.contains_key("mode") || x.kv.contains_key("freq") {
                return bad("eq <track> add <mode> <freq> [<gain>] [q=] [slope=]; mode: lowcut, highcut, bell, lowshelf, highshelf or notch");
            }
            if x.pos.len() == 4 && x.kv.contains_key("gain") {
                return bad("eq add: gain is given twice");
            }
            let Some(n) = (1..=fx::EQ_BANDS).find(|n| !eq_used(&e, *n)) else {
                return bad(format!("{track}'s eq has all {} bands in use: remove one first (eq {track} remove <band>)", fx::EQ_BANDS));
            };
            eq_clear(&mut e, n)?;
            let mut vals: Vec<(&str, String)> = vec![("mode", x.pos[1].clone()), ("freq", x.pos[2].clone())];
            if let Some(g) = x.pos.get(3) {
                vals.push(("gain", g.clone()));
            }
            for f in ["gain", "q", "slope"] {
                if let Some(v) = x.kv.get(f) {
                    vals.push((f, v.clone()));
                }
            }
            for (f, v) in &vals {
                eq_put(&mut e, n, f, v)?;
            }
            eq_check(&e, n, &vals.iter().map(|(f, _)| *f).collect::<Vec<_>>())?;
            eq_put(&mut e, n, "on", "1")?;
            done.push(format!("added band {}", eq_text(&e, n)));
        }
        "set" => {
            if x.pos.len() != 2 {
                return bad("eq <track> set <band> [mode=] [freq=] [gain=] [q=] [slope=]");
            }
            let n = eq_band_no(&x.pos[1])?;
            if !eq_used(&e, n) {
                return bad(format!("band {n} is not in use: eq {track} add makes a band"));
            }
            let given: Vec<&str> = ["mode", "freq", "gain", "q", "slope"].into_iter().filter(|f| x.kv.contains_key(*f)).collect();
            if given.is_empty() {
                return bad("nothing to set: give mode=, freq=, gain=, q= or slope=");
            }
            for f in &given {
                eq_put(&mut e, n, f, &x.kv[*f])?;
            }
            eq_check(&e, n, &given)?;
            done.push(format!("band {}", eq_text(&e, n)));
        }
        "on" | "off" | "remove" => {
            if x.pos.len() != 2 || !x.kv.keys().all(|k| k == "fx") {
                return bad(format!("eq <track> {sub} <band> [fx=<n>]"));
            }
            let n = eq_band_no(&x.pos[1])?;
            if !eq_used(&e, n) {
                return bad(format!("band {n} is not in use"));
            }
            if sub == "remove" {
                eq_clear(&mut e, n)?;
                done.push(format!("removed band {n}"));
            } else {
                eq_put(&mut e, n, "on", if sub == "on" { "1" } else { "0" })?;
                done.push(format!("band {}", eq_text(&e, n)));
            }
        }
        _ => return bad(format!("eq {track} {sub}: use add, set, on, off or remove")),
    }
    let mut ch = chain;
    ch[j] = e.spec();
    song.set_fx(&track, ch)?;
    Ok(done)
}

/// The words of `automate <track> <param> lfo <shape> <rate> [depth=] [center=] [phase=] [seed=]`.
pub(super) struct LfoText {
    pub shape: String,
    pub rate: Option<String>,
    pub hz: Option<f64>,
    pub depth: Option<String>,
    pub center: Option<String>,
    pub phase: Option<f64>,
    pub seed: Option<i64>,
}

const LFO_USAGE: &str = "automate <track> <param> lfo <shape> <rate> [depth=] [center=] [phase=] [seed=] [fx=<n>|instrument]";

fn lfo_text(x: &Args) -> CR<LfoText> {
    if x.pos.len() != 5 {
        return bad(LFO_USAGE);
    }
    let shape = py::lower(&x.pos[3]);
    if !LFO_SHAPES.contains(&shape.as_str()) {
        return bad(format!("shape '{}': use {}", x.pos[3], LFO_SHAPES.join(", ")));
    }
    let r = py::lower(&x.pos[4]);
    let (rate, hz) = if let Some(h) = r.strip_suffix("hz") {
        match py::parse_float(py::strip(h)) {
            Some(v) if (0.01..=20.0).contains(&v) => (None, Some(v)),
            _ => return bad(format!("rate '{}': a speed from 0.01Hz to 20Hz", x.pos[4])),
        }
    } else if LFO_RATES.contains(&r.as_str()) {
        (Some(r), None)
    } else {
        return bad(format!("rate '{}': use {} (bars a cycle) or a speed like 2Hz", x.pos[4], LFO_RATES.join(", ")));
    };
    let phase = x.kv.get("phase").map(|v| num(v, "phase", &["deg"], Some(0.0), Some(360.0))).transpose()?;
    let seed = match x.kv.get("seed") {
        None => None,
        Some(v) => match v.parse::<i64>() {
            Ok(n) if (0..=2147483647).contains(&n) => Some(n),
            _ => return bad(format!("seed '{v}': a whole number from 0")),
        },
    };
    Ok(LfoText { shape, rate, hz, depth: x.kv.get("depth").cloned(), center: x.kv.get("center").cloned(), phase, seed })
}

/// The LFO of `automate ... lfo`. `parse` reads a value of the parameter; `range` is a plugin
/// parameter's whole range (n% depth is n% of it; None: n% of the center, unless the parameter
/// takes % values); `now` is the value without automation (the center when center= is left out).
pub(super) fn make_lfo(t: &LfoText, parse: &dyn std::ops::Fn(&str) -> CR<f64>, range: Option<f64>, now: f64) -> CR<Lfo> {
    let center = match &t.center {
        Some(c) => parse(c)?,
        None => now,
    };
    let Some(d) = &t.depth else { return bad("give depth= (how far it swings each way: depth=3dB, depth=50%)") };
    let dt = py::strip(d);
    let depth = match (dt.strip_suffix('%'), range) {
        (Some(pc), Some(r)) => num(pc, "depth", &[], None, None)? / 100.0 * r,
        (Some(pc), None) => match parse(dt) {
            Ok(v) => v,
            Err(_) => num(pc, "depth", &[], None, None)? / 100.0 * center.abs(),
        },
        (None, Some(_)) => num(dt, "depth", &[], None, None)?,
        (None, None) => parse(dt)?,
    };
    if depth < 0.0 {
        return bad(format!("depth '{d}': can't be below 0"));
    }
    Ok(Lfo {
        shape: t.shape.clone(),
        rate: t.rate.clone(),
        hz: t.hz.map(Num::f),
        depth: Num::f(depth),
        center: Num::f(center),
        phase: t.phase.filter(|p| *p != 0.0).map(Num::f),
        seed: t.seed.filter(|s| *s != 0).map(Num::i),
    })
}

/// `lfo sine 1/4 depth=3 center=-6` in a reply; `fmt` writes a value of the parameter.
pub(super) fn lfo_reply(l: &Lfo, fmt: &dyn std::ops::Fn(f64) -> String) -> String {
    let rate = match (&l.rate, l.hz) {
        (Some(r), _) => r.clone(),
        (None, Some(h)) => format!("{}Hz", py::g(h.v)),
        _ => String::new(),
    };
    let mut s = format!("lfo {} {rate} depth={} center={}", l.shape, fmt(l.depth.v), fmt(l.center.v));
    if let Some(p) = l.phase {
        s.push_str(&format!(" phase={}", py::g(p.v)));
    }
    if let Some(n) = l.seed {
        s.push_str(&format!(" seed={}", py::g(n.v)));
    }
    s
}

pub(super) fn c_automate(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    s.need_mut()?;
    if a.len() > 1 && py::lower(&a[0]) == "clip" && super::autoclip::WORDS.contains(&py::lower(&a[1]).as_str()) {
        return super::autoclip::c_automate_clip(s, &a[1..]);
    }
    // `send <return>` is one parameter: the level of the send to that return
    let joined: Vec<String>;
    let a = if a.len() > 2 && py::lower(&a[1]) == "send" {
        joined = [a[0].clone(), crate::song::send_param(&a[2])].into_iter().chain(a[3..].iter().cloned()).collect();
        &joined[..]
    } else {
        a
    };
    let is_lfo = a.len() > 2 && py::lower(&a[2]) == "lfo";
    let x = if is_lfo { split_args(a, &[], Some(&["fx", "depth", "center", "phase", "seed"]))? } else { split_args_at(a, 1, &["off"], Some(&["fx"]))? };
    let lt = if is_lfo { Some(lfo_text(&x)?) } else { None };
    if x.pos.len() < 2 {
        return bad("automate <track> <param> <bar:value> ...");
    }
    let song = s.need_mut()?;
    let track = x.pos[0].clone();
    song.track(&track)?;
    if let Some(out) = super::plugins::automate(s, &track, &x.pos[1], x.kv.get("fx").map(|f| f.as_str()), x.fl.contains("off"), &x.pos[2..], lt.as_ref())? {
        return Ok(out);
    }
    let song = s.need_mut()?;
    let mut param = py::lower(&x.pos[1]);
    let pts = &x.pos[2..];
    let chain = song.track(&track)?.fx.clone();
    let mut fxsel: Option<i64> = None;
    let mut p: Option<&'static fx::P> = None;
    let send = send_of(&x.pos[1]);
    if let Some(r) = &send {
        if x.kv.contains_key("fx") {
            return bad("a send's level is the track's: leave out fx=");
        }
        if !song.track(&track)?.sends.contains_key(r) {
            return bad(format!("{track} has no send to {r}; add one first: send {track} {r} -12dB"));
        }
        param = crate::song::send_param(r);
    } else if ["volume", "vol", "volume_db"].contains(&param.as_str()) {
        param = st("volume_db");
    } else if param == "stereo" || param == "stereo_sep" {
        param = st("stereo_sep");
    } else if param != "pan" && param != "polarity" {
        let j = builtin_fx(&chain, &track, &param, x.kv.get("fx").map(|f| f.as_str()))?;
        fxsel = Some(j as i64 + 1);
        p = Some(fx::parse(&chain[j])?.param(&param)?);
    }
    if x.fl.contains("off") {
        song.remove_automation(&track, &param, fxsel.map(FxRef::N))?;
        return Ok(vec![format!("removed {track} {param} automation")]);
    }
    if let Some(lt) = &lt {
        let parse = |v: &str| -> CR<f64> {
            match p {
                None if param == "pan" => track_pan(v),
                None => num(v, &param, if param == "volume_db" || send.is_some() { &["db"] } else { &[] }, None, None),
                Some(pp) => match fx::parse_value_at(v, pp, Some(song.tempo()))? {
                    fx::Val::F(f) => Ok(f),
                    fx::Val::S(st) => bad(format!("could not convert string to float: {}", py::repr_s(&st))),
                },
            }
        };
        let t = song.track(&track)?;
        let now = match (p, fxsel) {
            (Some(_), Some(n)) => match fx::parse(&chain[(n - 1) as usize])?.get(&param) {
                fx::Val::F(f) => *f,
                _ => 0.0,
            },
            _ if param == "volume_db" => t.volume_db.v,
            _ if send.is_some() => send.as_ref().and_then(|r| t.sends.get(r)).map_or(0.0, |v| v.v),
            _ if param == "polarity" => t.polarity as i64 as f64,
            _ if param == "stereo_sep" => t.stereo_sep.v,
            _ => t.pan.v,
        };
        let lfo = make_lfo(lt, &parse, None, now)?;
        let fmt = |v: f64| match p {
            Some(pp) => fx::fmt_value(&fx::Val::F(v), pp),
            None => py::g(v),
        };
        let shown = lfo_reply(&lfo, &fmt);
        song.set_lfo(&track, &param, lfo, fxsel.map(FxRef::N))?;
        let where_ = match fxsel {
            Some(n) => format!(" (effect {n}: {})", first_word(&chain[(n - 1) as usize])?),
            None => String::new(),
        };
        return Ok(vec![format!("automated {track} {param}{where_}: {shown}")]);
    }
    if pts.is_empty() {
        return bad("give points like 9:-10 (bar 9, value -10)");
    }
    let r = rx!(r"\A(\d+(?:\.\d+)?)[:@](.+)\z");
    let mut points: Vec<(f64, f64, Bend)> = vec![];
    for t in pts {
        let (pt, bend) = split_bend(t)?;
        let Some(m) = r.captures(pt) else { return bad(format!("point '{t}': write bar:value, like 9:-10 or 8.5:2kHz")) };
        let bar = py::parse_float(&m[1]).unwrap_or(0.0);
        let v = &m[2];
        let val = match p {
            None if param == "pan" => track_pan(v)?,
            None => num(v, &param, if param == "volume_db" || send.is_some() { &["db"] } else { &[] }, None, None)?,
            Some(pp) => match fx::parse_value_at(v, pp, Some(song.tempo()))? {
                fx::Val::F(f) => f,
                fx::Val::S(st) => return bad(format!("could not convert string to float: {}", py::repr_s(&st))),
            },
        };
        points.push((bar, val, bend));
    }
    song.set_automation(&track, &param, points.iter().map(|&(b, v, bend)| AutoPoint { bar: Num::f(b), value: Num::f(v), bend }).collect(), fxsel.map(FxRef::N))?;
    let where_ = match fxsel {
        Some(n) => format!(" (effect {n}: {})", first_word(&chain[(n - 1) as usize])?),
        None => String::new(),
    };
    let shown = points
        .iter()
        .map(|&(b, v, bend)| format!("{}:{}{}", py::g(b), match p { Some(pp) => fx::fmt_value(&fx::Val::F(v), pp), None => py::g(v) }, bend_text(bend)))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(vec![format!("automated {track} {param}{where_}: {shown}")])
}

/// The return a `send:<return>` parameter names, as the song names it (any case of `send:`).
pub(super) fn send_of(param: &str) -> Option<String> {
    let p = py::strip(param);
    (p.len() > crate::song::SEND_PARAM.len() && p[..crate::song::SEND_PARAM.len()].eq_ignore_ascii_case(crate::song::SEND_PARAM)).then(|| p[crate::song::SEND_PARAM.len()..].to_string())
}

/// The place in the chain of the effect a built-in `automate` lane means: `fx=<n>`, or the one
/// effect on the track with the parameter.
pub(super) fn builtin_fx(chain: &[String], track: &str, param: &str, fx_sel: Option<&str>) -> CR<usize> {
    if let Some(f) = fx_sel {
        return cmd_fx_index(chain, f);
    }
    let mut c = vec![];
    for (j, sp) in chain.iter().enumerate() {
        if fx::parse(sp)?.kind.params.iter().any(|q| q.name == param) {
            c.push(j);
        }
    }
    if c.is_empty() {
        return bad(format!("no effect on {track} has '{param}'; track params: volume, pan (fx {track} lists the chain)"));
    }
    if c.len() > 1 {
        return bad(format!(
            "effects {} on {track} both have '{param}'; add fx=<n>",
            c.iter().map(|j| (j + 1).to_string()).collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(c[0])
}

/// Split the curve off an `automate` point: `9:-10~0.5` bends the line to the next point
/// (tension -1..1, 0 is straight), `9:-10~hold` keeps the value until it. No `~` is a straight line.
pub(super) fn split_bend(t: &str) -> CR<(&str, Bend)> {
    let Some((pt, c)) = t.rsplit_once('~') else { return Ok((t, Bend::Line)) };
    if py::lower(c) == "hold" {
        return Ok((pt, Bend::Hold));
    }
    match py::parse_float(c) {
        Some(x) if (-1.0..=1.0).contains(&x) => Ok((pt, if x == 0.0 { Bend::Line } else { Bend::Curve(Num::f(x)) })),
        _ => bad(format!("point '{t}': after ~ give a curve from -1 to 1, or hold")),
    }
}

/// `~0.5` or `~hold` after a point in the command's reply; nothing for a straight line.
pub(super) fn bend_text(b: Bend) -> String {
    match b {
        Bend::Line => String::new(),
        Bend::Curve(x) => format!("~{}", py::g(x.v)),
        Bend::Hold => "~hold".into(),
        Bend::Smooth => "~smooth".into(),
    }
}

// ---------------------------------------------------------------- clips
/// A track's pan as the song file holds it (-1 to 1), from `pan=-70` or `pan=-70%`: percent, -100
/// (left) to 100 (right), as a note's or a step's pan. A number from -1 to 1 with no `%` is the
/// stored value itself, as `pan=` took before percent (`pan=-0.7`, `pan=1`).
pub(crate) fn track_pan(text: &str) -> CR<f64> {
    let t = py::strip(text);
    let percent = t.ends_with('%');
    let v = num(t, "pan", &["%"], None, None)?;
    if !percent && v.abs() <= 1.0 {
        return Ok(v);
    }
    if v.abs() > 100.0 {
        return bad(format!("pan: {} is outside -100 .. 100 (-100 is left, 100 is right)", py::g(v)));
    }
    Ok(py::round(v / 100.0, 6))
}

const CLIP_KEYS: [&str; 24] = ["beat", "beats", "len", "start", "gain", "fade_in", "fade_out", "notes", "octave", "glide", "vel", "velocity", "release", "stretch", "fade_curve", "take", "transpose", "warp", "warp_markers", "name", "color", "swing", "accent", "key"];

#[derive(Clone)]
enum KV {
    F(f64),
    I(i64),
    B(bool),
    S(String),
    Bars([i64; 2]),
    Swing(Option<Num>),
    Accent(Vec<Num>),
}

fn clip_kw(kv: &IndexMap<String, String>, fl: &BTreeSet<String>) -> CR<IndexMap<String, KV>> {
    let mut kw: IndexMap<String, KV> = IndexMap::new();
    for (k, v) in kv {
        match k.as_str() {
            "beats" | "len" => {
                kw.insert(st("beats"), KV::F(num(v, "beats", &["b"], None, None)?));
            }
            "beat" => {
                kw.insert(st("beat"), KV::F(num(v, "beat", &[], None, None)?));
            }
            "start" => {
                kw.insert(st("start"), KV::F(seconds(v, "start")?));
            }
            "gain" => {
                kw.insert(st("gain_db"), KV::F(num_db(v, "gain")?));
            }
            "fade_in" | "fade_out" => {
                kw.insert(format!("{k}_ms"), KV::F(num(v, k, &["ms", "s"], None, None)?));
            }
            "notes" => {
                kw.insert(st("notes"), KV::S(crate::repeat::expand(v).map_err(|e| CmdError::Bad(format!("notes: {e}")))?.into_owned()));
            }
            "swing" => {
                kw.insert(st("swing"), KV::Swing(swing_arg(v)?));
            }
            "accent" => {
                kw.insert(st("accent"), KV::Accent(accent_arg(v)?));
            }
            "key" => {
                kw.insert(st("key"), KV::S(key_arg(v)?));
            }
            "octave" => {
                kw.insert(st("octave"), KV::I(num(v, "octave", &[], None, None)? as i64));
            }
            "glide" => {
                kw.insert(st("glide_ms"), KV::F(num(v, "glide", &["ms", "s"], None, None)?));
            }
            "vel" | "velocity" => {
                kw.insert(st("velocity"), KV::I(velocity_arg(v)?));
            }
            "release" => {
                kw.insert(st("release_ms"), KV::F(num(v, "release", &["ms", "s"], None, None)?));
            }
            "stretch" => {
                kw.insert(st("stretch"), KV::F(num(v, "stretch", &["x"], None, None)?));
            }
            "transpose" => {
                kw.insert(st("transpose"), KV::F(num(v, "transpose", &["st"], None, None)?));
            }
            "warp" => {
                kw.insert(st("warp"), KV::F(if v == "off" { 0.0 } else { num(v, "warp", &["bpm"], None, None)? }));
            }
            "warp_markers" => {
                super::warp::markers_of(v)?;
                kw.insert(st("warp_markers"), KV::S(v.to_string()));
            }
            "take" => {
                let ok = v
                    .rsplit_once(':')
                    .and_then(|(g, n)| Some((g, n.parse::<i64>().ok().filter(|n| *n >= 1)?)))
                    .filter(|(g, _)| !g.is_empty() && !g.contains(char::is_whitespace));
                let Some((g, n)) = ok else { return bad("take= is <group>:<number>, like vox_rec1:2") };
                kw.insert(st("take_group"), KV::S(g.to_string()));
                kw.insert(st("take"), KV::I(n));
            }
            "name" => {
                if v.chars().count() > crate::song::CLIP_NAME_MAX || v.chars().any(char::is_control) {
                    return bad(format!("name= is one line of up to {} characters", crate::song::CLIP_NAME_MAX));
                }
                kw.insert(st("name"), KV::S(v.clone()));
            }
            "color" => {
                if !crate::song::color_ok(v) {
                    return bad("color= is #rrggbb, or empty for the track's color");
                }
                kw.insert(st("color"), KV::S(v.clone()));
            }
            "fade_curve" => {
                if !crate::song::FADE_CURVES.contains(&v.as_str()) {
                    return bad(format!("fade_curve= takes {}", crate::song::FADE_CURVES.join(" or ")));
                }
                kw.insert(st("fade_curve"), KV::S(v.clone()));
            }
            _ => {}
        }
    }
    if fl.contains("loop") {
        kw.insert(st("loop"), KV::B(true));
    }
    if fl.contains("reverse") {
        kw.insert(st("reverse"), KV::B(true));
    }
    if fl.contains("mute") {
        kw.insert(st("mute"), KV::B(true));
    }
    Ok(kw)
}

/// `vel=`: 1 to 127 (127 is full), or a share of full as `50%` or `0.5`.
fn velocity_arg(v: &str) -> CR<i64> {
    let t = py::strip(v);
    let share = match t.strip_suffix('%') {
        Some(p) => p.trim().parse::<f64>().ok().map(|x| x / 100.0),
        None if t.contains('.') => t.parse::<f64>().ok().filter(|x| *x <= 1.0),
        None => None,
    };
    let whole = t.parse::<f64>().ok().filter(|x| x.fract() == 0.0 && (1.0..=127.0).contains(x)).map(|x| x as i64);
    match (share, whole) {
        (Some(x), _) if x > 0.0 && x <= 1.0 => Ok(((x * 127.0).round() as i64).max(1)),
        (None, Some(n)) => Ok(n),
        _ => bad(format!("vel={t}: vel is 1 to 127 (127 is full), or a share of full: vel=50% or vel=0.5")),
    }
}

fn apply_clip(c: &mut Clip, kw: &IndexMap<String, KV>) {
    for (k, v) in kw {
        match (k.as_str(), v) {
            ("beat", KV::F(x)) => c.beat = Num::f(*x),
            ("beats", KV::F(x)) => c.beats = Some(Num::f(*x)),
            ("start", KV::F(x)) => c.start = Num::f(*x),
            ("gain_db", KV::F(x)) => c.gain_db = Num::f(*x),
            ("fade_in_ms", KV::F(x)) => c.fade_in_ms = Num::f(*x),
            ("fade_out_ms", KV::F(x)) => c.fade_out_ms = Num::f(*x),
            ("notes", KV::S(x)) => c.notes = Some(x.clone()),
            ("swing", KV::Swing(x)) => c.swing = *x,
            ("accent", KV::Accent(x)) => c.accent = x.clone(),
            ("key", KV::S(x)) => c.key = x.clone(),
            ("octave", KV::I(x)) => c.octave = *x,
            ("glide_ms", KV::F(x)) => c.glide_ms = Num::f(*x),
            ("velocity", KV::I(x)) => c.velocity = *x,
            ("release_ms", KV::F(x)) => c.release_ms = Num::f(*x),
            ("stretch", KV::F(x)) => c.stretch = Num::f(*x),
            ("transpose", KV::F(x)) => c.transpose = Num::f(*x),
            ("warp", KV::F(x)) if *x == 0.0 => c.warp = false,
            ("warp", KV::F(x)) => {
                c.warp = true;
                c.warp_bpm = Num::f(*x);
            }
            ("warp_markers", KV::S(x)) => c.warp_markers = super::warp::markers_of(x).unwrap_or_default(),
            ("fade_curve", KV::S(x)) => c.fade_curve = x.clone(),
            ("take_group", KV::S(x)) => c.take_group = x.clone(),
            ("take", KV::I(x)) => c.take = *x,
            ("name", KV::S(x)) => c.name = x.clone(),
            ("color", KV::S(x)) => c.color = x.clone(),
            ("loop", KV::B(x)) => c.r#loop = *x,
            ("reverse", KV::B(x)) => c.reverse = *x,
            ("mute", KV::B(x)) => c.mute = *x,
            ("sample", KV::S(x)) => c.sample = x.clone(),
            ("bars", KV::Bars(b)) => c.bars = *b,
            _ => {}
        }
    }
}

/// A clip's `beat` and `beats` are each rounded to a millionth, so their sum can sit up to a
/// millionth past the true end. A bar end this close past a bar line still ends in that bar.
const PLACE_EPS: f64 = 2e-6;

/// The shortest clip, in beats (the song file's lower limit for `beats`). A split drops a piece
/// shorter than this: the gap it leaves is under 1/64 beat.
const MIN_PIECE_BEATS: f64 = 1.0 / 64.0;

/// A clip at bar `first` beat `beat` lasting `beats` -> bars [first, end bar].
pub(super) fn place(t: &Timing, first: i64, last: i64, beat: f64, beats: Option<f64>) -> [i64; 2] {
    match beats {
        None => [first, last],
        Some(b) => {
            let end = if t.steady() {
                first + ((beat - 1.0 + b - PLACE_EPS) / 4.0).floor() as i64
            } else {
                t.bar_at_beat(t.beat_at(first as f64) + beat - 1.0 + b - PLACE_EPS).floor() as i64
            };
            [first, end.max(if last > first { last } else { first })]
        }
    }
}

pub(super) fn c_clip(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    s.need()?;
    if a.is_empty() {
        return bad("clip <track> <bars> <sample> ...");
    }
    match a[0].as_str() {
        "move" | "copy" => return clip_move(s, &a[1..], a[0] == "copy"),
        "set" => return clip_set(s, &a[1..]),
        "split" => return clip_split(s, &a[1..]),
        "stretch" => return clip_stretch(s, &a[1..]),
        "warp" => return super::warp::clip_warp(s, &a[1..]),
        "crossfade" => return clip_crossfade(s, &a[1..]),
        "take" => return clip_take(s, &a[1..]),
        _ => {}
    }
    let env = s.env.clone();
    let pkeys = plugin_keys(s);
    let song = s.need_mut()?;
    if a[0] == "remove" {
        // clip=<index,...> picks clips from the clip list; the other words stay in place
        let mut ids = None;
        let mut rest = vec![];
        for w in a {
            match w.strip_prefix("clip=") {
                Some(v) if ids.is_none() => ids = Some(clip_ids(v)?),
                _ => rest.push(w.clone()),
            }
        }
        let a = &rest[..];
        if a.len() < 2 {
            return bad("clip remove <track|*> [<bars>] [<sample>] [cut] [clip=]");
        }
        // `cut` splits the clips that cross the edges of the bars first, so exactly those bars go
        let cut = a.len() > 3 && a[3..].iter().any(|w| w == "cut");
        let mut a: Vec<String> = a.to_vec();
        if cut {
            a.remove(3 + a[3..].iter().position(|w| w == "cut").unwrap());
        }
        let a = &a[..];
        let track = &a[1];
        let all = track == "*";
        if !all {
            song.track(track)?;
        }
        let (first, last) = if a.len() > 2 {
            let (f, l, _) = parse_where(&a[2], song)?;
            (f, l)
        } else {
            (1, song.info.bars)
        };
        let smp = a.get(3);
        let on = |c: &Clip| (all || &c.track == track) && smp.map(|m| &c.sample == m || base_of(&c.sample) == m).unwrap_or(true);
        let mut cuts = 0;
        if cut {
            if ids.is_some() {
                return bad("clip= picks clips by their index; it can't go with cut");
            }
            for edge in [first, last + 1] {
                let tm = s.need()?.timing();
                let p = beat_pos(&tm, edge, 1.0);
                // a split moves the index of every clip after it, so each track looks again
                let crossing = |s: &Session, only: Option<&str>| -> CR<IndexMap<String, Vec<usize>>> {
                    let mut across: IndexMap<String, Vec<usize>> = IndexMap::new();
                    for (i, c) in s.need()?.clips.iter().enumerate() {
                        if on(c) && only.map_or(true, |t| c.track == t) && clip_start(&tm, c) < p - 1e-6 && clip_start(&tm, c) + clip_len(&tm, c) > p + 1e-6 {
                            across.entry(c.track.clone()).or_default().push(i);
                        }
                    }
                    Ok(across)
                };
                let names: Vec<String> = crossing(s, None)?.into_keys().collect();
                for t in names {
                    let idx = crossing(s, Some(&t))?.swap_remove(&t).unwrap_or_default();
                    let list = idx.iter().map(|i| i.to_string()).collect::<Vec<_>>().join(",");
                    clip_split(s, &[t, format!("{edge}:1"), format!("clip={list}")])?;
                    cuts += idx.len();
                }
            }
        }
        let song = s.need_mut()?;
        let hit = |c: &Clip| on(c) && first <= c.bars[0] && c.bars[0] <= last;
        if let Some(ids) = &ids {
            for i in ids {
                if !song.clips.get(*i).map(|c| hit(c)).unwrap_or(false) {
                    return bad(format!("clip [{i}] is not a {track} clip that starts in bars {first}-{last} (clip {track} lists them)"));
                }
            }
        }
        let mut keep = vec![];
        let mut gone = 0;
        let mut from: Vec<String> = vec![];
        for (i, c) in std::mem::take(&mut song.clips).into_iter().enumerate() {
            if hit(&c) && ids.as_ref().map(|v| v.contains(&i)).unwrap_or(true) {
                gone += 1;
                if !from.contains(&c.track) {
                    from.push(c.track.clone());
                }
            } else {
                keep.push(c);
            }
        }
        song.clips = keep;
        let which = if all { "any track".to_string() } else { track.clone() };
        if gone == 0 {
            let with = smp.map(|m| format!(" with {m}")).unwrap_or_default();
            // clips that start before these bars and play in them: the command takes clips by
            // the bar they start in, so say how these go
            let through = playing_through(song, &on, first);
            if let Some((_, b)) = through.first() {
                let t = if all { "*" } else { track.as_str() };
                return bad(format!(
                    "no clips on {which} start in bars {first}-{last}{with}. {} into them: clip remove {t} {} removes {} whole; clip remove {t} {first}-{last}{} cut removes only bars {first}-{last}",
                    through_text(&through),
                    b[0],
                    if through.len() == 1 { "it" } else { "the first" },
                    smp.map(|m| format!(" {m}")).unwrap_or_default()
                ));
            }
            // nothing plays there: a remove before writing a part again has nothing to do
            if smp.is_none() && ids.is_none() {
                return Ok(vec![format!("no clips on {which} in bars {first}-{last}: nothing to remove")]);
            }
            return bad(format!("no clips on {which} start in bars {first}-{last}{with}"));
        }
        song.validate()?;
        let src = if all { format!("{} track{}", from.len(), pl(from.len())) } else { track.clone() };
        let cut_note = if cuts > 0 { format!(" (cut {cuts} clip{} at the edges)", pl(cuts)) } else { String::new() };
        return Ok(vec![format!("removed {gone} clip{} from {src} in bars {first}-{last}{cut_note}", pl(gone))]);
    }
    let track = a[0].clone();
    let kind = song.track(&track)?.kind.clone();
    if a.len() <= 2 {
        let (first, last) = if a.len() == 2 {
            let (f, l, _) = parse_where(&a[1], song)?;
            (f, l)
        } else {
            (1, song.info.bars)
        };
        let rows: Vec<(usize, &Clip)> = song.clips_on(&track).into_iter().filter(|(_, c)| first <= c.bars[0] && c.bars[0] <= last).collect();
        if rows.is_empty() {
            return Ok(vec![format!("no clips on {track} in bars {first}-{last}")]);
        }
        let mut out = vec![format!("{track}: {} clips in bars {first}-{last}", rows.len())];
        out.extend(rows.iter().map(|(i, c)| format!("  [{i}] {}", clip_text(c))));
        return Ok(out);
    }
    if kind != "track" {
        return bad(format!("'{track}' is a {kind} track; clips go on plain tracks (track add <name> group={track})"));
    }
    let mut x = split_args(&a[1..], &["loop", "reverse", "notes", "mute"], None)?;
    let plays_plugin = { let t = song.track(&track)?; !t.instrument.is_empty() || !t.layer.is_empty() };
    let mut left_out = None;
    if plays_plugin && x.fl.contains("notes") && x.pos.len() == 2 {
        // a note clip on a plugin instrument's track has no sample
        x.pos.insert(1, String::new());
    } else if plays_plugin && x.fl.contains("notes") && x.pos.len() == 3 && !x.pos[1].is_empty() {
        // a sample named all the same: the instrument plays the notes, so the word is left out
        let what = if song.track(&track)?.layer.is_empty() { "instrument" } else { "layer" };
        left_out = Some(format!("  left out '{}': {track} plays its {what}, so its note clips take no sample (clip {track} {} notes \"...\")", x.pos[1], x.pos[0]));
        x.pos[1] = String::new();
    } else if !plays_plugin && x.fl.contains("notes") && x.pos.len() == 2 && song.sample(&x.pos[1]).is_err() {
        return bad(format!(
            "{track} has no instrument, so its note clips play a sample: clip {track} {} <sample> notes \"...\". Or give the track an instrument first: track set {track} instrument=\"<name>\" (instruments <words> finds one)",
            x.pos[0]
        ));
    }
    if x.fl.contains("notes") {
        if x.pos.len() < 3 {
            return bad("notes needs the note text in quotes: notes \"1 . . - | 1 . 5, .\"");
        }
        let t = x.pos.remove(2);
        x.kv.insert(st("notes"), t);
    }
    if x.pos.len() != 2 {
        return bad(format!(
            "clip <track> <bars> <sample> ...; options are key=value{}",
            if x.pos.len() > 2 { format!(" (unexpected '{}')", x.pos[2]) } else { String::new() }
        ));
    }
    let mut badk: Vec<&String> = x.kv.keys().filter(|k| !CLIP_KEYS.contains(&k.as_str())).collect();
    if !badk.is_empty() {
        badk.sort();
        let mut ks = CLIP_KEYS.to_vec();
        ks.sort();
        return bad(format!("unknown clip option '{}='; options: {}, loop, reverse, mute", badk[0], ks.join(", ")));
    }
    let (first, last, mut beat) = parse_where(&x.pos[0], song)?;
    let sample = x.pos[1].clone();
    let mut kw = clip_kw(&x.kv, &x.fl)?;
    if let Some(KV::F(b)) = kw.shift_remove("beat") {
        beat = b;
    }
    kw.insert(st("beat"), KV::F(beat));
    let beats = match kw.get("beats") {
        Some(KV::F(b)) => Some(*b),
        _ => None,
    };
    let tm = song.timing();
    let bars = place(&tm, first, last, beat, beats);
    if kw.contains_key("notes") {
        for k in ["loop", "reverse", "start", "fade_in_ms", "fade_out_ms", "stretch", "fade_curve", "transpose", "warp", "warp_markers", "name", "color"] {
            if kw.contains_key(k) {
                return bad(format!("{} is for audio clips, not note clips", k.split('_').next().unwrap()));
            }
        }
    } else if let Some(k) = ["swing", "accent", "key"].iter().find(|k| kw.contains_key(**k)) {
        return bad(format!("{k} is for note clips, not audio clips"));
    }
    let mut c = Clip::new(&track, bars, &sample);
    apply_clip(&mut c, &kw);
    // typed note text fits every bar it lands on exactly (a saved song may hold older counts)
    if kw.contains_key("notes") {
        song.clip_fits(&c, crate::roll::Fit::Exact).map_err(|e| CmdError::Bad(format!("notes: {e}")))?;
    }
    // no octave= on an instrument that comes with the editor: the octave inside its range
    if let (true, false, Some(p)) = (c.notes.is_some(), kw.contains_key("octave"), song.instrument(&track)) {
        if let Some(o) = crate::named::default_octave(&env.settings, &p.id, song.clip_key(&c)) {
            c.octave = o;
        }
    }
    let idx = match song.add_clip(c) {
        Ok(i) => i,
        // a sample the song doesn't have: say how one is added
        Err(e) if e.starts_with("no sample '") => {
            return bad(format!("{e}. Add it first: sample {} <library id or file> (find <words> lists the library ids)", sample.split('.').next().unwrap_or(&sample)));
        }
        Err(e) => return bad(e),
    };
    let line = format!("clip [{idx}] on {track}: {}", clip_brief(song, &song.clips[idx]));
    let mut outside: Vec<String> = outside_key_line(song, idx).into_iter().collect();
    outside.extend(outside_keys_line(song, &env.settings, &pkeys, idx));
    outside.extend(left_out);
    if sample.is_empty() {
        // a layer track has no instrument of its own to name
        let mut out = vec![line];
        out.extend(song.instrument(&track).map(|p| format!("  plays {}", super::plugins::desc_text(p))));
        out.extend(outside);
        return Ok(out);
    }
    let info = sample_info(s, &sample)?;
    let extra = info.split_once(": ").map(|x| x.1.to_string()).unwrap_or_default();
    let mut out = vec![line, format!("  {sample}: {extra}")];
    out.extend(outside);
    Ok(out)
}

/// The clips `on` picks that start before bar `first` and still play in it: (index, bars).
fn playing_through(song: &Song, on: &dyn std::ops::Fn(&Clip) -> bool, first: i64) -> Vec<(usize, [i64; 2])> {
    song.clips.iter().enumerate().filter(|(_, c)| on(c) && c.bars[0] < first && c.bars[1] >= first).map(|(i, c)| (i, c.bars)).collect()
}

/// 'Clip [12] of bars 39-46 plays' for `playing_through`'s clips (the first four).
fn through_text(through: &[(usize, [i64; 2])]) -> String {
    let rows: Vec<String> = through.iter().take(4).map(|(i, b)| format!("[{i}] of bars {}-{}", b[0], b[1])).collect();
    let more = if through.len() > 4 { format!(" and {} more", through.len() - 4) } else { String::new() };
    format!("Clip{} {}{more} play{}", pl(through.len()), rows.join(", "), if through.len() == 1 { "s" } else { "" })
}

/// A note clip in the reply of the command that wrote it: `clip_text` with what the notes come
/// to (how many, over how many bars, the lowest and highest) in place of the note text, and the
/// octave always. `clip <track> <bars>` shows the text.
fn clip_brief(song: &Song, c: &Clip) -> String {
    if c.notes.is_none() {
        return clip_text(c);
    }
    let Ok(r) = song.clip_roll(c) else { return clip_text(c) };
    let n = r.notes.len();
    let mut what = format!("{n} note{} over {} bar{}", pl(n), r.bars, pl(r.bars as usize));
    if n == 0 {
        what.push_str(" (all rests: the clip is silent)");
    } else if crate::render_check::plays_pitches(song, &c.track) {
        if let Ok(key) = crate::roll::Key::parse(song.clip_key(c)) {
            let midis = r.notes.iter().map(|x| key.midi(&x.pitch, c.octave));
            let (lo, hi) = (midis.clone().min().unwrap_or(0), midis.max().unwrap_or(0));
            let name = crate::roll::midi_name;
            what.push_str(&if lo == hi { format!(", all {}", name(lo)) } else { format!(", {} to {}", name(lo), name(hi)) });
        }
    }
    clip_bits(c, Some(&what))
}

/// The notes each track's hosted plugin played in the kept sound test of the preset it has
/// loaded, by track. A plugin with no preset named, or a preset not tested, is left out.
pub(super) fn plugin_keys(s: &Session) -> std::collections::HashMap<String, (i64, i64)> {
    let mut out = std::collections::HashMap::new();
    let Ok(song) = s.need() else { return out };
    for t in &song.tracks {
        let Some(p) = song.instrument(&t.name) else { continue };
        if p.is_builtin() || p.preset.is_empty() {
            continue;
        }
        if let Some(f) = s.plugins.borrow_mut().kept_sound(&p.id, Some(&p.preset)) {
            if f.sounds && f.low <= f.high {
                out.insert(t.name.clone(), (f.low, f.high));
            }
        }
    }
    out
}

/// For a note clip with notes its track's instrument has no key for, the reply line that says
/// so: `  3 of 80 notes are below the instrument's keys (C2-C7), lowest A1: octave=3 ...`. A
/// hosted plugin's keys are the notes its preset played in the sound test (`plugin_keys`).
pub(super) fn outside_keys_line(song: &Song, settings: &crate::settings::Settings, plugin: &std::collections::HashMap<String, (i64, i64)>, idx: usize) -> Option<String> {
    let c = song.clips.get(idx)?;
    let id = &song.instrument(&c.track)?.id;
    let (lo, hi, whose) = match crate::named::keys_of(settings, id) {
        Some((lo, hi)) => (lo as i64, hi as i64, "the instrument's keys"),
        None => {
            let (lo, hi) = *plugin.get(&c.track)?;
            (lo, hi, "the notes its preset plays")
        }
    };
    let key = crate::roll::Key::parse(song.clip_key(c)).ok()?;
    c.notes.as_deref()?;
    let midis: Vec<i64> = song.clip_roll(c).ok()?.notes.iter().map(|x| key.midi(&x.pitch, c.octave)).collect();
    let below = midis.iter().filter(|m| **m < lo).count();
    let above = midis.iter().filter(|m| **m > hi).count();
    if below + above == 0 {
        return None;
    }
    let (least, most) = (*midis.iter().min()?, *midis.iter().max()?);
    let name = crate::roll::midi_name;
    let keys = format!("{whose} ({}-{})", name(lo), name(hi));
    let are = if below + above == 1 { "is" } else { "are" };
    let of = format!("{} of {} note{}", below + above, midis.len(), pl(midis.len()));
    Some(match (below > 0, above > 0) {
        (true, true) => format!("  {of} {are} outside {keys}: lowest {}, highest {}", name(least), name(most)),
        (true, false) => format!("  {of} {are} below {keys}, lowest {}: octave={} reads the clip an octave higher", name(least), c.octave + 1),
        _ => format!("  {of} {are} above {keys}, highest {}: octave={} reads the clip an octave lower", name(most), c.octave - 1),
    })
}

/// For a note clip with notes outside its key, the reply line that lists them:
/// `  outside C minor: F#2 at 1:3`. Places are bar:beat in the clip's note text. A drum track's
/// notes are not pitches: nothing is listed for them.
fn outside_key_line(song: &Song, idx: usize) -> Option<String> {
    let c = song.clips.get(idx)?;
    if !crate::render_check::plays_pitches(song, &c.track) {
        return None;
    }
    crate::roll::outside_line_on(c.notes.as_deref()?, &song.clip_meter(c), song.clip_key(c), c.octave).map(|l| format!("  {l}"))
}

fn clip_text(c: &Clip) -> String {
    clip_bits(c, None)
}

/// `clip_text`, with `brief` in place of a note clip's note text (`clip_brief`).
fn clip_bits(c: &Clip, brief: Option<&str>) -> String {
    let where_ = format!("bar {}{}", c.bars[0], if c.beat.v != 1.0 { format!(" beat {}", py::g(c.beat.v)) } else { String::new() });
    let ln = match c.beats {
        Some(b) => format!("{} beats", py::g(b.v)),
        None => format!("to the end of bar {}", c.bars[1]),
    };
    if c.is_pattern() {
        let mut bits = vec![format!("{where_}, {ln}, pattern {}", c.pattern)];
        if c.pattern_start.v != 0.0 {
            bits.push(format!("starts {} beats in", py::g(c.pattern_start.v)));
        }
        if c.r#loop {
            bits.push(st("loop"));
        }
        if c.mute {
            bits.push(st("muted"));
        }
        return bits.join(", ");
    }
    // a note clip on an instrument's track has no sample to name
    let mut bits = vec![if c.sample.is_empty() { format!("{where_}, {ln}") } else { format!("{where_}, {ln}, {}", c.sample) }];
    if let Some(n) = &c.notes {
        match brief {
            Some(b) => bits.push(b.to_string()),
            None => bits.push(format!("notes \"{n}\"")),
        }
        if c.glide_ms.v != 0.0 {
            bits.push(format!("glide {} ms", py::g(c.glide_ms.v)));
        }
        if c.octave != 1 || brief.is_some() {
            bits.push(format!("octave {}", c.octave));
        }
        if c.velocity != 127 {
            bits.push(format!("vel {}", c.velocity));
        }
        feel_bits(&mut bits, c.swing, &c.accent);
        if !c.key.is_empty() {
            bits.push(format!("key {}", c.key));
        }
    } else {
        if c.r#loop {
            bits.push(st("loop"));
        }
        if c.start.v != 0.0 {
            bits.push(format!("start {} s", py::g(c.start.v)));
        }
        if c.reverse {
            bits.push(st("reversed"));
        }
        if c.stretched() {
            bits.push(format!("stretched {}x", py::g(c.stretch.v)));
        }
        if c.transposed() {
            bits.push(format!("transposed {}{} st", if c.transpose.v > 0.0 { "+" } else { "" }, py::g(c.transpose.v)));
        }
        if c.warped() {
            bits.push(format!("warped at {} bpm", py::g(c.warp_bpm.v)));
        }
        if c.fade_curve != "linear" {
            bits.push(format!("fades {}", c.fade_curve));
        }
        if !c.name.is_empty() {
            bits.push(format!("named {}", py::json_str(&c.name, false)));
        }
        if !c.color.is_empty() {
            bits.push(format!("color {}", c.color));
        }
        if c.pan.v != 0.0 {
            bits.push(format!("pan {}%", py::g(py::round(c.pan.v * 100.0, 2))));
        }
        if c.pitch.v != 0.0 {
            bits.push(format!("pitch {} st", py::pg(c.pitch.v)));
        }
        if c.filter_hz.v != 0.0 {
            bits.push(format!("low-pass {} Hz{}", py::g(c.filter_hz.v), if c.filter_q.v != 0.7 { format!(" q{}", py::g(c.filter_q.v)) } else { String::new() }));
        }
    }
    if c.gain_db.v != 0.0 {
        bits.push(format!("gain {} dB", py::pg(c.gain_db.v)));
    }
    if c.take > 0 {
        bits.push(format!("take {} of {}", c.take, c.take_group));
    }
    if c.mute {
        bits.push(st("muted"));
    }
    bits.join(", ")
}

// ------------------------------------------------ clip move, copy, set, split
/// The steps each bar of a piece must keep: a piece cut from a text at tick `at` of the whole
/// clip (whose bars are `whole`), `bars` bars long on its own bars (`piece`). A bar of the piece
/// that straddles bars of the text keeps the finest of them.
fn split_floors(old: &[usize], whole: &crate::roll::Meter, piece: &crate::roll::Meter, at: i64, bars: i64) -> Vec<usize> {
    let cell = |b: i64| old.get(b.rem_euclid(old.len().max(1) as i64) as usize).copied().unwrap_or(1);
    (0..bars)
        .map(|b| {
            let first = whole.bar_at(at + piece.start(b)).0;
            let last = whole.bar_at(at + piece.start(b + 1) - 1).0;
            (first..=last).map(cell).max().unwrap_or(1)
        })
        .collect()
}

/// Bar and beat -> beats from the song start (bar 1 beat 1 = 0).
pub(super) fn beat_pos(t: &Timing, bar: i64, beat: f64) -> f64 {
    if t.steady() {
        return (bar - 1) as f64 * 4.0 + (beat - 1.0);
    }
    t.beat_at(bar as f64) + (beat - 1.0)
}

/// `clip=3` or `clip=3,7,12`: indexes from the clip list, sorted, each once.
pub(super) fn clip_ids(text: &str) -> CR<Vec<usize>> {
    let mut ids = vec![];
    for part in text.split(',') {
        let p = py::strip(part);
        match p.parse::<usize>() {
            Ok(i) => ids.push(i),
            Err(_) => return bad(format!("clip: '{text}' is not a clip index or a list of them (clip=3 or clip=3,7,12)")),
        }
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// Keep only the clips named by clip=: each must be one of `sel` (the clips the place picks).
pub(super) fn pick_ids(sel: Vec<usize>, ids: Option<&Vec<usize>>, track: &str, where_: &str) -> CR<Vec<usize>> {
    let Some(ids) = ids else { return Ok(sel) };
    for i in ids {
        if !sel.contains(i) {
            return bad(format!("clip [{i}] is not a {track} clip at {where_} (clip {track} lists them)"));
        }
    }
    Ok(ids.clone())
}

pub(super) fn clip_start(t: &Timing, c: &Clip) -> f64 {
    beat_pos(t, c.bars[0], c.beat.v)
}

/// Clip length in beats (beats=, or to the end of its last bar).
pub(super) fn clip_len(t: &Timing, c: &Clip) -> f64 {
    match c.beats {
        Some(b) => b.v,
        None if t.steady() => (c.bars[1] - c.bars[0] + 1) as f64 * 4.0 - (c.beat.v - 1.0),
        None => t.beat_at((c.bars[1] + 1) as f64) - clip_start(t, c),
    }
}

/// Beats from the song start -> (bar, beat), rounded to a millionth of a beat.
fn at(t: &Timing, p: f64) -> (i64, f64) {
    let p = py::round(p, 6);
    if t.steady() {
        let bar = (p / 4.0 + 1e-9).floor() as i64 + 1;
        return (bar, py::round(p - (bar - 1) as f64 * 4.0 + 1.0, 6));
    }
    let bar = (t.bar_at_beat(p + 1e-9)).floor() as i64;
    (bar, py::round(p - t.beat_at(bar as f64) + 1.0, 6))
}

/// Whether beat position `p` is a bar line, and which bar starts there.
fn bar_line(t: &Timing, p: f64) -> Option<i64> {
    let (bar, beat) = at(t, p);
    ((beat - 1.0).abs() < 1e-9).then_some(bar)
}

pub(super) fn point(text: &str, what: &str, tm: &Timing) -> CR<(i64, f64)> {
    let r = rx!(r"\A(\d+)(?::(\d+(?:\.\d+)?))?\z");
    let Some(m) = r.captures(py::strip(text)) else {
        return bad(format!("{what} '{text}': write a bar (37) or bar:beat (37:2.5)"));
    };
    let bar: i64 = m[1].parse().unwrap_or(i64::MAX);
    let beat = m.get(2).and_then(|x| py::parse_float(x.as_str())).unwrap_or(1.0);
    let bb = if (1..1_000_000_000).contains(&bar) { tm.bar_beats(bar) } else { 4.0 };
    if bar < 1 || !(1.0..1.0 + bb).contains(&beat) {
        if bar >= 1 && bb != 4.0 {
            let (n, d) = tm.sig_at_bar(bar);
            return bad(format!("{what} '{text}': beats run 1 to {} in bar {bar} ({n}/{d})", py::g(py::round(bb + 1.0 - 0.01, 2))));
        }
        return bad(format!("{what} '{text}': bars start at 1 and beats run 1 to 4.99"));
    }
    Ok((bar, beat))
}

/// Put clip c at beat position p with the given length in beats.
pub(super) fn set_place(t: &Timing, c: &mut Clip, p: f64, length: f64, keep_to_bar_end: bool) -> CR<()> {
    if p < -1e-9 {
        return bad(format!("a {} clip would start before bar 1", c.track));
    }
    let (bar, beat) = at(t, p);
    if t.steady() {
        if keep_to_bar_end && (beat - 1.0).abs() < 1e-9 && c.beats.is_none() && (length / 4.0 - (length / 4.0).round_ties_even()).abs() < 1e-9 {
            let nb = py::round0(length / 4.0);
            c.bars = [bar, bar + nb - 1];
            c.beat = Num::f(1.0);
            return Ok(());
        }
    } else if keep_to_bar_end && (beat - 1.0).abs() < 1e-9 && c.beats.is_none() {
        if let Some(end) = bar_line(t, p + length).filter(|e| *e > bar) {
            c.bars = [bar, end - 1];
            c.beat = Num::f(1.0);
            return Ok(());
        }
    }
    c.beat = Num::f(beat);
    c.beats = Some(Num::f(py::round(length, 6)));
    c.bars = place(t, bar, bar, beat, c.beats.map(|b| b.v));
    Ok(())
}

fn clip_move(s: &mut Session, a: &[String], keep: bool) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    let x = split_args_at(a, 1, &NoteChange::FLAGS, Some(&NoteChange::KEYS))?;
    let pos = &x.pos;
    if pos.len() != 4 || pos[2] != "to" {
        return bad(format!("clip {} <track|*> <bars> to <bar[:beat]> [track=] [clip=]", if keep { "copy" } else { "move" }));
    }
    let change = NoteChange::parse(&x, keep)?;
    let ids = x.kv.get("clip").map(|v| clip_ids(v)).transpose()?;
    let (track, where_, target) = (pos[0].clone(), pos[1].clone(), pos[3].clone());
    // `*` takes the clips of every track; each keeps its track
    let all = track == "*";
    if all {
        if x.kv.contains_key("track") {
            return bad("track= puts the clips on one track; with * every track keeps its own clips");
        }
    } else {
        song.track(&track)?;
    }
    let (first, last, beat) = parse_where(&where_, song)?;
    let from_beat = rx!(r"\A\d+:\d+(?:\.\d+)?(?:-\d+)?\z").is_match(py::strip(&where_));
    let (tbar, tbeat) = point(&target, "target", &song.timing())?;
    let dest = x.kv.get("track").cloned().unwrap_or_else(|| track.clone());
    if !all {
        let t = song.track(&dest)?;
        if t.kind != "track" {
            return bad(format!("'{dest}' is a {} track; clips go on plain tracks", t.kind));
        }
    }
    let tm = song.timing();
    let origin = beat_pos(&tm, first, beat);
    let off = beat_pos(&tm, tbar, tbeat) - origin;
    let sel: Vec<usize> = song
        .clips
        .iter()
        .enumerate()
        .filter(|(_, c)| (all || c.track == track) && first <= c.bars[0] && c.bars[0] <= last && (!from_beat || clip_start(&tm, c) >= origin - 1e-6))
        .map(|(i, _)| i)
        .collect();
    let sel = if sel.is_empty() { sel } else { pick_ids(sel, ids.as_ref(), &track, &where_)? };
    if sel.is_empty() {
        let through = playing_through(song, &|c: &Clip| all || c.track == track, first);
        let verb = if keep { "copy" } else { "move" };
        return bad(format!(
            "no clips on {} start in bars {first}-{last}{}{}",
            if all { "any track" } else { &track },
            if from_beat { format!(" from beat {}", py::g(beat)) } else { String::new() },
            match through.first() {
                Some((_, b)) => format!(
                    ". {} into them: clip {verb} {track} {} to ... takes {} whole; clip split {track} {first} cuts there first, then bars {first}-{last} {verb}",
                    through_text(&through),
                    b[0],
                    if through.len() == 1 { "it" } else { "the first" }
                ),
                None => String::new(),
            }
        ));
    }
    if off.abs() < 1e-9 && dest == track {
        return bad(format!("the clips are already at {target}{}", if keep { "; a copy there would double them" } else { "" }));
    }
    // a move by whole bars: bar-long clips keep their bars (under time signatures: from a bar
    // line to a bar line)
    let whole_bars = if tm.steady() { (off / 4.0 - (off / 4.0).round_ties_even()).abs() < 1e-9 } else { (beat - 1.0).abs() < 1e-9 && (tbeat - 1.0).abs() < 1e-9 };
    let bar_shift = if tm.steady() { py::round0(off / 4.0) } else { tbar - first };
    let mut moved: Vec<Clip> = vec![];
    for &i in &sel {
        let mut c = song.clips[i].clone();
        let from = c.track.clone();
        if !all {
            c.track = dest.clone();
        }
        if whole_bars && c.beats.is_none() {
            let k = bar_shift;
            c.bars = [c.bars[0] + k, c.bars[1] + k];
            if c.bars[0] < 1 {
                return bad(format!("a {from} clip would start before bar 1"));
            }
        } else {
            let (st, ln) = (clip_start(&tm, &c), clip_len(&tm, &c));
            set_place(&tm, &mut c, st + off, ln, false)?;
        }
        moved.push(c);
    }
    let changed = change.map(|ch| ch.apply(song, &mut moved, all)).transpose()?;
    let same = {
        let stay: Vec<&Clip> = song.clips.iter().enumerate().filter(|(i, _)| keep || !sel.contains(i)).map(|(_, c)| c).collect();
        moved.iter().filter(|c| stay.contains(c)).count()
    };
    if keep {
        song.clips.extend(moved.iter().cloned());
    } else {
        for (i, c) in sel.iter().zip(moved.iter()) {
            song.clips[*i] = c.clone();
        }
    }
    song.validate()?;
    let n = moved.len();
    let b0 = moved.iter().map(|c| c.bars[0]).min().unwrap();
    let b1 = moved.iter().map(|c| c.bars[1]).max().unwrap();
    let span = if b0 == b1 { format!("bar {b0}") } else { format!("bars {b0}-{b1}") };
    let head = format!(
        "{} {n} {}clip{}{}",
        if keep { "copied" } else { "moved" },
        if all { String::new() } else { format!("{track} ") },
        pl(n),
        if all {
            let tracks: std::collections::BTreeSet<&str> = moved.iter().map(|c| c.track.as_str()).collect();
            format!(" on {} track{}", tracks.len(), pl(tracks.len()))
        } else if dest != track { format!(" to {dest}") } else { String::new() }
    );
    let mut out = vec![format!("{head}: {} {span}", if keep { "the copies play" } else { "now" })];
    out.extend(changed);
    if same > 0 {
        out.push(format!("{same} of them land on an identical clip already there, so those play doubled; undo if that is not what you want"));
    }
    Ok(out)
}

fn clip_set(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let settings = s.env.settings.clone();
    let pkeys = plugin_keys(s);
    let song = s.need_mut()?;
    let keys = ["beats", "len", "gain", "start", "notes", "sample", "fade_in", "fade_out", "fade_curve", "transpose", "octave", "glide", "vel", "velocity", "release", "name", "color", "clip", "swing", "accent", "key"];
    let mut x = split_args_at(a, 1, &["loop", "noloop", "reverse", "noreverse", "mute", "unmute"], Some(&keys))?;
    if x.pos.len() != 2 {
        return bad("clip set <track> <bar[:beat]> <option>=<value> ...");
    }
    let track = x.pos[0].clone();
    song.track(&track)?;
    let (bar, beat) = point(&x.pos[1], "where", &song.timing())?;
    let has_beat = x.pos[1].contains(':');
    let mut on: Vec<usize> = song
        .clips_on(&track)
        .into_iter()
        .filter(|(_, c)| c.bars[0] == bar && (!has_beat || (c.beat.v - beat).abs() < 1e-6))
        .map(|(i, _)| i)
        .collect();
    if let Some(cv) = x.kv.shift_remove("clip") {
        let k = num(&cv, "clip", &[], None, None)? as i64;
        let hit: Vec<usize> = on.iter().copied().filter(|i| *i as i64 == k).collect();
        if hit.is_empty() {
            return bad(format!("clip [{k}] is not a {track} clip that starts at {} (clip {track} {bar} lists them)", x.pos[1]));
        }
        on = hit;
    }
    if on.is_empty() {
        let here: Vec<&Clip> = song.clips_on(&track).into_iter().filter(|(_, c)| c.bars[0] == bar).map(|(_, c)| c).collect();
        let extra = if here.is_empty() {
            String::new()
        } else {
            format!("; clips there start at beats {}", here.iter().map(|c| py::g(c.beat.v)).collect::<Vec<_>>().join(", "))
        };
        let through = if here.is_empty() { playing_through(song, &|c: &Clip| c.track == track, bar) } else { vec![] };
        let hint = match through.first() {
            Some((_, b)) => format!(
                ". {} through it: clip set {track} {} ... changes {} whole; clip split {track} {bar} cuts there first, then clip set {track} {bar} changes it from bar {bar}",
                through_text(&through),
                b[0],
                if through.len() == 1 { "it" } else { "the first" }
            ),
            None => String::new(),
        };
        return bad(format!(
            "no {track} clip starts at bar {bar}{}{extra}{hint}",
            if has_beat { format!(" beat {}", py::g(beat)) } else { String::new() }
        ));
    }
    if on.len() > 1 {
        let rows = on.iter().map(|i| format!("[{i}] beat {} {}", py::g(song.clips[*i].beat.v), song.clips[*i].sample).trim_end().to_string()).collect::<Vec<_>>().join(", ");
        return bad(format!("{} {track} clips start there ({rows}); give bar:beat or clip=<index>", on.len()));
    }
    let idx = on[0];
    let c = song.clips[idx].clone();
    if x.kv.is_empty() && x.fl.is_empty() {
        return bad("nothing to set; options: beats=, gain=, start=, notes=, sample=, fade_in=, fade_out=, fade_curve=, transpose=, octave=, glide=, vel=, release=, swing=, accent=, key=, loop, noloop, reverse, noreverse, mute, unmute");
    }
    let sample = x.kv.shift_remove("sample");
    let fl2: BTreeSet<String> = x.fl.iter().filter(|f| *f == "loop" || *f == "reverse" || *f == "mute").cloned().collect();
    let mut kw = clip_kw(&x.kv, &fl2)?;
    if x.fl.contains("noloop") {
        kw.insert(st("loop"), KV::B(false));
    }
    if x.fl.contains("noreverse") {
        kw.insert(st("reverse"), KV::B(false));
    }
    if x.fl.contains("unmute") {
        kw.insert(st("mute"), KV::B(false));
    }
    if let Some(sm) = &sample {
        song.sample(sm)?;
        kw.insert(st("sample"), KV::S(sm.clone()));
    }
    let audio_only = ["start", "loop", "reverse", "fade_in_ms", "fade_out_ms", "fade_curve", "transpose", "name", "color"];
    let note_only = ["notes", "octave", "glide_ms", "velocity", "release_ms", "swing", "accent", "key"];
    for k in kw.keys() {
        if c.is_note() && audio_only.contains(&k.as_str()) {
            return bad(format!("{} is for audio clips; this is a note clip", k.split('_').next().unwrap()));
        }
        if !c.is_note() && note_only.contains(&k.as_str()) {
            return bad(format!("{} is for note clips; this is an audio clip", k.split('_').next().unwrap()));
        }
    }
    let tm = song.timing();
    if let Some(KV::F(b)) = kw.get("beats").cloned() {
        kw.insert(st("bars"), KV::Bars(place(&tm, c.bars[0], c.bars[0], c.beat.v, Some(b))));
    }
    if kw.contains_key("notes") {
        let mut n = song.clips[idx].clone();
        apply_clip(&mut n, &kw);
        song.clip_fits(&n, crate::roll::Fit::Exact).map_err(|e| CmdError::Bad(format!("notes: {e}")))?;
    }
    song.set_clip(idx, |c| apply_clip(c, &kw))?;
    let mut lines = vec![format!("clip [{idx}] on {track}: {}", clip_brief(song, &song.clips[idx]))];
    // new notes, or the same notes read in another octave or key: say which are outside the key
    // and which the instrument has no key for
    if ["notes", "octave", "key"].iter().any(|k| kw.contains_key(*k)) {
        lines.extend(outside_key_line(song, idx));
        lines.extend(outside_keys_line(song, &settings, &pkeys, idx));
    }
    if let Some(sm) = sample {
        if sm.contains('.') {
            sample_info(s, &sm)?;
        }
    }
    Ok(lines)
}

/// `clip stretch <track> <bar[:beat]> to|from <bar[:beat]> [clip=]`: move an audio clip's end
/// (to) or start (from) and stretch its sample to fill the new length, pitch kept. The stretch
/// counts seconds, so it follows tempo changes; what plays at the clip start stays there.
fn clip_stretch(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    let x = split_args(a, &[], Some(&["clip"]))?;
    let pos = &x.pos;
    if pos.len() != 4 || (pos[2] != "to" && pos[2] != "from") {
        return bad("clip stretch <track> <bar[:beat]> to|from <bar[:beat]> [clip=]");
    }
    let track = pos[0].clone();
    song.track(&track)?;
    let tm = song.timing();
    let (bar, beat) = point(&pos[1], "where", &tm)?;
    let has_beat = pos[1].contains(':');
    let (tbar, tbeat) = point(&pos[3], "edge", &tm)?;
    let mut on: Vec<usize> = song
        .clips_on(&track)
        .into_iter()
        .filter(|(_, c)| c.bars[0] == bar && (!has_beat || (c.beat.v - beat).abs() < 1e-6))
        .map(|(i, _)| i)
        .collect();
    if let Some(cv) = x.kv.get("clip") {
        let ids = clip_ids(cv)?;
        if ids.len() != 1 {
            return bad("clip stretch takes one clip: clip=<index>");
        }
        on = pick_ids(on, Some(&ids), &track, &pos[1])?;
    }
    let idx = match on.len() {
        0 => return bad(format!("no {track} clip starts at {}", pos[1])),
        1 => on[0],
        n => return bad(format!("{n} {track} clips start there; give bar:beat or clip=<index>")),
    };
    let c = song.clips[idx].clone();
    if c.is_note() {
        return bad("stretch is for audio clips; this is a note clip");
    }
    let (p0, p1) = (clip_start(&tm, &c), clip_start(&tm, &c) + clip_len(&tm, &c));
    let q = beat_pos(&tm, tbar, tbeat);
    let (n0, n1) = if pos[2] == "to" { (p0, q) } else { (q, p1) };
    if n1 - n0 < 1.0 / 64.0 - 1e-9 {
        return bad(format!("the clip would end before it starts (it plays {} to {})", pos[1], at_text(&tm, p1)));
    }
    if (n0 - p0).abs() < 1e-9 && (n1 - p1).abs() < 1e-9 {
        return bad(format!("the clip already {} at {}", if pos[2] == "to" { "ends" } else { "starts" }, pos[3]));
    }
    if c.warped() {
        // a warped clip stretches in beats: its markers and tempo scale, the start stays
        let k = (n1 - n0) / (p1 - p0);
        let mut n = c.clone();
        n.warp_bpm = Num::f(py::round(c.warp_bpm.v / k, 6));
        for m in &mut n.warp_markers {
            m.beat = Num::f(py::round(m.beat.v * k, 6));
        }
        set_place(&tm, &mut n, n0, n1 - n0, c.beats.is_none())?;
        song.set_clip(idx, |cl| *cl = n)?;
        return Ok(vec![format!("clip [{idx}] on {track}: {}", clip_text(&song.clips[idx]))]);
    }
    let secs = |a: f64, b: f64| tm.beat_time(b) - tm.beat_time(a);
    let r = py::round(c.stretch.v * secs(n0, n1) / secs(p0, p1), 6);
    let (lo, hi) = crate::song::STRETCH_RANGE;
    if !(lo - 1e-9..=hi + 1e-9).contains(&r) {
        return bad(format!("that plays the sample {} times as long; a clip stretches {} to {} times", py::g(r), py::g(lo), py::g(hi)));
    }
    let mut n = c.clone();
    n.start = Num::f(py::round(c.start.v * r / c.stretch.v, 9));
    n.stretch = Num::f(r);
    set_place(&tm, &mut n, n0, n1 - n0, c.beats.is_none())?;
    song.set_clip(idx, |cl| *cl = n)?;
    Ok(vec![format!("clip [{idx}] on {track}: {}", clip_text(&song.clips[idx]))])
}

/// The fade, in milliseconds, at a seam where one take's piece meets another's in a comp.
const SEAM_FADE_MS: f64 = 5.0;

/// The clips of a take group on a track, as indexes into `song.clips`.
fn take_ids(song: &Song, track: &str, group: &str) -> Vec<usize> {
    song.clips.iter().enumerate().filter(|(_, c)| c.track == track && c.take_group == group).map(|(i, _)| i).collect()
}

/// The places a take plays (its unmuted pieces joined where they touch), as `plays <a> to <b>` text.
fn take_plays(song: &Song, tm: &Timing, ids: &[usize], take: i64) -> String {
    let mut spans: Vec<(f64, f64)> = ids
        .iter()
        .map(|i| &song.clips[*i])
        .filter(|c| c.take == take && !c.mute)
        .map(|c| (clip_start(tm, c), clip_start(tm, c) + clip_len(tm, c)))
        .collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut joined: Vec<(f64, f64)> = vec![];
    for (a, b) in spans {
        match joined.last_mut() {
            Some(l) if a <= l.1 + 1e-6 => l.1 = l.1.max(b),
            _ => joined.push((a, b)),
        }
    }
    if joined.is_empty() {
        return "muted".into();
    }
    joined.iter().map(|(a, b)| format!("plays {} to {}", at_text(tm, *a), at_text(tm, *b))).collect::<Vec<_>>().join(", ")
}

/// Where unmuted audio pieces of different takes touch, both get a short fade so the cut does not
/// click; where they are pieces of one take the fades are 0 again.
fn take_seams(song: &mut Song, tm: &Timing, track: &str, group: &str) -> CR<()> {
    let mut aud: Vec<(f64, f64, usize)> = take_ids(song, track, group)
        .into_iter()
        .filter(|i| !song.clips[*i].mute && !song.clips[*i].is_note())
        .map(|i| (clip_start(tm, &song.clips[i]), clip_start(tm, &song.clips[i]) + clip_len(tm, &song.clips[i]), i))
        .collect();
    aud.sort_by(|a, b| a.0.total_cmp(&b.0));
    for w in aud.windows(2) {
        let ((_, e, i), (b, _, j)) = (w[0], w[1]);
        if (e - b).abs() > 1e-6 {
            continue;
        }
        let ms = if song.clips[i].take == song.clips[j].take { 0.0 } else { SEAM_FADE_MS };
        song.set_clip(i, |c| c.fade_out_ms = Num::f(ms))?;
        song.set_clip(j, |c| c.fade_in_ms = Num::f(ms))?;
    }
    Ok(())
}

/// `clip take <track> [<group> [<take> [<bar[:beat]> to <bar[:beat]>]]]`: the takes of a loop
/// recording. Alone it lists the groups on a track; with a group, its takes and where each
/// plays; with a take number, that take plays the whole range and the others mute; with a
/// range too, it plays only from the first place to the second (the takes are split there) and
/// the others mute there: a comp, made of plain clips and mutes.
fn clip_take(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    const USAGE: &str = "clip take <track> [<group> [<take> [<bar[:beat]> to <bar[:beat]>]]]";
    let x = split_args(a, &[], Some(&[]))?;
    let pos = &x.pos;
    if !matches!(pos.len(), 1 | 2 | 3 | 6) || (pos.len() == 6 && pos[4] != "to") {
        return bad(USAGE);
    }
    let track = pos[0].clone();
    s.need()?.track(&track)?;
    let tm = s.need()?.timing();
    if pos.len() == 1 {
        let song = s.need()?;
        let mut groups: Vec<String> = vec![];
        for (_, c) in song.clips_on(&track) {
            if !c.take_group.is_empty() && !groups.contains(&c.take_group) {
                groups.push(c.take_group.clone());
            }
        }
        if groups.is_empty() {
            return Ok(vec![format!("no takes on {track}")]);
        }
        return Ok(groups
            .iter()
            .map(|g| {
                let ids = take_ids(song, &track, g);
                let mut takes: Vec<i64> = ids.iter().map(|i| song.clips[*i].take).collect();
                takes.sort_unstable();
                takes.dedup();
                let a = ids.iter().map(|i| clip_start(&tm, &song.clips[*i])).fold(f64::INFINITY, f64::min);
                let b = ids.iter().map(|i| clip_start(&tm, &song.clips[*i]) + clip_len(&tm, &song.clips[*i])).fold(0.0, f64::max);
                format!("{g}: {} take{}, {} to {}", takes.len(), pl(takes.len()), at_text(&tm, a), at_text(&tm, b))
            })
            .collect());
    }
    let group = pos[1].clone();
    let ids = take_ids(s.need()?, &track, &group);
    if ids.is_empty() {
        return bad(format!("no takes named {group} on {track} (clip take {track} lists them)"));
    }
    let mut takes: Vec<i64> = {
        let song = s.need()?;
        ids.iter().map(|i| song.clips[*i].take).collect()
    };
    takes.sort_unstable();
    takes.dedup();
    if pos.len() == 2 {
        let song = s.need()?;
        let mut out = vec![format!("{group}: {} take{}", takes.len(), pl(takes.len()))];
        for t in &takes {
            out.push(format!("  take {t}: {}", take_plays(song, &tm, &ids, *t)));
        }
        return Ok(out);
    }
    let n: i64 = match pos[2].parse() {
        Ok(n) if takes.contains(&n) => n,
        _ => return bad(format!("{group} has takes {}; '{}' is not one of them", takes.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", "), pos[2])),
    };
    let mut range = None;
    if pos.len() == 6 {
        let (fb, fbeat) = point(&pos[3], "from", &tm)?;
        let (tb, tbeat) = point(&pos[5], "to", &tm)?;
        let (p0, p1) = (beat_pos(&tm, fb, fbeat), beat_pos(&tm, tb, tbeat));
        if p1 <= p0 + 1e-6 {
            return bad(format!("{} must come after {}", pos[5], pos[3]));
        }
        for (p, text) in [(p0, &pos[3]), (p1, &pos[5])] {
            let song = s.need()?;
            let across: Vec<String> = take_ids(song, &track, &group)
                .into_iter()
                .filter(|i| clip_start(&tm, &song.clips[*i]) < p - 1e-6 && clip_start(&tm, &song.clips[*i]) + clip_len(&tm, &song.clips[*i]) > p + 1e-6)
                .map(|i| i.to_string())
                .collect();
            if !across.is_empty() {
                clip_split(s, &[track.clone(), text.clone(), format!("clip={}", across.join(","))])?;
            }
        }
        range = Some((p0, p1));
    }
    let song = s.need_mut()?;
    let ids = take_ids(song, &track, &group);
    let mut inside = vec![];
    for &i in &ids {
        let c = &song.clips[i];
        let (a, b) = (clip_start(&tm, c), clip_start(&tm, c) + clip_len(&tm, c));
        if range.map_or(true, |(p0, p1)| a >= p0 - 1e-6 && b <= p1 + 1e-6) {
            inside.push(i);
        }
    }
    if !inside.iter().any(|i| song.clips[*i].take == n) {
        return bad(format!("take {n} has nothing between {} and {}", pos.get(3).map_or("the start", |v| v), pos.get(5).map_or("the end", |v| v)));
    }
    for &i in &inside {
        let mute = song.clips[i].take != n;
        song.set_clip(i, |c| c.mute = mute)?;
    }
    take_seams(song, &tm, &track, &group)?;
    let ids = take_ids(song, &track, &group);
    Ok(vec![format!("{group}: take {n} {}", take_plays(song, &tm, &ids, n))])
}

/// `clip crossfade <track> <bar[:beat]> [clip=]`: two audio clips on a track that overlap get
/// matching fades over the overlap: the earlier one fades out and the later one fades in, each
/// as long as the overlap and on the equal-power curve (`fade_curve`). The clip given is either
/// one: the one that starts at the point, crossfaded with the clip it overlaps at its start, or
/// else with the clip that starts inside it. The fades are in milliseconds, set from the
/// tempo as it is now.
fn clip_crossfade(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need_mut()?;
    let x = split_args(a, &[], Some(&["clip"]))?;
    if x.pos.len() != 2 {
        return bad("clip crossfade <track> <bar[:beat]> [clip=]");
    }
    let track = x.pos[0].clone();
    song.track(&track)?;
    let tm = song.timing();
    let (bar, beat) = point(&x.pos[1], "where", &tm)?;
    let has_beat = x.pos[1].contains(':');
    let mut on: Vec<usize> = song
        .clips_on(&track)
        .into_iter()
        .filter(|(_, c)| c.bars[0] == bar && (!has_beat || (c.beat.v - beat).abs() < 1e-6))
        .map(|(i, _)| i)
        .collect();
    if let Some(cv) = x.kv.get("clip") {
        let ids = clip_ids(cv)?;
        if ids.len() != 1 {
            return bad("clip crossfade takes one clip: clip=<index>");
        }
        on = pick_ids(on, Some(&ids), &track, &x.pos[1])?;
    }
    let idx = match on.len() {
        0 => return bad(format!("no {track} clip starts at {}", x.pos[1])),
        1 => on[0],
        n => return bad(format!("{n} {track} clips start there; give bar:beat or clip=<index>")),
    };
    let span = |c: &Clip| (clip_start(&tm, c), clip_start(&tm, c) + clip_len(&tm, c));
    let cur = song.clips[idx].clone();
    if cur.is_note() {
        return bad("a crossfade is for audio clips; this is a note clip");
    }
    let (c0, c1) = span(&cur);
    const EPS: f64 = 1e-6;
    let others: Vec<(usize, f64, f64)> = song
        .clips_on(&track)
        .into_iter()
        .filter(|(i, c)| *i != idx && !c.is_note())
        .map(|(i, c)| {
            let (a, b) = span(c);
            (i, a, b)
        })
        .collect();
    // the clip before: starts earlier and ends after this one starts
    let before = others.iter().filter(|(_, a, b)| *a < c0 - EPS && *b > c0 + EPS).max_by(|p, q| p.1.total_cmp(&q.1));
    // else the clip after: starts after this one starts and before it ends
    let after = others.iter().filter(|(_, a, _)| *a > c0 + EPS && *a < c1 - EPS).min_by(|p, q| p.1.total_cmp(&q.1));
    let (first, second) = match (before, after) {
        (Some(b), _) => (b.0, idx),
        (None, Some(n)) => (idx, n.0),
        _ => return bad(format!("no audio clip on {track} overlaps the clip at {}", x.pos[1])),
    };
    let (_, a1) = span(&song.clips[first]);
    let (b0, b1) = span(&song.clips[second]);
    if a1 > b1 + EPS {
        return bad(format!("the clip at {} lies inside the other; a crossfade needs the first to end inside the second", at_text(&tm, b0)));
    }
    let ms = py::round((tm.beat_time(a1) - tm.beat_time(b0)) * 1000.0, 3);
    if ms <= 0.0 || ms > 60000.0 {
        return bad(format!("the overlap is {} ms; a crossfade is up to 60000 ms", py::g(ms)));
    }
    song.set_clip(first, |c| {
        c.fade_out_ms = Num::f(ms);
        c.fade_curve = "equal_power".into();
    })?;
    song.set_clip(second, |c| {
        c.fade_in_ms = Num::f(ms);
        c.fade_curve = "equal_power".into();
    })?;
    Ok(vec![format!("crossfade on {track}: clip [{first}] into clip [{second}] over {} ms, from {}", py::g(ms), at_text(&tm, b0))])
}

/// Beats from the start -> `bar` or `bar:beat`.
fn at_text(t: &Timing, p: f64) -> String {
    let (bar, beat) = at(t, p);
    if (beat - 1.0).abs() < 1e-9 { bar.to_string() } else { format!("{bar}:{}", py::g(beat)) }
}

/// Note text -> one token per 1/12 beat (48 per bar): each written step plus '.' holds.
fn note_steps(text: &str) -> CR<Vec<String>> {
    let mut bars: Vec<&str> = text.split('|').collect();
    if bars.last().map(|b| py::strip(b).is_empty()).unwrap_or(false) {
        bars.pop();
    }
    let mut out = vec![];
    for b in bars {
        let tk = py::split(b);
        if !TOKENS_PER_BAR.contains(&tk.len()) {
            return bad(format!("note text bar '{}' has {} steps", py::strip(b), tk.len()));
        }
        let k = 48 / tk.len();
        for t in tk {
            out.push(t.to_string());
            out.extend(std::iter::repeat(st(".")).take(k - 1));
        }
    }
    Ok(out)
}

/// 48 steps per bar -> note text with the fewest steps per bar that keep every note in place.
fn note_text(steps: &[String]) -> String {
    let mut bars = vec![];
    for chunk in steps.chunks(48) {
        for k in TOKENS_PER_BAR {
            let g = 48 / k;
            if (0..48).filter(|j| j % g != 0).all(|j| chunk.get(j).map(|x| x == ".").unwrap_or(true)) {
                bars.push(chunk.iter().step_by(g).cloned().collect::<Vec<_>>().join(" "));
                break;
            }
        }
    }
    bars.join(" | ")
}

pub(super) fn clip_split(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let x = split_args(a, &[], Some(&["clip"]))?;
    let ids = x.kv.get("clip").map(|v| clip_ids(v)).transpose()?;
    let a = &x.pos[..];
    if a.len() != 2 {
        return bad("clip split <track> <bar:beat> [clip=]");
    }
    let track = a[0].clone();
    s.need()?.track(&track)?;
    let (bar, beat) = point(&a[1], "split point", &s.need()?.timing())?;
    let tm = s.need()?.timing();
    let p = beat_pos(&tm, bar, beat);
    let hits: Vec<usize> = s
        .need()?
        .clips_on(&track)
        .into_iter()
        .filter(|(_, c)| clip_start(&tm, c) < p - 1e-6 && clip_start(&tm, c) + clip_len(&tm, c) > p + 1e-6)
        .map(|(i, _)| i)
        .collect();
    if hits.is_empty() {
        return bad(format!("no {track} clip plays across bar {bar} beat {}", py::g(beat)));
    }
    let hits = pick_ids(hits, ids.as_ref(), &track, &format!("bar {bar} beat {} (it must play across the point)", py::g(beat)))?;
    let mut new_clips: HashMap<usize, Vec<Clip>> = HashMap::new();
    // `text`: the beats of one pass of the whole clip's note text
    let cut_marks = |tm: &Timing, whole: &Clip, text: Option<f64>, pieces: &mut Vec<Clip>| {
        let c0 = clip_start(tm, whole);
        let total = clip_len(tm, whole);
        for x in pieces.iter_mut() {
            x.cut_lanes(clip_start(tm, x) - c0, clip_len(tm, x), total, text);
        }
    };
    for &i in &hits {
        let song = s.need()?;
        let beat_s = song.beat_s();
        let c = song.clips[i].clone();
        let d = p - clip_start(&tm, &c);
        let rest = clip_len(&tm, &c) - d;
        let mut one = c.clone();
        set_place(&tm, &mut one, clip_start(&tm, &c), d, c.beats.is_none())?;
        let mut two = c.clone();
        let mut pieces = vec![one];
        if c.is_pattern() {
            // the second piece plays on from the same place in the pattern; past the end of a
            // pattern that does not loop it would be silent, so it goes
            let len = crate::pattern::length(&song.patterns.iter().find(|x| x.name == c.pattern).ok_or_else(|| CmdError::Bad(format!("no pattern '{}'", c.pattern)))?.clone());
            let at = c.pattern_start.v + d;
            if c.r#loop || at < len - 1e-9 {
                two.pattern_start = Num::f(py::round(at.rem_euclid(len), 6));
                set_place(&tm, &mut two, p, rest, c.beats.is_none())?;
                pieces.push(two);
            }
        } else if let Some(notes) = c.notes.as_ref().filter(|n| !crate::roll::is_plain(n) || !song.clip_feel(&c).is_plain() || !song.sigs.is_empty()) {
            // velocities, mutes, slides, voices, fine steps, swing, accents or time signatures:
            // the second part gets the notes it plays written out from the split point (a note
            // held across the point starts there), on the bars it starts on
            let text = crate::roll::Text::read(notes).map_err(CmdError::Bad)?;
            let j = d * crate::roll::TICKS_PER_BEAT as f64;
            // a place is kept to a millionth of a beat, so a third of a beat is a few 100000ths of a step off
            if (j - j.round()).abs() > 2e-4 {
                return bad(format!("a note clip splits on its 1/48-beat grid; bar {bar} beat {} is between steps", py::g(beat)));
            }
            let len = (rest * crate::roll::TICKS_PER_BEAT as f64).round() as i64;
            let at = j.round() as i64;
            let whole = song.clip_meter(&c);
            let played = text.played(&whole, at, len);
            set_place(&tm, &mut two, p, rest, c.beats.is_none())?;
            let piece = song.clip_meter(&two);
            let bars = piece.bars_for(len);
            // swing and accents count the steps of a bar, so the second part keeps them
            let floors = if song.clip_feel(&c).is_plain() { vec![] } else { split_floors(&crate::roll::bar_floors(notes), &whole, &piece, at, bars) };
            two.notes = Some(crate::roll::write_on(&piece, bars, &played, &floors));
            pieces.push(two);
        } else if let Some(notes) = &c.notes {
            let mut steps = note_steps(notes)?;
            if steps.is_empty() {
                return Err(CmdError::Internal("IndexError: list index out of range (at commands.py:1696)".into()));
            }
            if steps[0] == "." {
                steps[0] = st("-");
            }
            let j = d * 12.0;
            // a place is kept to a millionth of a beat, so a third of a beat is a few 100000ths of a step off
            if (j - j.round_ties_even()).abs() > 5e-5 {
                return bad(format!("a note clip splits on its 1/12-beat grid; bar {bar} beat {} is between steps", py::g(beat)));
            }
            let n = steps.len() as i64;
            let j = (py::round0(j)).rem_euclid(n) as usize;
            let held = if steps[j] == "." { (0..j).rev().map(|k| &steps[k]).find(|x| *x != ".").cloned().unwrap_or_else(|| st("-")) } else { st("-") };
            if held != "-" {
                let h = (j + 1..steps.len()).find(|k| steps[*k] != ".").unwrap_or(steps.len()) - j;
                let hold = (h as f64 / 12.0).min(rest);
                let mut parts = vec![held.clone()];
                parts.extend(std::iter::repeat(st(".")).take(((h as f64 / 48.0).ceil() as usize).saturating_sub(1)));
                two.notes = Some(parts.join(" | "));
                set_place(&tm, &mut two, p, hold, false)?;
                pieces.push(two);
                if rest - hold > 1e-6 {
                    let mut three = c.clone();
                    let k = (j + h) % steps.len();
                    let rot: Vec<String> = steps[k..].iter().chain(steps[..k].iter()).cloned().collect();
                    three.notes = Some(note_text(&rot));
                    set_place(&tm, &mut three, p + hold, rest - hold, c.beats.is_none())?;
                    pieces.push(three);
                }
            } else {
                let rot: Vec<String> = steps[j..].iter().chain(steps[..j].iter()).cloned().collect();
                two.notes = Some(note_text(&rot));
                set_place(&tm, &mut two, p, rest, c.beats.is_none())?;
                pieces.push(two);
            }
        } else {
            pieces[0].fade_out_ms = Num::f(0.0);
            two.fade_in_ms = Num::f(0.0);
            if c.warped() {
                // the markers stay: the second piece starts further into the map
                let map = crate::warp::WarpMap::of(&c);
                let first = map.beat_at(c.start.v);
                if !c.r#loop {
                    two.start = Num::f(py::round(map.sample_at(first + d), 9));
                    set_place(&tm, &mut two, p, rest, c.beats.is_none())?;
                    pieces.push(two);
                } else {
                    // a loop restarts at start=: play the rest of the current pass, then loop again
                    let frames = {
                        s.renderer()?;
                        let be = s.backends.clone();
                        let mut be = be.borrow_mut();
                        let b = be.samples.build(s.need()?, &c.sample)?;
                        b.frames as f64 / b.sr as f64
                    };
                    let pass = map.beat_at(frames) - first;
                    if pass <= 0.0 {
                        return bad(format!("the clip's start {} s is past the end of {}", c.start.repr(), c.sample));
                    }
                    let phase = d.rem_euclid(pass);
                    if phase < 1e-6 {
                        set_place(&tm, &mut two, p, rest, c.beats.is_none())?;
                        pieces.push(two);
                    } else {
                        let left = pass - phase;
                        two.r#loop = false;
                        two.start = Num::f(py::round(map.sample_at(first + phase), 9));
                        if left >= rest - 1e-6 {
                            two.fade_out_ms = c.fade_out_ms;
                            set_place(&tm, &mut two, p, rest, false)?;
                            pieces.push(two);
                        } else {
                            two.fade_out_ms = Num::f(0.0);
                            set_place(&tm, &mut two, p, left, false)?;
                            let mut three = c.clone();
                            three.fade_in_ms = Num::f(0.0);
                            set_place(&tm, &mut three, p + left, rest - left, false)?;
                            pieces.push(two);
                            pieces.push(three);
                        }
                    }
                }
            } else if !c.r#loop {
                let secs = if tm.steady() { d * beat_s } else { tm.beat_time(p) - tm.beat_time(clip_start(&tm, &c)) };
                two.start = Num::f(py::round(c.start.v + secs, 9));
                set_place(&tm, &mut two, p, rest, c.beats.is_none())?;
                pieces.push(two);
            } else {
                // a loop restarts at start=: play the rest of the current pass, then loop again from start=
                let built = {
                    s.renderer()?;
                    let be = s.backends.clone();
                    let mut be = be.borrow_mut();
                    // the sample as this clip plays it: built at the tempo where the clip starts
                    let song = s.need()?;
                    let bpm = song.clip_bpm(&tm, &c);
                    if bpm == song.tempo() {
                        be.samples.build(song, &c.build_name())?
                    } else {
                        be.samples.build(&song.at_bpm(bpm), &c.build_name())?
                    }
                };
                let song = s.need()?;
                let sr = built.sr as f64;
                let m = built.frames as i64;
                let st = py::round0(c.start.v * sr);
                let span = m - st;
                if span <= 0 {
                    return bad(format!("the clip's start {} s is past the end of {}", c.start.repr(), c.sample));
                }
                let c0 = py::round0(song.clip_span(&c).0 * sr);
                let k = if tm.steady() { py::round0((song.bar_time(1.0) + p * beat_s) * sr) } else { py::round0(tm.beat_time(p) * sr) } - c0;
                let phase = k.rem_euclid(span);
                if phase == 0 {
                    set_place(&tm, &mut two, p, rest, c.beats.is_none())?;
                    pieces.push(two);
                } else {
                    let left = if tm.steady() { (span - phase) as f64 / sr / beat_s } else { tm.time_beat(tm.beat_time(p) + (span - phase) as f64 / sr) - p };
                    two.r#loop = false;
                    two.start = Num::f((st + phase) as f64 / sr);
                    if left >= rest - 1e-6 {
                        two.fade_out_ms = c.fade_out_ms;
                        set_place(&tm, &mut two, p, rest, false)?;
                        pieces.push(two);
                    } else {
                        two.fade_out_ms = Num::f(0.0);
                        set_place(&tm, &mut two, p, left, false)?;
                        let mut three = c.clone();
                        three.fade_in_ms = Num::f(0.0);
                        set_place(&tm, &mut three, p + left, rest - left, false)?;
                        pieces.push(two);
                        pieces.push(three);
                    }
                }
            }
        }
        // a piece that starts in another section keeps the key the whole clip played in
        if c.is_note() {
            let key = song.clip_key(&c).to_string();
            for x in pieces.iter_mut().filter(|x| song.clip_key(x) != key) {
                x.key = key.clone();
            }
        }
        pieces.retain(|c| c.beats.map_or(true, |b| b.v >= MIN_PIECE_BEATS - 1e-9));
        if pieces.is_empty() {
            pieces.push(c.clone());
        }
        cut_marks(&tm, &c, song.clip_text_beats(&c), &mut pieces);
        new_clips.insert(i, pieces);
    }
    let song = s.need_mut()?;
    let mut out = vec![];
    for (i, c) in song.clips.iter().enumerate() {
        match new_clips.get(&i) {
            Some(v) => out.extend(v.iter().cloned()),
            None => out.push(c.clone()),
        }
    }
    song.clips = out;
    song.validate()?;
    let n = hits.len();
    let many = new_clips.values().any(|v| v.len() > 2);
    Ok(vec![format!(
        "split {n} {track} clip{} at bar {bar} beat {}{}",
        pl(n),
        py::g(beat),
        if many { format!(" ({} clips now)", new_clips.values().map(|v| v.len()).sum::<usize>()) } else { String::new() }
    )])
}

fn c_pattern(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    // `pattern new|set|row|...` works on named patterns (patterns.rs); a track with that name keeps
    // the one-shot form below
    let named = match a.first() {
        None => true,
        Some(w) => super::patterns::WORDS.contains(&w.as_str()) && !s.need()?.has_track(w),
    };
    if named {
        return super::patterns::run(s, a);
    }
    let song = s.need_mut()?;
    let x = split_args_at(a, 1, &["loop", "add", "reverse"], Some(&["gain", "step", "start", "fade_in", "fade_out", "swing"]))?;
    if x.pos.len() < 4 {
        return bad("pattern <track> <bars> <sample> \"<steps>\"");
    }
    let (track, where_, sample) = (x.pos[0].clone(), x.pos[1].clone(), x.pos[2].clone());
    let t = song.track(&track)?;
    if t.kind != "track" {
        return bad(format!("'{track}' is a {} track; clips go on plain tracks", t.kind));
    }
    let (first, last, _) = parse_where(&where_, song)?;
    let tm = song.timing();
    let text = x.pos[3..].join(" ");
    let text = crate::repeat::expand(&text).map_err(CmdError::Bad)?;
    let mut bars_txt: Vec<&str> = text.split('|').collect();
    if bars_txt.last().map(|b| py::strip(b).is_empty()).unwrap_or(false) {
        bars_txt.pop();
    }
    // (token, length in beats, its number in its bar of the text)
    let mut steps: Vec<(String, f64, usize)> = vec![];
    if let Some(st) = x.kv.get("step") {
        let Some(m) = rx!(r"\A1/(\d+)([tT]?)\z").captures(st) else { return bad("step= is a note value like 1/8, 1/16 or 1/8T") };
        let dn: f64 = m[1].parse::<f64>().unwrap_or(f64::INFINITY);
        if dn == 0.0 {
            return Err(CmdError::Internal("ZeroDivisionError: float division by zero (at commands.py:1799)".into()));
        }
        let stl = 4.0 / dn * if m[2].is_empty() { 1.0 } else { 2.0 / 3.0 };
        for b in &bars_txt {
            steps.extend(py::split(b).into_iter().enumerate().map(|(n, tk)| (tk.to_string(), stl, n)));
        }
    } else {
        // each bar of the text is spread over the song bar it lands on, so a bar is as long as the
        // song says (3/4, 7/8, ...); the text repeats bar by bar to fill the bars
        let words: Vec<Vec<&str>> = bars_txt.iter().map(|b| py::split(b)).collect();
        for (i, tk) in words.iter().enumerate() {
            if tk.is_empty() {
                return bad(format!("bar {} of the pattern is empty (use - for a rest)", i + 1));
            }
        }
        for j in 0..(last - first + 1) as usize {
            let (i, bar) = (j % words.len(), first + j as i64);
            let tk = &words[i];
            let num = tm.sig_at_bar(bar).0 as usize;
            let mut ok: Vec<usize> = TOKENS_PER_BAR.to_vec();
            if !tm.steady() {
                ok.extend([num, 2 * num, 4 * num]);
                ok.sort();
                ok.dedup();
            }
            if !ok.contains(&tk.len()) {
                return bad(format!(
                    "bar {} of the pattern has {} steps{}; a bar needs {} (or set step=1/16 and any length){}",
                    i + 1,
                    tk.len(),
                    crate::repeat::off_by(tk.len(), &ok),
                    ok.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "),
                    if tm.steady() { String::new() } else { format!("; it lands on bar {bar}, which is {}/{}", tm.sig_at_bar(bar).0, tm.sig_at_bar(bar).1) }
                ));
            }
            let l = tm.bar_beats(bar) / tk.len() as f64;
            steps.extend(tk.iter().enumerate().map(|(n, x)| (x.to_string(), l, n)));
        }
    }
    if steps.is_empty() {
        return bad("the pattern has no steps");
    }
    let total = tm.span_beats(first, last);
    let plen: f64 = if x.kv.contains_key("step") { steps.iter().map(|(_, l, _)| l).sum() } else { 4.0 * bars_txt.len() as f64 };
    let base = sample.clone();
    song.sample(&base)?;
    let gain = match x.kv.get("gain") {
        Some(g) => num_db(g, "gain")?,
        None => 0.0,
    };
    let swing = match x.kv.get("swing") {
        Some(v) => swing_arg(v)?.map_or(50.0, |s| s.v),
        None => 50.0,
    };
    // beats that step k plays late: every second step of a bar, as in a named pattern
    let late = |k: usize| {
        let (_, l, n) = &steps[k % steps.len()];
        if n % 2 == 1 { (swing - 50.0) / 100.0 * 2.0 * l } else { 0.0 }
    };
    let mut hits: Vec<(String, f64, f64, crate::pattern::Step)> = vec![];
    let (mut pos_b, mut k, mut cur): (f64, usize, Option<usize>) = (0.0, 0, None);
    let digits = rx!(r"\A\d+\z");
    while pos_b < total - 1e-9 {
        let (tok, l, _) = &steps[k % steps.len()];
        let l = l.min(total - pos_b);
        // a hit ends where the next step starts, so it moves with that step
        let edge = if pos_b + l >= total - 1e-9 { 0.0 } else { late(k + 1) };
        if tok == "." {
            if let Some(ci) = cur {
                hits[ci].2 += l + edge - late(k);
            }
        } else if tok == "-" {
            cur = None;
        } else {
            // the hit's word, then its velocity and marks as in a named pattern's row: `x@80p-40`,
            // `3@60`, `clap2@90t7`; `x` takes marks with no velocity too (`xp-40`)
            let (word, step) = match tok.split_once('@') {
                Some((w, m)) => (w.to_string(), crate::pattern::hit_marks(&format!("@{m}"), tok).map_err(CmdError::Bad)?),
                None if tok.len() > 1 && tok.starts_with('x') && song.sample(tok).is_err() => ("x".to_string(), crate::pattern::hit_marks(&tok[1..], tok).map_err(CmdError::Bad)?),
                None => (tok.clone(), crate::pattern::Step::hit(127)),
            };
            let name = if word == "x" {
                base.clone()
            } else if digits.is_match(&word) {
                format!("{base}.{word}")
            } else {
                word
            };
            song.sample(&name)?;
            if late(k) < l {
                hits.push((name, pos_b + late(k), l + edge - late(k), step));
                cur = Some(hits.len() - 1);
            } else {
                cur = None;
            }
        }
        pos_b += l;
        k += 1;
    }
    let mut removed = 0;
    if !x.fl.contains("add") {
        let mut keep = vec![];
        for c in song.clips.drain(..) {
            if c.track == track && first <= c.bars[0] && c.bars[0] <= last {
                removed += 1;
            } else {
                keep.push(c);
            }
        }
        song.clips = keep;
    }
    let mut extra: IndexMap<String, KV> = IndexMap::new();
    if x.fl.contains("loop") {
        extra.insert(st("loop"), KV::B(true));
    }
    if x.fl.contains("reverse") {
        extra.insert(st("reverse"), KV::B(true));
    }
    if let Some(v) = x.kv.get("start") {
        extra.insert(st("start"), KV::F(seconds(v, "start")?));
    }
    for k2 in ["fade_in", "fade_out"] {
        if let Some(v) = x.kv.get(k2) {
            extra.insert(format!("{k2}_ms"), KV::F(num(v, k2, &["ms", "s"], None, None)?));
        }
    }
    // beats from the first bar -> (bar, beat in the bar, bar where a span of l beats ends)
    let origin = tm.beat_at(first as f64);
    for (name, o, l, h) in &hits {
        let (bar, beat, end) = if tm.steady() {
            let bar = first + py::float_floordiv(*o, 4.0) as i64;
            (bar, 1.0 + (o - 4.0 * (bar - first) as f64), first + ((o + l - 1e-9) / 4.0).floor() as i64)
        } else {
            let bar = tm.bar_at_beat(origin + o + 1e-9).floor() as i64;
            (bar, 1.0 + (origin + o - tm.beat_at(bar as f64)), tm.bar_at_beat(origin + o + l - 1e-9).floor() as i64)
        };
        let mut c = Clip::new(&track, [bar, end.max(bar)], name);
        c.beat = Num::f(py::round(beat, 6));
        c.beats = Some(Num::f(py::round(*l, 6)));
        c.gain_db = Num::f(if h.vel == crate::pattern::FULL { gain } else { py::round(gain + crate::pattern::gain_of(h.vel), 2) });
        c.pan = Num::f(py::round(h.pan as f64 / 100.0, 6));
        c.pitch = Num::f(py::round(h.pitch as f64 / 100.0, 6));
        if h.cut != 0 {
            c.filter_hz = Num::f(h.cut as f64);
            if h.res != 0 {
                c.filter_q = Num::f(h.res as f64 / 10.0);
            }
        }
        apply_clip(&mut c, &extra);
        song.clips.push(c);
    }
    song.validate()?;
    let mut used: Vec<String> = hits.iter().map(|h| h.0.clone()).collect::<BTreeSet<_>>().into_iter().collect();
    let key = |n: &String| -> (String, i64) {
        let mut it = n.split('.');
        let b = it.next().unwrap().to_string();
        (b, it.next().map(|x| x.parse::<i64>().unwrap_or(0)).unwrap_or(-1))
    };
    used.sort_by_key(key);
    let nb = (last - first + 1) as f64;
    let beats_on: f64 = hits.iter().map(|h| h.2).sum();
    let nhits = hits.len();
    for n in &used {
        if n.contains('.') {
            sample_info(s, n)?;
        }
    }
    Ok(vec![format!(
        "pattern on {track}: bars {first}-{last}, {}-bar pattern, {nhits} clips ({} per bar, {}% of beats sounding), uses {}{}",
        py::g(plen / 4.0),
        py::f(nhits as f64 / nb, 1),
        py::f(100.0 * beats_on / total, 0),
        used.join(" "),
        if removed > 0 { format!("; replaced {removed} old clips") } else { String::new() }
    )])
}

// ---------------------------------------------------------------- render, measure, show
fn out_file(s: &Session, first: i64, last: i64) -> CR<PathBuf> {
    let song = s.need()?;
    let mut label = if (first, last) == (1, song.info.bars) { s_("all") } else { format!("b{first}-{last}") };
    for sec in &song.info.sections {
        if sec.bars == [first, last] {
            label = sec.name.clone();
        }
    }
    Ok(s.layout().renders.join(format!("{}_{label}.wav", s.name)))
}

fn s_(x: &str) -> String {
    x.to_string()
}

fn level_rows(bars: &[(i64, f64)], label: &str, per: usize) -> Vec<String> {
    bars.chunks(per)
        .map(|ch| format!("{label} {}-{}: {}", ch[0].0, ch[ch.len() - 1].0, ch.iter().map(|b| py::f(b.1, 1)).collect::<Vec<_>>().join(" ")))
        .collect()
}

fn c_render(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need()?;
    // `check` (with `stems`): a render for the checks (`levels`, the check after a batch). The
    // stems folder gets the stems' figures in place of their WAVs (`Renderer::render_for_checks`).
    let x = split_args(a, &["nomp3", "stems", "check"], None)?;
    let (first, last) = parse_range(&x.pos, song)?;
    let mut f = out_file(s, first, last)?;
    let mp3 = !x.fl.contains("nomp3");
    let stems = x.fl.contains("stems");
    let check = stems && x.fl.contains("check");
    // a project's render with stems goes to its folder in the cache: say whose folder it is, and
    // hold it while the render writes there, so cleaning the cache leaves it alone
    let _busy = (stems && s.layout().project).then(|| {
        let folder = s.layout().outputs;
        crate::song_cache::mark(&folder, &s.path);
        crate::song_cache::busy(&folder)
    });
    if stems {
        let dir = s.layout().outputs.join(crate::layout::MEASURED_RENDERS);
        let _ = std::fs::remove_dir_all(&dir);
        f = dir.join(f.file_name().unwrap());
    }
    let r = {
        s.renderer()?;
        let be = s.backends.clone();
        let mut be = be.borrow_mut();
        let r = if check { be.render.render_for_checks(song, first, last, &f, mp3)? } else { be.render.render(song, first, last, &f, mp3, stems)? };
        if stems {
            keep_key_check(s, be.render.key_check(), first, last, &f.file_name().unwrap().to_string_lossy());
        }
        r
    };
    let mut lines = vec![
        format!(
            "rendered bars {first}-{last} ({} s) in {} s -> {}{}",
            py::f(r.audio_s, 1),
            py::f(r.took_s, 1),
            f.display(),
            if mp3 { " and .mp3" } else { "" }
        ),
        format!(
            "before master: {} LUFS, peak {} dBFS | master: gain {} dB, limiter {} dB, bus clipper {} dB over on {}% of samples",
            py::f(r.premaster_lufs, 1),
            py::pf(r.premaster_peak, 1),
            py::pf(r.master_gain_db, 1),
            py::f(r.limiter_gr_db, 1),
            py::f(r.clip_over_db, 1),
            py::f(r.clipped_samples_pct, 1)
        ),
        format!("final: {} LUFS (target {}), true peak {} dBTP", py::f(r.lufs, 1), py::g(r.target_lufs), py::f(r.true_peak, 1)),
    ];
    let bars: Vec<(i64, f64)> = r.bars.iter().copied().filter(|b| b.0 <= last).collect();
    lines.extend(level_rows(&bars, "rms dB bars", if last - first < 24 { 8 } else { 16 }));
    if r.clipped_samples_pct > 2.0 || r.premaster_peak > 0.0 {
        lines.push(st("the mix arrives hot; measure says which tracks and what to change"));
    }
    if stems {
        let d = f.parent().unwrap().join(format!("{}_stems", f.file_stem().unwrap().to_string_lossy()));
        lines.push(format!("stems -> {}", d.display()));
        // the key problems of the stems: the same lines measure lists
        if let Some(k) = crate::render_check::KeyCheck::load(&s.layout().outputs.join(crate::render_check::KEY_CHECK_FILE)).filter(|k| k.checked && !k.problems.is_empty()) {
            lines.push(format!("key problems ({}):", k.problems.len()));
            lines.extend(k.problems.iter().map(|p| format!("  - {}", p.line)));
        }
    }
    if !song.plugins.is_empty() {
        lines.extend(s.plugins.borrow_mut().render_notes());
    }
    Ok(lines)
}

fn c_measure(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need()?;
    let (first, last) = parse_range(a, song)?;
    s.renderer()?;
    let be = s.backends.clone();
    let mut be = be.borrow_mut();
    let lines = be.render.measure(song, first, last)?;
    keep_key_check(s, be.render.key_check(), first, last, "");
    Ok(lines)
}

/// Save the key check a `measure` or a render with stems just made, for `done` and `levels`.
/// A renderer with no key check leaves a note that nothing was checked.
fn keep_key_check(s: &Session, check: Option<crate::render_check::KeyCheck>, first: i64, last: i64, mix: &str) {
    let mut k = check.unwrap_or_default();
    k.time = crate::changes::now();
    k.mix = mix.to_string();
    (k.first, k.last) = (first, last);
    let lay = s.layout();
    let _ = k.save(&lay.outputs.join(crate::render_check::KEY_CHECK_FILE));
    if lay.project {
        crate::song_cache::mark(&lay.outputs, &s.path);
    }
}

fn c_show(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let song = s.need()?;
    if a.first().map(|x| x == "tracks").unwrap_or(false) {
        let v: Vec<String> = song.tracks.iter().map(|t| track_line(song, t)).collect();
        return Ok(if v.is_empty() { vec![st("no tracks yet")] } else { v });
    }
    if a.first().map(|x| x == "samples").unwrap_or(false) {
        return c_sample(s, &[]);
    }
    let by_section = a.first().map(|x| x == "sections").unwrap_or(false);
    let x = split_args(if by_section { &a[1..] } else { a }, &["sound"], None)?;
    let (first, last) = if by_section { (1, song.info.bars) } else { parse_range(&x.pos, song)? };
    let plain: Vec<&Track> = song.tracks.iter().filter(|t| t.kind == "track").collect();
    let width = (last - first + 1) as usize;
    let mut active: IndexMap<String, Vec<i64>> = plain.iter().map(|t| (t.name.clone(), vec![0; width])).collect();
    for c in &song.clips {
        let Some(row) = active.get_mut(&c.track) else { continue };
        let (_, t1) = song.clip_span(c);
        let b0 = c.bars[0];
        let b1 = if song.steady() { (t1 / song.bar_s() - 1e-9).floor() as i64 + 1 } else { (song.timing().time_bar(t1) - 1e-9).floor() as i64 };
        for b in b0.max(first)..=b1.min(last) {
            let i = (b - first) as usize;
            if b == b0 {
                row[i] = (if row[i] >= 2 { row[i] } else { 1 }) + 1;
            } else if row[i] == 0 {
                row[i] = 1;
            }
        }
    }
    let sound: Option<IndexMap<String, Vec<bool>>> = if x.fl.contains("sound") || by_section {
        s.renderer()?;
        let be = s.backends.clone();
        let mut be = be.borrow_mut();
        Some(be.render.sounding(song, first, last, -60.0)?)
    } else {
        None
    };
    let on = |name: &str, i: usize| -> bool { sound.as_ref().and_then(|m| m.get(name)).and_then(|v| v.get(i)).copied().unwrap_or(false) };
    let mut order: Vec<(&Track, usize)> = vec![];
    fn walk<'a>(song: &'a Song, parent: &str, depth: usize, order: &mut Vec<(&'a Track, usize)>) {
        for t in &song.tracks {
            if t.group == parent && t.kind != "return" {
                order.push((t, depth));
                if t.kind == "group" {
                    walk(song, &t.name, depth + 1, order);
                }
            }
        }
    }
    walk(song, "", 0, &mut order);
    order.extend(song.tracks.iter().filter(|t| t.kind == "return").map(|t| (t, 0)));
    let w = order.iter().map(|(t, d)| 2 * d + t.name.chars().count()).chain(std::iter::once(8)).max().unwrap() + 2;
    if by_section {
        let all = [Section { key: String::new(), name: st("all"), bars: [1, song.info.bars] }];
        let secs: &[Section] = if song.info.sections.is_empty() { &all } else { &song.info.sections };
        let head: String = secs.iter().map(|x| py::rjust(&py::slice(&x.name, 0, 9), 10)).collect();
        let mut lines = vec![
            format!("{}{head}", py::ljust("section", w)),
            format!("{}{}", py::ljust("bars", w), secs.iter().map(|x| py::rjust(&format!("{}-{}", x.bars[0], x.bars[1]), 10)).collect::<String>()),
        ];
        for (t, d) in &order {
            let label = format!(
                "{}{}{}",
                "  ".repeat(*d),
                t.name,
                if t.kind == "group" { " (group)" } else if t.kind == "return" { " (return)" } else { "" }
            );
            if t.kind != "track" {
                lines.push(label);
                continue;
            }
            let mut cells = String::new();
            for x in secs {
                let n = (x.bars[0]..=x.bars[1]).filter(|b| on(&t.name, (b - first) as usize)).count();
                cells += &py::rjust(&if n > 0 { format!("{n}/{}", x.bars[1] - x.bars[0] + 1) } else { st(".") }, 10);
            }
            lines.push(format!("{}{cells}", py::ljust(&format!("{label}{}", if t.mute { " M" } else { "" }), w)));
        }
        let mut lay = String::new();
        for x in secs {
            let mut counts: Vec<usize> = (x.bars[0]..=x.bars[1]).map(|b| plain.iter().filter(|t| on(&t.name, (b - first) as usize)).count()).collect();
            counts.sort();
            lay += &py::rjust(&format!("{}-{}", counts[0], counts[counts.len() - 1]), 10);
        }
        lines.push(format!("{}{lay}", py::ljust("layers", w)));
        return Ok(lines);
    }
    let mut ruler = String::new();
    for b in first..=last {
        if (b - first) % 4 != 0 {
            ruler += &(b % 10).to_string();
        } else {
            ruler.push('|');
        }
    }
    let mut lines = vec![format!("{}{ruler}   ('|' = bars {first}, {}, ...)", py::ljust(&format!("bar {first}"), w), first + 4)];
    let mut sec_row: Vec<char> = vec![' '; width];
    for sec in &song.info.sections {
        let (lo, hi) = (sec.bars[0].max(first), sec.bars[1].min(last));
        if lo > hi {
            continue;
        }
        let n = (hi - lo + 1) as usize;
        let label: Vec<char> = format!("{}{}", sec.name, " ".repeat(n)).chars().take(n).collect();
        let o = (lo - first) as usize;
        for (i, ch) in label.iter().enumerate() {
            sec_row[o + i] = *ch;
        }
        sec_row[o] = '[';
        if n > 1 {
            for (i, ch) in sec.name.chars().take(n - 1).enumerate() {
                sec_row[o + 1 + i] = ch;
            }
        }
    }
    if !song.info.sections.is_empty() {
        lines.push(format!("{}{}", py::ljust("sections", w), sec_row.iter().collect::<String>()));
    }
    let mut layers = vec![0usize; width];
    for (t, d) in &order {
        let label = format!("{}{}", "  ".repeat(*d), t.name);
        if t.kind != "track" {
            lines.push(format!("{label}{}", if t.kind == "group" { " (group)" } else { " (return)" }));
            continue;
        }
        let row = &active[&t.name];
        let mut cells = String::new();
        for (i, v) in row.iter().enumerate() {
            if sound.is_some() {
                let o = on(&t.name, i);
                cells.push(if o { '#' } else { '.' });
                layers[i] += if o && !t.mute { 1 } else { 0 };
            } else {
                cells += &match *v {
                    0 => st("."),
                    1 => st("="),
                    v if v - 1 < 10 => (v - 1).to_string(),
                    _ => st("+"),
                };
                layers[i] += if *v != 0 && !t.mute { 1 } else { 0 };
            }
        }
        lines.push(format!("{}{cells}", py::ljust(&format!("{label}{}", if t.mute { " M" } else { "" }), w)));
    }
    lines.push(format!("{}{}", py::ljust("layers", w), layers.iter().map(|n| if *n < 10 { n.to_string() } else { st("+") }).collect::<String>()));
    lines.push(format!(
        "({}; M = muted)",
        if sound.is_some() { "from render" } else { "from clips; add sound to check what is audible" }
    ));
    Ok(lines)
}

// ---------------------------------------------------------------- undo and redo
fn state_line(s: &Session) -> String {
    match &s.song {
        None => s_("the song file did not exist then; removed it"),
        Some(x) => format!("{} tracks, {} samples, {} clips, {} bars", x.tracks.len(), x.samples.len(), x.clips.len(), x.info.bars),
    }
}

fn io<T>(r: std::io::Result<T>) -> CR<T> {
    r.map_err(|e| CmdError::Bad(e.to_string()))
}

fn c_undo(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let n = match a.first() {
        Some(x) => num(x, "undo count", &[], Some(1.0), Some(HISTORY_KEEP as f64))? as usize,
        None => 1,
    };
    let hist = s.history();
    if hist.is_empty() {
        return bad("nothing to undo");
    }
    if n > hist.len() {
        return bad(format!("only {} change{} can be undone", hist.len(), pl(hist.len())));
    }
    let take = &hist[hist.len() - n..];
    for f in take.iter().rev() {
        if let Some(t) = io(version_text(f))? {
            Song::loads(&t, Some(&s.path))?;
        }
    }
    for f in take.iter().rev() {
        let cur = s.text().map(|t| t.to_string());
        s.numbered(&s.redo_dir(), cur.as_deref(), HISTORY_KEEP)?;
        // the change keeps its name while it waits in the redo list
        if let Some(r) = s.redo_list().last() {
            move_label(f, r);
        }
        // a pick's step: the offer opens again, and redo picks it again
        let side = pick_side(f);
        if side.exists() {
            swap_options(s, &side, &s.redo_dir())?;
        }
        s.restore(io(version_text(f))?)?;
        io(steps::remove_step(f))?;
    }
    Ok(vec![format!(
        "undid {n} change{}: {} ({} more can be undone, {} can be redone)",
        pl(n),
        state_line(s),
        hist.len() - n,
        s.redo_list().len()
    )])
}

/// Undo or redo across a pick: keep the options file as it is now with the step just made in
/// `to` (the redo list for undo, the history for redo), then make it the one kept in `side`.
fn swap_options(s: &Session, side: &Path, to: &Path) -> CR<()> {
    let now = std::fs::read_to_string(s.options_path()).unwrap_or_default();
    if let Some(step) = dotted(to).last() {
        io(keep_options(to, step, &now))?;
    }
    let was = io(std::fs::read_to_string(side))?;
    let p = s.options_path();
    let tmp = p.with_file_name(format!("{}.tmp", p.file_name().unwrap().to_string_lossy()));
    io(std::fs::write(&tmp, was))?;
    io(std::fs::rename(&tmp, &p))?;
    io(std::fs::remove_file(side))
}

fn c_redo(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let n = match a.first() {
        Some(x) => num(x, "redo count", &[], Some(1.0), Some(HISTORY_KEEP as f64))? as usize,
        None => 1,
    };
    let red = s.redo_list();
    if red.is_empty() {
        return bad("nothing to redo (redo works after undo, until the next new change)");
    }
    if n > red.len() {
        return bad(format!("only {} change{} can be redone", red.len(), pl(red.len())));
    }
    for f in red[red.len() - n..].iter().rev() {
        let cur = s.text().map(|t| t.to_string());
        s.snapshot(cur.as_deref())?;
        if let Some(h) = s.history().last() {
            move_label(f, h);
        }
        let side = pick_side(f);
        if side.exists() {
            swap_options(s, &side, &s.history_dir())?;
        }
        s.restore(io(version_text(f))?)?;
        io(steps::remove_step(f))?;
    }
    Ok(vec![format!("redid {n} change{}: {} ({} more can be redone)", pl(n), state_line(s), s.redo_list().len())])
}

// ---------------------------------------------------------------- the agent's turn
fn c_changes(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if let Some(x) = a.first() {
        return bad(format!("unexpected '{x}'"));
    }
    let log = s.changes_log();
    let rows = log.since_mark(&s.who, "changes", None);
    log.mark(&s.who, "changes");
    if rows.is_empty() {
        return Ok(vec![s_("no changes by others since your last changes")]);
    }
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    let w = rows.iter().map(|r| r.command.chars().count()).max().unwrap().min(40);
    let ww = rows.iter().map(|r| r.who.chars().count()).max().unwrap();
    let mut out = vec![];
    for r in &rows {
        let t = if py::slice(&r.time, 0, 10) == today { py::slice(&r.time, 11, 16) } else { py::slice(&r.time, 5, 16) };
        let texts = r.changed.iter().map(|c| c.text.as_str()).collect::<Vec<_>>().join("; ");
        out.push(format!("{t} {}  {}  {texts}", py::ljust(&r.who, ww), py::ljust(&r.command, w)));
    }
    Ok(out)
}

fn note_where(n: &crate::sidefiles::Note) -> String {
    let mut bits = vec![];
    if let Some(b) = &n.bars {
        if !b.is_empty() {
            let b1 = b.get(1).cloned().unwrap_or(PyVal::None);
            bits.push(if b[0] == b1 { format!("bar {}", b[0].str()) } else { format!("bars {}-{}", b[0].str(), b1.str()) });
        }
    }
    if let Some(t) = &n.tracks {
        if !t.is_empty() {
            bits.push(t.iter().map(|x| x.str()).collect::<Vec<_>>().join(", "));
        }
    }
    if bits.is_empty() {
        String::new()
    } else {
        format!(" ({})", bits.join("; "))
    }
}

fn c_notes(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let mut nf = NotesFile::open(&s.notes_path())?;
    if a.first().map(|x| x == "all").unwrap_or(false) {
        if nf.notes.is_empty() {
            return Ok(vec![s_("no notes yet")]);
        }
        let mut notes = nf.notes.clone();
        notes.sort_by(|x, y| y.id.cmp(&x.id));
        let mut out = vec![];
        for n in &notes {
            out.push(format!(
                "[{}]{} {}  (written {}, {}",
                n.id,
                note_where(n),
                n.text,
                n.written,
                if n.read.is_empty() { s_("not read)") } else { format!("read {})", n.read) }
            ));
            if !n.answer.is_empty() {
                out.push(format!("    answer: {}", n.answer));
            }
        }
        return Ok(out);
    }
    if let Some(x) = a.first() {
        return bad(format!("unexpected '{x}'; notes or notes all"));
    }
    let new = nf.unread();
    if new.is_empty() {
        return Ok(vec![s_("no new notes")]);
    }
    let t = crate::sidefiles::now();
    for &i in &new {
        nf.notes[i].read = t.clone();
    }
    nf.save()?;
    let mut out = vec![format!("{} new note{}:", new.len(), pl(new.len()))];
    out.extend(new.iter().map(|&i| format!("  [{}]{} {}", nf.notes[i].id, note_where(&nf.notes[i]), nf.notes[i].text)));
    Ok(out)
}

fn c_note(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if a.is_empty() || !["answer", "add", "edit", "remove"].contains(&a[0].as_str()) {
        return bad("note answer <id> \"<text>\" (or add, edit, remove)");
    }
    let mut nf = NotesFile::open(&s.notes_path())?;
    let sub = a[0].as_str();
    if sub == "add" {
        let x = split_args(&a[1..], &[], Some(&["bars", "tracks"]))?;
        if x.pos.len() != 1 {
            return bad("note add \"<text>\": put the note in quotes");
        }
        let mut bars = None;
        let mut tracks = None;
        if let Some(b) = x.kv.get("bars") {
            let (f, l) = parse_range(&[b.clone()], s.need()?)?;
            bars = Some(vec![PyVal::Int(f), PyVal::Int(l)]);
        }
        if let Some(t) = x.kv.get("tracks") {
            let list: Vec<String> = rx!(r"[,\s]+").split(t).filter(|x| !x.is_empty()).map(|x| x.to_string()).collect();
            for tr in &list {
                s.need()?.track(tr)?;
            }
            tracks = Some(list.into_iter().map(PyVal::Str).collect());
        }
        let i = nf.add(&x.pos[0], bars, tracks)?;
        nf.save()?;
        let n = &nf.notes[i];
        return Ok(vec![format!("note [{}]{}: {}", n.id, note_where(n), n.text)]);
    }
    if a.len() < 2 {
        return bad(format!("note {sub} <id>"));
    }
    let nid = num(&a[1], "note id", &[], Some(1.0), None)? as i64;
    nf.get(nid)?;
    let i = nf.notes.iter().position(|n| n.id == nid).unwrap();
    if sub == "answer" {
        let text = py::strip(&a[2..].join(" ")).to_string();
        if text.is_empty() {
            return bad("note answer <id> \"<text>\"");
        }
        nf.notes[i].answer = text.clone();
        if nf.notes[i].read.is_empty() {
            nf.notes[i].read = crate::sidefiles::now();
        }
        nf.save()?;
        return Ok(vec![format!("answered note [{}]: {text}", nf.notes[i].id)]);
    }
    if !nf.notes[i].read.is_empty() {
        return bad(format!("note {nid} was read at {}; write a new note to add to it", nf.notes[i].read));
    }
    if sub == "edit" {
        let text = py::strip(&a[2..].join(" ")).to_string();
        if text.is_empty() {
            return bad("note edit <id> \"<text>\"");
        }
        nf.notes[i].text = text;
        nf.save()?;
        let n = &nf.notes[i];
        return Ok(vec![format!("note [{}]{}: {}", n.id, note_where(n), n.text)]);
    }
    nf.notes.remove(i);
    nf.save()?;
    Ok(vec![format!("removed note [{nid}]")])
}

const OFFER_BANNED: [&str; 4] = ["new", "pick", "undo", "redo"];

fn c_offer(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if a.is_empty() {
        let of = OptionsFile::open(&s.options_path())?;
        let rows: Vec<String> = of
            .offers
            .iter()
            .filter(|o| o.state == "open")
            .map(|o| format!("{} \"{}\" ({}): {} options, open since {}", o.name, o.title, o.place(), o.options.len(), o.offered))
            .collect();
        return Ok(if rows.is_empty() { vec![s_("no open offers")] } else { rows });
    }
    if a[0] == "end" {
        return offer_end(s);
    }
    if a[0] == "remove" {
        if a.len() != 2 {
            return bad("offer remove <name>");
        }
        let mut of = OptionsFile::open(&s.options_path())?;
        let o = of.remove(&a[1])?;
        of.save()?;
        return Ok(vec![format!("removed offer {} ({})", o.name, o.place())]);
    }
    let song = s.need()?;
    if let Some(o) = &s.offer {
        return bad(format!("offer {} is still being written; close it with offer end first", o.name));
    }
    if a.len() != 3 {
        return bad("offer <name> \"<title>\" <bars or section>");
    }
    let (name, title, where_) = (&a[0], &a[1], &a[2]);
    if !name_ok(name) {
        return bad(format!("offer name '{name}': use letters, digits, '_' and '-' only"));
    }
    let (first, last) = parse_range(&[where_.clone()], song)?;
    let is_section = song.info.sections.iter().any(|x| &x.name == where_);
    let o = Offer {
        name: name.clone(),
        title: title.clone(),
        where_: if is_section { where_.clone() } else { String::new() },
        bars: vec![PyVal::Int(first), PyVal::Int(last)],
        by: s.who.clone(),
        offered: String::new(),
        options: vec![],
        state: s_("open"),
        picked: 0,
        pick_time: String::new(),
        read: String::new(),
    };
    let line = format!("offer {name} \"{title}\" at {}: add options (option <n> \"<label>\" <command>), then offer end", o.place());
    s.offer = Some(o);
    s.offer_current.clear();
    s.offer_lines.clear();
    Ok(vec![line])
}

fn c_option(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if s.offer.is_none() {
        return bad("start the offer first: offer <name> \"<title>\" <bars or section>");
    }
    if a.len() < 2 {
        return bad("option <n> \"<label>\" <command>");
    }
    let n = num(&a[0], "option number", &[], Some(1.0), Some(6.0))? as i64;
    let mut rest: Vec<String> = a[1..].to_vec();
    let batch_line = s.batch_line;
    let o = s.offer.as_mut().unwrap();
    let have_i = match o.options.iter().position(|x| x.n == n) {
        None => {
            if rest.len() < 2 {
                return bad(format!("option {n} needs a label and a command: option {n} \"<label>\" <command>"));
            }
            o.options.push(OptionDef { n, label: rest[0].clone(), commands: vec![] });
            rest.remove(0);
            o.options.len() - 1
        }
        Some(i) => {
            if rest[0] == o.options[i].label {
                rest.remove(0);
            }
            i
        }
    };
    if rest.is_empty() {
        return bad(format!("option {n}: no command after the label"));
    }
    let label = o.options[have_i].label.clone();
    if rest == ["current"] {
        if !o.options[have_i].commands.is_empty() {
            return bad(format!("option {n} has commands; current means the song as it is, with no commands"));
        }
        s.offer_current.insert(n);
        return Ok(vec![format!("option {n} \"{label}\": the song as it is")]);
    }
    if s.offer_current.contains(&n) {
        return bad(format!("option {n} is current (the song as it is); it takes no commands"));
    }
    let Some(cmd) = lookup(&rest[0]) else {
        return bad(format!("option {n}: unknown command '{}' (help lists the commands)", rest[0]));
    };
    if !cmd.mutates || OFFER_BANNED.contains(&cmd.name) {
        return bad(format!("option {n}: {} can't be part of an option; options hold commands that change the song", cmd.name));
    }
    let o = s.offer.as_mut().unwrap();
    o.options[have_i].commands.push(join_tokens(&rest));
    let k = o.options[have_i].commands.len();
    s.offer_lines.insert((n, k), batch_line);
    Ok(vec![format!("option {n} \"{label}\": {k} command{}", pl(k))])
}

fn offer_end(s: &mut Session) -> CR<Vec<String>> {
    let Some(mut o) = s.offer.take() else {
        return bad("no offer is being written; start one with offer <name> \"<title>\" <bars or section>");
    };
    let mut nums: Vec<i64> = o.options.iter().map(|x| x.n).collect();
    nums.sort();
    if !(2..=6).contains(&nums.len()) {
        return bad(format!("an offer has 2 to 6 options; offer {} has {}; offer {} was not saved", o.name, nums.len(), o.name));
    }
    if nums != (1..=nums.len() as i64).collect::<Vec<_>>() {
        return bad(format!(
            "number the options 1 to {} (offer {} has {}); not saved",
            nums.len(),
            o.name,
            nums.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")
        ));
    }
    o.options.sort_by_key(|x| x.n);
    s.need()?;
    for opt in &o.options {
        if !s.rendered.get() && s.song.is_some() {
            s.renderer()?; // commands.Session.scratch makes the first renderer
        }
        let mut sc = s.scratch();
        for (k, line) in opt.commands.iter().enumerate() {
            let r = match tokenize(line) {
                Ok(t) => sc.run_inner(&t),
                Err(CmdError::Bad(e)) | Err(CmdError::Internal(e)) => Err(e),
            };
            if let Err(e) = r {
                let ln = s.offer_lines.get(&(opt.n, k + 1)).copied().flatten();
                let where_ = ln.map(|l| format!(", line {l}")).unwrap_or_default();
                return bad(format!(
                    "option {} \"{}\"{where_} ({line}): {}; offer {} was not saved",
                    opt.n,
                    opt.label,
                    py::splitlines(&e).first().copied().unwrap_or(""),
                    o.name
                ));
            }
        }
    }
    o.offered = crate::sidefiles::now();
    let mut of = OptionsFile::open(&s.options_path())?;
    let labels = o.options.iter().map(|x| format!("{} {}", x.n, x.label)).collect::<Vec<_>>().join(", ");
    let line = format!(
        "offered {} \"{}\" at {}: {} options ({labels}); each option checked on a copy of the song; the editor plays them for a pick",
        o.name,
        o.title,
        o.place(),
        o.options.len()
    );
    of.put(o)?;
    of.save()?;
    Ok(vec![line])
}

fn c_pick(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if a.len() != 2 {
        return bad("pick <offer> <n|none>");
    }
    let before = std::fs::read_to_string(s.options_path()).unwrap_or_default();
    let mut of = OptionsFile::open(&s.options_path())?;
    let Some(oi) = of.open_offer(&a[0]) else {
        let have: Vec<&str> = of.offers.iter().filter(|x| x.state == "open").map(|x| x.name.as_str()).collect();
        return bad(format!("no open offer '{}'; open offers: {}", a[0], if have.is_empty() { s_("none") } else { have.join(", ") }));
    };
    let (msg, line);
    if a[1] == "none" {
        let o = &mut of.offers[oi];
        o.state = s_("none");
        o.picked = 0;
        o.pick_time = crate::sidefiles::now();
        msg = format!("Picked none of the options for {}", o.name);
        line = format!("{} ({}): none of the options", o.name, o.place());
    } else {
        let n = num(&a[1], "option", &[], Some(1.0), Some(6.0))? as i64;
        let opt = of.offers[oi].option(n)?.clone();
        s.need()?;
        for l in &opt.commands {
            let toks = tokenize(l)?;
            let Some(cmd) = toks.first().and_then(|t| lookup(t)) else {
                return Err(CmdError::Internal("AttributeError: 'NoneType' object has no attribute 'fn' (at commands.py:2364)".into()));
            };
            match (cmd.f)(s, &toks[1..]) {
                Ok(_) => {}
                Err(CmdError::Bad(e)) => {
                    return bad(format!("option {n} no longer works on the song ({l}): {}", py::splitlines(&e).first().copied().unwrap_or("")));
                }
                Err(e) => return Err(e),
            }
        }
        let o = &mut of.offers[oi];
        o.state = s_("picked");
        o.picked = n;
        o.pick_time = crate::sidefiles::now();
        msg = format!("Picked option {n} \"{}\" for {}", opt.label, o.name);
        line = format!(
            "{} ({}): picked {n} \"{}\"{}",
            o.name,
            o.place(),
            opt.label,
            if opt.commands.is_empty() {
                s_(", the song as it is")
            } else {
                format!(", ran {} command{}", opt.commands.len(), pl(opt.commands.len()))
            }
        );
    }
    s.post.push(Post::Pick { of, msg, before });
    Ok(vec![line])
}

/// What the sound options panel plays for one option (docs/editor.md part 6, "Play").
pub struct OptionSong {
    /// The song with the option's commands run on a copy (the song file stays as it is).
    pub song: Song,
    /// The offer's bars, first and last: its section's bars as the song has them now, else the
    /// bars it was offered at.
    pub first: i64,
    pub last: i64,
}

impl Session {
    /// The song as option `n` of the open offer `offer` makes it, run on a dry copy of the song
    /// as it is now. Err when there is no such offer or option, or when a command of the option
    /// no longer works on the song.
    pub fn option_song(&mut self, offer: &str, n: i64) -> Result<OptionSong, String> {
        let msg = |e: CmdError| match e {
            CmdError::Bad(m) | CmdError::Internal(m) => m,
        };
        self.refresh().map_err(msg)?;
        let of = OptionsFile::open(&self.options_path())?;
        let Some(oi) = of.open_offer(offer) else {
            return Err(format!("no open offer '{offer}'"));
        };
        let o = &of.offers[oi];
        let opt = o.option(n)?.clone();
        let song = self.need().map_err(msg)?;
        let bar = |i: usize| match o.bars.get(i) {
            Some(PyVal::Int(b)) => *b,
            Some(PyVal::Float(b)) => *b as i64,
            _ => 1,
        };
        let (mut first, mut last) = (bar(0), bar(1));
        if let Some(sec) = song.info.sections.iter().find(|x| !o.where_.is_empty() && x.name == o.where_) {
            first = sec.bars[0];
            last = sec.bars[1];
        }
        if !opt.commands.is_empty() && !self.rendered.get() {
            self.renderer().map_err(msg)?;
        }
        let mut sc = self.scratch();
        for line in &opt.commands {
            let toks = tokenize(line).map_err(msg)?;
            sc.run_inner(&toks).map_err(|e| format!("option {n} no longer works on the song ({line}): {}", py::splitlines(&e).first().copied().unwrap_or("")))?;
        }
        let song = sc.song.take().ok_or_else(|| "the option leaves no song".to_string())?;
        Ok(OptionSong { song, first, last })
    }
}

fn c_picks(s: &mut Session, _a: &[String]) -> CR<Vec<String>> {
    let mut of = OptionsFile::open(&s.options_path())?;
    let new = of.unread_picks();
    let mut out = vec![];
    let t = crate::sidefiles::now();
    for &i in &new {
        let o = &of.offers[i];
        if o.state == "picked" {
            out.push(format!("{} ({}): picked {} \"{}\"", o.name, o.place(), o.picked, o.option(o.picked)?.label));
        } else {
            out.push(format!("{} ({}): none", o.name, o.place()));
        }
        of.offers[i].read = t.clone();
    }
    if !new.is_empty() {
        of.save()?;
    } else {
        out.push(s_("no new picks"));
    }
    let still: Vec<String> = of.offers.iter().filter(|o| o.state == "open").map(|o| format!("{} ({})", o.name, o.place())).collect();
    if !still.is_empty() {
        out.push(format!("still open: {}", still.join(", ")));
    }
    Ok(out)
}

fn c_done(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    let summary = py::strip(&a.join(" ")).to_string();
    if summary.is_empty() {
        return bad("done needs a summary in quotes: done \"<what changed and why>\"");
    }
    let renders = [s.layout().renders.clone(), s.layout().outputs.join(crate::layout::MEASURED_RENDERS)];
    // only an agent's turn is checked
    let mut must: Vec<String> = vec![];
    let mut once: Vec<String> = vec![];
    let mut notes: Vec<String> = vec![];
    let mut shown = std::collections::BTreeSet::new();
    let mut unchanged = false;
    if s.who != USER && !s.dry {
        if let Ok(song) = s.need() {
            use crate::quality;
            use crate::render_check::{self, WholeRender};
            use engine::song_sound::Tier;
            let scope = render_check::turn_scope(&s.changes_log(), &s.who);
            shown = scope.shown.clone();
            unchanged = scope.unchanged_since_stop;
            let key = render_check::KeyCheck::load(&s.layout().outputs.join(render_check::KEY_CHECK_FILE));
            once = render_check::turn_lines(song, &s.name, &renders, &scope, key.as_ref());
            // a turn that built the song answers for all of it
            if render_check::built_most(song, &scope) {
                once.retain(|l| l != render_check::NO_RENDER);
                let checks = quality::Checks::for_song(song, &s.env.genres(), Some(&own_genres(s)));
                let brief = quality::Brief::load(&s.layout().logs);
                let mut found = match render_check::whole_render(song, &s.name, &renders, &scope) {
                    WholeRender::Fresh(mix, stems, bars) => {
                        let plain: std::collections::HashSet<String> = song.tracks.iter().filter(|t| t.kind == "track").map(|t| t.name.clone()).collect();
                        match engine::song_sound::listen(&mix, Some(&stems), Some(&bars), &render_check::stated_jobs(song), &plain) {
                            Ok(mut heard) => {
                                heard.whole = true;
                                quality::song_findings(song, &checks, &heard, brief.as_ref())
                            }
                            Err(e) => {
                                once.push(format!("the last render can't be read ({e}): send levels all, then done"));
                                vec![]
                            }
                        }
                    }
                    // the agent rendered this song before, so it can again: nothing gets by
                    // on a change made after the render
                    WholeRender::Stale => {
                        must.push(render_check::NO_WHOLE_RENDER.to_string());
                        quality::unheard_findings(song, &checks)
                    }
                    WholeRender::Never => {
                        once.push(render_check::NO_WHOLE_RENDER.to_string());
                        quality::unheard_findings(song, &checks)
                    }
                };
                if let Some(b) = &brief {
                    let (lines, line) = quality::asked(song, b, &summary);
                    found.extend(lines);
                    notes.push(line);
                }
                // "no drums: the user asked for strings alone" in the summary tells the user
                let said = summary.to_lowercase();
                found.retain(|f| !(["no drums", "no bass"].contains(&f.kind) && said.contains(f.kind)));
                engine::song_sound::sort(&mut found);
                for f in found {
                    match f.tier {
                        Tier::Must => must.push(f.line),
                        Tier::Once => once.push(f.line),
                        Tier::Note => notes.insert(notes.len().saturating_sub(brief.is_some() as usize), f.line),
                    }
                }
            }
        }
    }
    // each kind of line stops done once: what a later render brings up is not waved through by
    // an earlier stop for something else
    let kind = crate::render_check::line_kind;
    if !must.is_empty() || once.iter().any(|l| !shown.contains(&kind(l))) {
        // the lines the turn has not seen go first, and only the lines the list shows count as seen
        once.sort_by_key(|l| shown.contains(&kind(l)));
        let room = crate::quality::SHOWN.saturating_sub(must.len());
        let before = shown.len();
        shown.extend(once.iter().take(room).map(|l| kind(l)));
        if shown.len() > before {
            s.changes_log().mark(&s.who, &crate::render_check::stopped_mark(&shown));
        }
        return bad(crate::quality::refusal(&must, &once));
    }
    // the lines stopped done once already: a done with nothing changed since doesn't get past them
    let to_fix: Vec<String> = once.iter().filter(|l| !crate::quality::KEEP_IF_MEANT.iter().any(|k| l.starts_with(k))).cloned().collect();
    if unchanged && !to_fix.is_empty() {
        return bad(crate::quality::unchanged_refusal(&to_fix));
    }
    s.changes_log().mark(&s.who, "done");
    let (_, what) = crate::git::commit(&s.song_files(), &summary);
    let mut out = vec![format!("turn done: {what}")];
    out.extend(s.need().ok().and_then(super::repeats::done_line));
    out.extend(s.need().ok().and_then(|song| crate::render_check::done_line(song, &s.name, &renders)));
    out.extend(once.iter().map(|l| format!("still unresolved: {l}")));
    if !notes.is_empty() {
        out.push("done went through with these left; they don't stop it, and a better song has them dealt with:".to_string());
        out.extend(notes.iter().map(|l| format!("- {l}")));
    }
    Ok(out)
}

fn c_help(s: &mut Session, a: &[String]) -> CR<Vec<String>> {
    if let Some(lines) = super::words::help(&s.env, a) {
        return Ok(lines);
    }
    help_lines(a).map_err(CmdError::Bad)
}

pub(crate) fn help_lines(a: &[String]) -> Result<Vec<String>, String> {
    if let Some(w) = a.first() {
        let Some(c) = lookup(w) else { return Err(format!("no command '{w}'")) };
        let whole = || {
            let mut out = vec![format!("{}: {}", c.name, c.about)];
            out.extend(c.usage.iter().map(|u| format!("  {u}")));
            out.push(s_("examples:"));
            out.extend(c.examples.iter().map(|e| format!("  {e}")));
            out
        };
        let size = c.about.len() + c.usage.iter().chain(c.examples).map(|t| t.len()).sum::<usize>();
        let word = a.get(1).map(|w| py::lower(w.trim_end_matches('=')));
        return match word.as_deref() {
            Some("all") => Ok(whole()),
            Some(word) => help_about(c, word),
            None if size <= HELP_WHOLE => Ok(whole()),
            None => {
                // the short form: what the command is for, every usage line, three examples
                let mut out = vec![format!("{}: {}", c.name, help_sentences(c.about).first().copied().unwrap_or(c.about))];
                out.extend(c.usage.iter().map(|u| format!("  {u}")));
                out.push(s_("examples:"));
                out.extend(c.examples.iter().take(3).map(|e| format!("  {e}")));
                let forms = help_forms(c);
                out.push(format!(
                    "This is the short form. help {0} <word> gives the notes and examples for one form or option{1} (help {0} {2}); help {0} all gives everything.",
                    c.name,
                    if forms.is_empty() { String::new() } else { format!(": {}, or an option's name", forms.join(", ")) },
                    forms.first().copied().unwrap_or("<option>")
                ));
                Ok(out)
            }
        };
    }
    let mut lines = vec![s_("One command a line; # starts a comment. The commands:")];
    lines.extend(COMMANDS.iter().map(|c| format!("  {}", c.usage[0])));
    lines.push(s_("help <command> shows options and examples (help <command> <word> for one form or option, help <command> all for everything); guide lists the guide's topics"));
    Ok(lines)
}

/// The longest help (usage, examples and description together) `help <command>` shows whole.
const HELP_WHOLE: usize = 1800;

/// The sentences of a command's description.
fn help_sentences(about: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut rest = about;
    while let Some(i) = rest.find(". ") {
        out.push(&rest[..i + 1]);
        rest = &rest[i + 2..];
    }
    if !rest.trim().is_empty() {
        out.push(rest);
    }
    out
}

/// The words of `text`: runs of letters, digits and `_`, lower case.
fn help_has(text: &str, word: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w.eq_ignore_ascii_case(word))
}

/// The forms of a command: the plain second words of its usage lines (`clip set ...` -> set).
fn help_forms(c: &Cmd) -> Vec<&'static str> {
    let mut out: Vec<&str> = vec![];
    for u in c.usage {
        if let Some(w) = u.split(' ').nth(1).filter(|w| !w.is_empty() && w.chars().all(|ch| ch.is_ascii_lowercase() || ch == '_')) {
            if !out.contains(&w) {
                out.push(w);
            }
        }
    }
    out
}

/// `help <command> <word>`: the usage lines, the sentences of the description and the examples
/// that name the word.
fn help_about(c: &Cmd, word: &str) -> Result<Vec<String>, String> {
    let usage: Vec<&&str> = c.usage.iter().filter(|u| help_has(u, word)).collect();
    let said: Vec<&str> = help_sentences(c.about).into_iter().filter(|t| help_has(t, word)).collect();
    let examples: Vec<&&str> = c.examples.iter().filter(|e| help_has(e, word)).collect();
    if usage.is_empty() && said.is_empty() && examples.is_empty() {
        let forms = help_forms(c);
        return Err(format!(
            "help {0} says nothing about '{word}'{1}; help {0} all gives everything",
            c.name,
            if forms.is_empty() { String::new() } else { format!("; its forms: {}", forms.join(", ")) }
        ));
    }
    let mut out = vec![format!("{} {word}:", c.name)];
    out.extend(usage.iter().map(|u| format!("  {u}")));
    if !said.is_empty() {
        out.push(said.join(" "));
    }
    if !examples.is_empty() {
        out.push(s_("examples:"));
        out.extend(examples.iter().map(|e| format!("  {e}")));
    }
    Ok(out)
}

// ---------------------------------------------------------------- the table
macro_rules! cmd {
    ($name:expr, [$($u:expr),+ $(,)?], [$($e:expr),+ $(,)?], $about:expr, $m:expr, $w:expr, $f:expr) => {
        Cmd { name: $name, usage: &[$($u),+], examples: &[$($e),+], about: $about, mutates: $m, writes: $w, f: $f }
    };
}

pub static COMMANDS: &[Cmd] = &[
    cmd!("new", ["new [key=\"F minor\"] [bpm=140] [bars=8] [genre=riddim] [force]"], ["new key=\"D# minor\" bpm=140 bars=24", "new bars=64"],
        "Start a song file. Genre, bpm and key can wait: set them later with song. With a genre and no bpm, bpm is the genre's common tempo. force replaces an existing file (undo brings it back).", true, false, c_new),
    cmd!("song", ["song [bpm=] [key=\"F minor\"] [bars=] [genre=]"], ["song bars=86", "song bpm=140 key=\"F minor\""],
        "Show or change the song's tempo, key, length and genre. In a new project the tempo and key may not be set yet: set them when the song needs them. Set by hand, they are the user's choice: work to them.", true, false, c_song),
    cmd!("section", ["section <name> <bars> [key=\"E major\"] [<name> <bars> ...]", "section <name> key=<key>|none", "section remove <name>", "section [<name>]"],
        ["section intro 1-8 drop 9-24", "section end 57-64 key=\"E major\"", "section remove intro"],
        "Name parts of the arrangement. A section's key= is the key that note clips starting in it read their scale degrees against, unless the clip has its own key=. Section names that start with intro, build, drop, break, outro or impact are compared with the reference project of that kind by measure.", true, false, c_section),
    cmd!("tempo", ["tempo <bar> <bpm> [ramp]", "tempo <bar> off", "tempo move <bar> to <bar>", "tempo"],
        ["tempo 17 150", "tempo 25 170 ramp", "tempo 17 off", "tempo move 17 to 21"],
        "Change the tempo from the start of a bar on. Bar 1 plays at the song BPM (song bpm=). ramp moves the tempo smoothly to the new BPM from the start of the previous change's bar (bar 1 if there is none), so it reaches the new BPM at the bar given. off takes the change at that bar out; move puts it on another bar. Clips, notes and automation keep their bars and beats, so later bars play faster or slower. A sample with a stretch edit is stretched to the tempo where its clip starts. tempo alone lists the changes.", true, false, c_tempo),
    cmd!("signature", ["signature <bar> <n>/<d>", "signature <bar> off", "signature move <bar> to <bar>", "signature"],
        ["signature 9 7/8", "signature 1 3/4", "signature 9 off"],
        "Change the time signature from the start of a bar on (4/4 until the first change): n beats of 1/d notes a bar, n from 1 to 64, d 1, 2, 4, 8, 16 or 32. A beat in clips and automation stays a quarter note, so a 7/8 bar is 3.5 beats long. off takes the change at that bar out; move puts it on another bar. signature alone lists the changes.", true, false, c_signature),
    cmd!("marker", ["marker <bar> <name>", "marker <bar> off", "marker move <bar> to <bar>", "marker"],
        ["marker 9 \"Drop\"", "marker 9 off", "marker move 9 to 13"],
        "Name a bar of the song. off takes the marker out; move puts it on another bar. Markers only mark places; they change nothing in the sound. marker alone lists them.", true, false, c_marker),
    cmd!("time", ["time delete <bar> to <bar>", "time insert <bar> bars=<n>", "time split <bar> to <bar>", "time clear <bar> to <bar>", "time clips <bar> to <bar>"],
        ["time delete 9 to 13", "time insert 9 bars=4", "time split 9 to 13", "time clear 9 to 13"],
        "Edit whole bars of song time. A range runs from the start of the first bar to the start of the second (9 to 13 is bars 9-12). delete takes the bars out and pulls everything after them left: clips (cut at the edges), automation, tempo changes, time signatures, markers, sections and pattern placements; the bars after keep their tempo and signature. insert puts empty bars in before the bar and pushes everything from it right; the new bars take the tempo and signature before it and automation holds its value through them. A tempo ramp keeps its start and end BPM: insert inside it stretches it; delete inside it or across its start shrinks it; delete across its end makes it end at the cut, at the tempo after the cut; delete all of it takes it out. split cuts every clip at both edges; clear takes the clips in the range out (cut at the edges) and keeps the bars. clips lists the clips in the range, cut at the edges, as JSON, and changes nothing.", true, false, super::time::c_time),
    cmd!("export", ["export midi <file> [<bars>]", "export wav16|wav|wav32f|mp3|flac|ogg [<bars>] [folder=<dir>] [stems=none|outputs|tracks] [rate=<Hz>] [dither=off|tpdf] [kbps=<n>] [loop|loop=<seconds>]"], ["export midi riddim.mid", "export midi C:/music/drop.mid 9-24", "export flac", "export ogg 9-24 stems=outputs", "export wav16 rate=44100", "export mp3 kbps=192", "export wav 1-48 loop stems=outputs"],
        "Write the song's note clips and patterns as a Standard MIDI file (format 1, 480 ticks to a quarter note): a first track with the song's name, tempo changes, time signatures and markers, then one track per song track, named like it. A tempo ramp is written as a tempo event on each beat of it. Pattern hits are General MIDI drum notes on channel 10 (kick 36, snare 38, closed hat 42, ...). Muted clips and audio clips are left out. bars writes only those bars (the first one starts at 0). A file name with no folder goes in the project's renders/export folder. The song stays as it is. export wav, wav32f, mp3, flac or ogg renders the song once and writes the mix, the stems (stems=outputs or tracks, in a _stems folder) and the measure report, as File > Export audio does, to folder= (default renders/export): wav16 is 16-bit, wav 24-bit, wav32f 32-bit float, mp3 320 kbps, flac 24-bit and sample for sample the 24-bit WAV, ogg Vorbis at quality 0.6 (about 192 kbps). bars exports only those bars. rate=44100, 48000, 88200 or 96000 sets the sample rate (default 48000; the render is 48 kHz, so any other rate is the mix and each stem resampled; an MP3 is 44100 or 48000 only). dither=off or tpdf sets the noise added before the cut to 16 bits (wav16 only; default tpdf). kbps=128, 192, 256 or 320 sets the MP3 bit rate (mp3 only; default 320). loop makes the files a seamless loop of the bars, for game music: only what the bars play is rendered (patterns written out, clips cut at both edges), the render goes on 10 s past the last bar (loop=<seconds> for another length, up to 60), and that tail (reverb, releases) is added onto the start, where the next pass hears it; the master runs on the loop as it repeats, so it is the same at both ends. The file names end in _loop and the report says how loud the sound still was where the tail ends. With none of these the files are as before.", false, true, c_export),
    cmd!("find", ["find <type or words> [key=F] [bpm=130-150] [length<2] [attack<0.02] [tail>1] [bright=dark] [pack=] [loop|one_shot] [n=10] [page=2]"],
        ["find 808", "find punchy kick", "find bright clap length<1 n=5", "find bass loop bpm=150", "find 808 long tail key=any", "find snare attack<0.01 page=2"],
        "List the library samples that fit. Say the type and describe the sound: bright, dark, warm, short, long, punchy, soft, tight, noisy or clean, a slow or fast attack, a long or short tail. A describing word is compared with what each sample measures, not with its name. Any other word must be in its name or tags. With a type, a sample named for the type comes before one that has the type from another word, and a sample far longer than is usual for the type comes after the rest unless you say a length. Samples that fit equally come in turn from each pack and from dark to bright, short to long, so the first rows are different sounds. The same search always lists them in the same order. The first line says how many fit; page=2 lists the next rows. A word that fits no sample is left out and named under the table: say it another way. length, attack and tail are in seconds, with < or >: attack is the time to the loudest point, tail the time the sound takes to fade. bright= takes bright, dark, mid, a least Hz or lo-hi Hz. pack= takes part of a pack's name. Uses the song key unless key= is given (key=any for all). The tune column is the semitones to the key. find plugin <words> lists installed plugins instead (as plugins <words>). Instruments are not samples and are not listed: instruments <words> finds them.", false, false, c_find),
    cmd!("favourite", ["favourite <library id> [off]", "favourite"],
        ["favourite <id from find>", "favourite <id from find> off", "favourite"],
        "Star a library sample (or a unique end of its id), or take the star off with off. favourite alone lists the starred samples. Stars are the user's own: they are kept beside the settings file (sample-tags.json), not in the song, and stay across restarts and library rescans. The browser's Favourites list shows them.", false, false, super::samplemarks::c_favourite),
    cmd!("tag", ["tag add <library id> <word> [<word> ...]", "tag remove <library id> <word> [<word> ...]", "tag show <library id>", "tag samples <word>", "tag"],
        ["tag add <id from find> punchy mine", "tag remove <id from find> mine", "tag show <id from find>", "tag samples punchy", "tag"],
        "Give a library sample (or a unique end of its id) your own tags, one lower-case word each (spaces in a quoted tag become -). show lists a sample's tags, samples lists the samples with a tag, tag alone lists every tag with how many samples have it. Your tags are kept beside the settings file (sample-tags.json), not in the song, and stay across restarts and library rescans. find does not read them; the browser filters by them with tag=<word> in its search box.", false, false, super::samplemarks::c_tag),
    cmd!("instruments", ["instruments <the sound the part needs> [page=2]"], ["instruments bright plucked lead", "instruments warm electric piano", "instruments dark sub bass", "instruments string section slow attack", "instruments lead page=2"],
        "Find what on this computer can play a part: the instruments that come with the editor (under Instruments; they load by name and play on every computer, so use one of them first when it fits), plugins and their presets, sampled instruments and the built-in synth, drum sampler and sampler. Name the instrument and describe its sound: bright, dark, warm, plucked, held, short, long, noisy or clean, a slow or fast attack, a long or short tail. A describing word is compared with what a test note of each sound measured, not with its name. Sounds that fit equally come in turn from each plugin and preset folder and from dark to bright, so the first rows are different sounds. The same search always lists them in the same order. Each list says how many fit; page=2 lists the next rows. A word that matched nothing is named at the end: say it another way. Each result is the command that loads it. The built-in synth is for a sound you build yourself, and its presets are starting points to shape (guide topic synth). The drum sampler and the sampler play samples you choose.", false, false, super::instruments::c_instruments),
    cmd!("plugins", ["plugins [<words>]", "plugins <name or id> [format=vst3|clap] [<words>]", "plugins <name or id> presets", "plugins <name or id> test [\"<preset>\" ...]"],
        ["plugins", "plugins reverb", "plugins \"<plugin name>\"", "plugins \"<plugin name>\" volume", "plugins \"<plugin name>\" presets", "plugins \"<plugin name>\" test \"<preset>\""],
        "List the installed VST3 and CLAP plugins (name, version, vendor, format, kind, id), or the ones with every word. With one plugin's name or id: its parameters (id, name, min..max, default, steps, unit, group), the ones with every word after it. presets lists its factory presets, where its format exposes them. test plays test notes on an instrument's preset (or a sampled instrument) now and shows what it found: tone, attack, the notes it plays and its pitch against the key. Use it when a sound was kept as silent or its facts look wrong. test with no preset drops the plugin's kept results, so all its sounds are tested again in the background. Use what plugins shows with fx <track> add plugin, track set <track> instrument=plugin:, fx <track> set and automate.", false, false, super::plugins::c_plugins),
    cmd!("audition", ["audition <song sample[.slice] | library id>"], ["audition bass.3", "audition <id from find>"],
        "Measure a song sample after its edits (length, slices, root note, peak, loudness) and write it to reports/daw/<song>/audition/ to listen; or show a library sample's tags.", false, false, c_audition),
    cmd!("sample", ["sample <name> <library id | file> [edit ...]", "sample <name> + <edit ...>", "sample <name> edits <edit ...>", "sample remove <name>", "sample [<name>]"],
        ["sample 808 <id from find> tune D#1 trim 0 2b fade out 30ms", "sample bass <loop id from find> stretch 150 140 chop beats 0.5", "sample 808 + drive 6dB", "sample bass_lo bass pitch -12"],
        "Add or change a song sample: a library id (or a unique end of one), a file, or another song sample name (copies its source and edits). Edits run in order at render time: tune <note>, pitch <semis>, stretch <from bpm> [<to>], trim <a> <b>, fade in|out <t>, reverse, chop beats <n> | chop onsets | chop at <time> ..., layer <sample> [dB], drive <dB>, normalize [dB], gain <dB>, silence <a> <b>, part <a> <b> reverse|gain <dB>|normalize [dB]|fade in|fade out, resample synth|track|group ... Times: 0.5s, 200ms, 2b (beats), end. + adds edits to the end; edits replaces them.", true, false, c_sample),
    cmd!("slice", ["slice <sample> [onsets [<dB>] | equal <n> | add <time> | move <n> <time> | remove <n> | clear | set <n> [pitch=<semitones>] [gain=<dB>] [reverse|forward]]"],
        ["slice loop onsets", "slice loop equal 16", "slice loop add 1.25s", "slice loop move 3 0.8s", "slice loop remove 3", "slice loop set 3 pitch=3 gain=-2 reverse"],
        "Show or change where a sample's slices start (the sampler's slice editor). The starts are kept as a chop at edit on the sample, in seconds; slice n starts at point n and slice 0 at the start. onsets finds the hits (lower dB finds more, default 9); equal cuts n slices of the same length; add, move and remove change one start (the settings of the slices after an added or removed one move with them); clear takes the slices out (onsets, equal and clear also drop the slice settings). set n sets what slice n plays with: pitch= (-24 to 24 semitones), gain= (-60 to 12 dB), reverse or forward; 0, 0 and forward are the defaults and aren't stored. A clip plays slice n (with its settings) as <sample>.n; the sampler in slice mode plays slice n on the key n above its first slice key. Times: 0.5s, 200ms, 2b (beats).", true, false, super::slice::c_slice),
    cmd!("synth", ["synth <name> <part> [recipe=] [note=D#2] [beats=4] [seed=1] [words ...] [edit ...]", "synth"],
        ["synth growl1 growl seed=3 chop beats 1", "synth sub1 sub recipe=clean_sine_sub note=D#1 beats=8"],
        "Build a sound for a part of the genre with the app's own synth and instruments (the genre's file in tools/music/sound_recipes), render one held note (the song key root in octave 2 unless note= is given) and keep it as a song sample. Synth parts (growl, sub, lead, pad, fx) draw a recipe's settings from seed=; words pick a recipe by its words, recipe= names one. A drum piece is drums.<piece>, like drums.kick. Edits after it work as in sample. A built sound is cached. synth alone lists the parts and their recipes or instruments.", true, false, c_synth),
    cmd!("track", ["track add <name> [vol=-3] [pan=-100..100] [group=<g>] [mute]", "track set <name> [vol=] [pan=] [polarity=on|off] [stereo=-100..100] [group=|none] [color=#rrggbb|none] [instrument=\"<instrument name>\"|synth|drums|sampler|plugin:\"<name or id>\"|sfz:\"<path>\"|none] [preset=] [sample=] [pads=] [format=vst3|clap] [swing=<50-80>|none] [accent=\"1 .6\"|none] [job=kick|drum|hat|bass|vocal|lead|pad|none] [raw=\"<why>\"|none] [mute|unmute]", "track mute <name>", "track unmute <name>", "track remove <name> [clips]", "track rename <old> <new>", "track move <name> before|after <track>", "track move <name> first|last", "track freeze <name>", "track unfreeze <name>", "track bounce <name>", "track layer <track> add|set <child> [db=] [keys=<low>-<high>] [vel=<low>-<high>]", "track layer <track> remove <child>", "track layer <track> off", "track layer <track>", "track arp <track> [up|down|updown|random|played] [rate=1/16] [gate=0.8] [octaves=1] [seed=0]", "track arp <track> off", "track [<name>]"],
        ["track add kick group=drums vol=-4", "track set bass_b vol=-6", "track set vox job=vocal", "track set hat raw=\"lo-fi, left dry on purpose\"", "track set kick color=#e0703a", "track set keys instrument=\"Grand piano\"", "track set lead instrument=plugin:\"<plugin name>\"", "track set pad instrument=synth preset=Pad", "track set strings instrument=sfz:\"D:/Samples/VSCO-2-CE/Strings - Violin Section.sfz\"", "track set beat instrument=drums pads=kick,snare,hat", "track remove fx2 clips", "track move hat before clap", "track freeze bass", "track unfreeze bass", "track bounce bass", "track layer stack add pad db=-3", "track layer split add bass keys=0-59", "track layer split add lead keys=C4-127", "track arp lead updown rate=1/8 octaves=2", "track arp lead random seed=3", "track arp lead off"],
        "Add, change, remove, reorder or list tracks. vol is the fader in dB; polarity=on flips the polarity; stereo= is the stereo separation, -100 (mono) to 100 (wider), 0 leaves it alone; group= sends it to a group track. color= is the color the editor draws the track in. job= says what the track does in the song (kick, drum, hat, bass, vocal, lead or pad; none works it out from the sound); done and levels judge its level by it. raw=\"<why>\" notes why the track has no effects on purpose (track <name> shows it; done does not count effects); raw=none takes that back. instrument=plugin:<name or id> plays the track's note clips on an installed instrument plugin (see plugins) instead of samples; its note clips drop their samples; instrument=\"<name>\" plays them on an instrument that comes with the editor, by its name in any case or a start only one name has (instruments <words> lists the names); instrument=sfz:\"<full path>\" plays them on an SFZ sample library file (the song keeps the path and reads the file again when it opens; what the file uses that isn't supported is listed); instrument=synth, drums or sampler plays them on a built-in instrument: preset= picks a synth preset, sample= the sampler's sample, pads=<a>,<b>,... or pad<n>= the drum pads; fx <track> set instrument <param>=<value> changes it. instrument=none goes back to samples (the note clips need a sample first). remove ... clips also removes its clips. move changes the order of the track list (the editor's rows; inside a group, the order among its tracks). freeze renders the track, with its instrument and effects, to a sample in the project and plays that instead, so its plugins and instruments are not run; its fader, pan, sends, sidechain and mute stay live. While it is frozen, edits to what was rendered are refused. unfreeze plays it live again, with nothing lost. bounce replaces the track's clips with one audio clip of the render and takes off its instrument and effects. Freeze, unfreeze and bounce are one undo step each. layer makes a plain track with no instrument of its own play its note clips on instrument tracks: layer <track> add <child> sends the notes to the child (a track with an instrument), db= sets the child's level (the notes' velocity is scaled by it), keys=<low>-<high> sends only those keys (numbers or note names, C4 is 60) and vel=<low>-<high> only those velocities (1-127); set changes a child, remove takes one out, off ends the layer, and layer <track> lists it. A split is a layer whose children have key ranges. A child keeps its own effects, fader and sends; it plays its own clips too. Layers don't nest and a layer track has no instrument or arpeggiator. arp turns on the arpeggiator of an instrument track: it plays the notes held by the clips (and live input) one at a time on a grid of rate= note values (1/4, 1/8, 1/16, 1/32; add t for triplets, d for dotted) that follows the song tempo, for gate= of each step (0.05 to 1), over octaves= (1 to 4). Modes: up, down, updown, played (the order the notes were played) and random (seed= keeps the order the same every time). arp <track> with options changes the ones given; arp <track> off turns it off. It is off by default. Each layer and arp command is one undo step.", true, false, c_track),
    cmd!("consolidate", ["consolidate clip=<index,...>"], ["consolidate clip=3,4,7"],
        "Render audio clips of one track into one new sample and put one clip in their place, over the bars from the first clip's first bar to the last bar any of them reaches. The render has the clips' gain, fades, stretch, reverse, loop and start offset, and the tempo of those bars; it has none of the track's effects, fader, pan, sends or automation. Clips on the track that are not in the list stay as they are and are not in the render. clip= takes indexes from the clip list. It refuses clips on more than one track, and note clips. One undo step.", true, false, super::consolidate::c_consolidate),
    cmd!("apply", ["apply <sample> [<new name>]"], ["apply bass bass_final"],
        "Write a song sample's edits into a new audio file and add a song sample that plays it (<new name>, or <sample>_applied). The file is a 32-bit float WAV in samples/applied (beside a loose song: <song>.applied), the sound as it plays now. The original sample and its source file are not changed, and a name that is taken is refused. A chop edit at the end stays on the new sample, so its slices and their settings carry over. Refused for a slice (apply the whole sample) and a sample with no edits. Needs the audio engine. One undo step. Point a clip at the new sample with clip set <track> <bar> sample=<new name>.", true, false, super::apply::c_apply),
    cmd!("template", ["template save <name> [force]", "template new <name> [force]", "template list", "template remove <name>"],
        ["template save my beat", "template new band", "template list"],
        "Songs kept as starting points. save writes the song as a template in your templates folder (beside the settings file) with nothing rendered: frozen tracks are thawed, and samples that are audio files of the project, with the clips that play them, are left out. new starts the song from a template (the song's file must not exist, or add force); the song takes the new song's name. list shows the templates; factory ones are made from the built-in instruments only. remove deletes one of yours.", true, false, super::templates::c_template),
    cmd!("group", ["group <name> [<track> ...] [vol=] [fx effect...]", "group <name> remove <track> ..."],
        ["group bass bass_a bass_b sub", "group drums kick clap hats vol=-3"],
        "Make a group track (a bus) if it does not exist and route the listed tracks into it. A group can feed another group. Its own effects go on with fx <group> add ....", true, false, c_group),
    cmd!("ungroup", ["ungroup <group>"], ["ungroup drums"],
        "Take a group's tracks out of it, to where the group fed (the master or the group above it), and remove the group track with its effects and lanes.", true, false, c_ungroup),
    cmd!("return", ["return <name> [effect ...] [vol=]"], ["return verb reverb size=60% wet=100%", "return echo delay 1/4 feedback=35% wet=100%"],
        "Make a return track (an effect bus fed by sends) with an optional effect. Send to it with send.", true, false, c_return),
    cmd!("send", ["send <track> <target track> <dB | off | pre | post> [pre|post]"], ["send clap verb -14", "send clap verb off", "send clap verb -14 pre", "send clap verb post", "send drums bus -6"],
        "Send a track (post-fader) to a return track. pre takes the send before the fader (it ignores the fader, so it keeps playing when the fader is down; mute still silences it); post is the default. pre or post alone changes a send that is there. A send can go to any other track, as long as that track does not feed back into the sending track (a loop is refused).", true, false, c_send),
    cmd!("outputs", ["outputs <track> [<n|effect|instrument>] on|off", "outputs <track>"], ["outputs drums on", "outputs drums instrument off"],
        "Turn on a plugin's extra output buses. Each one gets its own mixer strip, a new track named <track>_<bus name> (anything a track name can't hold becomes _, and a name that is taken gets _2, _3 ...), with its own fader, effects, sends and delay compensation. off removes those strips. Off by default.", true, false, super::plugins::c_outputs),
    cmd!("sidechain", ["sidechain <track> [<track> ...] from <key track> [depth=6dB] [release=120ms] [attack=1ms]", "sidechain <track> off"],
        ["sidechain bass sub from kick depth=6dB release=120ms", "sidechain sub off"],
        "Duck tracks or groups when the key track hits (the key's level after its effects).", true, false, c_sidechain),
    cmd!("eq", ["eq <track> add <mode> <freq> [<gain>] [q=] [slope=] [fx=<n>]", "eq <track> set <band> [mode=] [freq=] [gain=] [q=] [slope=] [fx=<n>]", "eq <track> on|off|remove <band> [fx=<n>]", "eq <track> [fx=<n>]"],
        ["eq bass add lowcut 40Hz slope=48", "eq lead add bell 2.5kHz -3dB q=2", "eq lead set 2 freq=3kHz gain=-4dB", "eq lead off 2", "eq lead remove 2", "eq lead"],
        "The bands of a track's eq: up to 8 in one effect. add puts a band in the first free place and switches it on. Mode is lowcut, highcut, bell, lowshelf, highshelf or notch; a cut has a slope of 12, 24, 36 or 48 dB per octave and no gain or q; a notch has no gain. set changes the values you give and keeps the rest. on and off switch a band; remove takes it out. A band is in use when it is on or any of its values is not the default. The eq is the track's only eq, or the one named by fx=<n>; band 1 is the eq's first band. Every change is one undo step. Each value of a band can be automated, but mode and slope: automate <track> b2_freq ... fx=<n> (band 1: freq). Rust only.", true, false, c_eq),
    cmd!("fx", ["fx <track> add <effect ...> [at=<n>]", "fx <track> add plugin \"<name or id>\" [format=vst3|clap] [at=<n>]", "fx <track> set <n|effect> <values ...>", "fx <track> set <n|instrument> <param id or name>=<value|n%|default> ... | preset=<name> | state=<file>", "fx <track> show <n|effect|instrument> [changed] [<words>]", "fx <track> remove <n|effect>", "fx <track> bypass <n|effect>", "fx <track> enable <n|effect>", "fx <track> move <n|effect> to <n>", "fx <track> key <n|effect|instrument> <key track|off>", "fx <track> clear", "fx <track>", "fx list"],
        ["fx bass_a add eq lowcut 120Hz", "fx bass add clip 9dB trim=-4dB", "fx bass_a set ott depth=50%", "fx bass_a set 2 filter lp 2kHz", "fx bass_a remove sat", "fx bass_a bypass 2", "fx bass_a move ott to 1", "fx lead add plugin \"<plugin name>\"", "fx lead set 2 Mix=50%", "fx lead set instrument \"Filter 1 Cutoff\"=0.4", "fx lead show instrument", "fx lead show instrument filter", "fx lead show instrument changed", "fx lead set instrument \"Mod 1 source\"=\"LFO 1\" \"Mod 1 target\"=pitch \"Mod 1 amount\"=0.05", "fx bass_a show 2", "fx pad key comp kick"],
        "Effects on a track, in chain order. key takes a comp's or gate's key, or a plugin's aux input, from another track. bypass keeps an effect in the chain but the audio passes it by (the chain shows it as `... bypass`); enable undoes that. move puts an effect at another place; automation follows the effect. Effects: eq, comp, clip, sat, drive, ott, filter, chorus, width, delay, reverb, gate, crush, transient, gain, limiter, flanger, phaser, pitch, plate, convolution, vocoder, spectrum, tremolo, autopan, midside, stepgate, tape, multiband, splitter, pitchfix. fx list shows every parameter and its range. set changes the given values and keeps the rest; a set that starts with an effect name replaces the effect. add plugin puts an installed VST3 or CLAP effect in the chain (plugins lists them; format= picks one when both are installed). set on a plugin (its place in the chain, or instrument for the track's instrument plugin) takes parameters by id or name with plain values (the plugin's own range) or n% of the range; default goes back to the value in its state. preset= loads a factory preset; state= a saved state file. show lists every control of an effect in the chain or of the track's instrument (the synth, a generated or recorded instrument, the drum sampler, the sampler, a plugin): the exact name, the value now, the range or the choices, and the preset's or default value when the value differs. Words after it keep the controls with those words in their name or section (show instrument filter, show instrument lfo 2, show instrument mod). changed keeps only the controls that differ from the preset or the defaults (show instrument changed). On a built-in instrument set takes a choice by its name (\"A shape\"=square, \"Mod 1 source\"=\"LFO 1 x mod wheel\"), a switch as on or off, and a name with _ for spaces or a part of the name only one control has.", true, false, c_fx),
    cmd!("automate", ["automate <track> <param> <bar:value> [<bar:value> ...] [fx=<n>|instrument]", "automate <track> <param> lfo <shape> <rate> [depth=] [center=] [phase=] [seed=] [fx=<n>|instrument]", "automate <track> <param> off", "automate <track> send <return> <bar:value> ...",
        "automate clip new <track> <param> <from> <to> [<bar:value> ...] [fx=<n>|instrument]", "automate clip move|copy <track> <param> <bar> to <bar> [clip=<index>] [fx=<n>|instrument] [track=] [param=] [to_fx=<n>|instrument]", "automate clip trim|stretch <track> <param> <bar> to|from <bar> [clip=<index>] [fx=<n>|instrument]", "automate clip delete <track> <param> <bar> [clip=<index>] [fx=<n>|instrument]", "automate clip points <track> <param> <bar> [<position:value> ...] [clip=<index>] [fx=<n>|instrument]", "automate clip list [<track>]"],
        ["automate choir volume 1:0 8.9:0 9:-10", "automate bass_a cutoff 7:250Hz 8.9:1.2kHz 9:3kHz", "automate choir volume 1:0~-0.5 9:-10 13:-10~hold 17:0", "automate bass_a cutoff off", "automate lead Mix 1:0 9:1 fx=2", "automate lead \"Filter 1 Cutoff\" 1:20% 9:80% fx=instrument", "automate lead cutoff lfo sine 1/4 depth=50% center=1kHz", "automate pad volume lfo triangle 2 depth=3dB phase=90", "automate vox send room 1:-30 16.9:-30~hold 17:-8", "automate clip new lead volume 5 9", "automate clip new lead volume 5 9 5:-20 9:-40", "automate clip move lead volume 5 to 9", "automate clip copy lead volume 5 to 13 track=pad", "automate clip stretch lead volume 5 to 11", "automate clip points lead volume 5 0:-20 2:-40~0.5 4:-10"],
        "Draw an automation lane: points are bar positions (9 = start of bar 9, 9.5 = half way) and values, straight lines between them. ~ after a point bends the line to the next one (a curve from -1 to 1: 9:-10~0.5) or holds the value until it (9:-10~hold). volume and pan are the track's, send <return> (or send:<return>) the level in dB of the track's send to that return; any other name is an effect parameter on the track (fx= picks the effect when two have it). On a plugin (fx=<n> for one in the chain, fx=instrument for the instrument plugin) the param is a parameter id or name and values are plain, n% of its range, or in the parameter's own unit (400Hz, 1.2kHz, 250ms). Values take units (dB, Hz, kHz, %). lfo makes the lane move by itself: the value swings depth each way around center (default: the value it has now) in a sine, triangle, saw, square, random or smooth wave (random holds a new value each cycle, smooth glides to it; seed= picks other values). The rate is bars a cycle (1/16 to 4) or a speed like 2Hz. depth=n% is n% of center (of the range on a plugin). phase= starts the wave further into its cycle, in degrees. automate clip makes a piece of automation to place on the playlist: it plays instead of the lane inside its bars, and holds its first value before it and its last value after it when the parameter has no lane. new with points draws one; new with no points turns the lane's range into a clip. move and copy put it at a new start; copies are independent, and track=, param= and to_fx= change the parameter it moves. trim moves an edge and keeps the points past it, to brings the end, from brings the start; stretch moves an edge and scales the points with it. points gives the clip a new point list, position:value with positions in bars from its point 0; with none it shows them. Pick a clip by a bar it plays at, or clip=<index> (list shows them). A later clip wins where two overlap.", true, false, c_automate),
    cmd!("clip", ["clip <track> <bars|bar:beat|section> <sample> [beats=] [start=] [loop] [gain=] [fade_in=] [fade_out=] [reverse] [mute]",
                  "clip <track> <bars> <sample> notes \"<note text>\" [octave=1] [glide=60ms] [vel=<1-127>|<percent>%] [release=30ms] [swing=<50-80>|none] [accent=\"1 .6\"|none] [key=\"E major\"|none]",
                  "clip remove <track|*> [<bars>] [<sample>] [cut] [clip=<index,...>]", "clip <track> [<bars>]",
                  "clip move <track|*> <bars> to <bar[:beat]> [track=] [clip=<index,...>]", "clip copy <track|*> <bars> to <bar[:beat]> [track=] [clip=<index,...>] [steps=<n>] [octave=<n>] [thin=<percent>] [seed=<n>] [flip]",
                  "clip set <track> <bar[:beat]> [beats=] [gain=] [start=] [notes=] [sample=] [fade_in=] [fade_out=] [octave=] [glide=] [vel=] [release=] [swing=] [accent=] [key=] [name=] [color=] [loop|noloop] [reverse|noreverse] [mute|unmute] [clip=<index>]",
                  "clip split <track> <bar:beat> [clip=<index,...>]", "clip stretch <track> <bar[:beat]> to|from <bar[:beat]> [clip=<index>]", "clip crossfade <track> <bar[:beat]> [clip=<index>]",
                  "clip warp <track> <bar[:beat]> [on [bpm=<n>]|off|bpm <n>] [clip=<index>]",
                  "clip warp <track> <bar[:beat]> add <time> <beat>|move <n> <beat> [sample=<time>]|remove <n>|clear [clip=<index>]",
                  "clip warp <track> <bar[:beat]> detect [<dB>] [snap=<note>] [clip=<index>]",
                  "clip take <track> [<group> [<take> [<bar[:beat]> to <bar[:beat]>]]]"],
        ["clip kick 9-16 kick_bar loop", "clip bass_a 9:1.5 bass.1 beats=0.5", "clip sub 9-16 sub notes \"1 . . - | 1 . 5, .\" glide=80ms", "clip remove bass_a 9-16", "clip remove * 49-64", "clip remove * 50-53 cut", "clip copy * 9-24 to 33",
         "clip move growlhold 36 to 37", "clip copy hat 33-40 to 9", "clip move zap 34:3 to 35:1 track=zap2", "clip set hat 9:2.5 gain=-3", "clip set bass_a 9:1.5 sample=bass.4", "clip set pad 13 mute", "clip split pad 13:3", "clip stretch loop 9 to 11", "clip set loop 9 transpose=-3.5", "clip warp loop 9 on bpm=128", "clip warp loop 9 detect snap=1/16", "clip warp loop 9 add 1.25s 9:3", "clip warp loop 9 move 2 6.5", "clip set loop 9 name=\"Verse loop\" color=#e0a030", "clip crossfade pad 13:3", "clip take vox", "clip take vox vox_rec1 2", "clip take vox vox_rec1 3 5 to 7"],
        "Place a clip. An audio clip plays a sample (or slice <sample>.<n>) from its start (start= seconds in); loop repeats it to fill the clip. Without beats= it runs to the end of the last bar. A note clip plays the sample as an instrument (on a track with an instrument plugin it plays the plugin and takes no sample: clip <track> <bars> notes \"<note text>\"): note text is scale degrees of the song key, one bar per |, '.' holds, '-' rests, ',' an octave down and ' up (5, = the 5th below). Each bar of the text spans the song bar it lands on, at that bar's length: a bar takes any step count that divides it at 48 a beat (4/4: 1, 2, 3, 4, 6, 8, 12, 16, 24, 32, 48, 64, 96 or 192; 3/4 adds 9, 18, 36, 72 and 144; 5/4 adds 5, 10, 15 and more; 7/8 adds 7, 14, 21 and more). A text shorter than the clip repeats, each pass on the bars after the pass before. For many short clips use pattern. move and copy take the clips that start in the bars (from bar:beat on, when a beat is given): that bar or bar:beat lands on the target and the clips keep their places around it; track= puts them on another track. A muted clip stays in the song and doesn't play (mute, unmute). set changes one clip: the one that starts at bar:beat (or the only one in the bar; clip=<index> from the clip list picks one when several start there). split cuts every clip on the track that plays across the point into two that play the same. clip=<index> (or a list, clip=3,7,12) from the clip list limits move, copy, remove and split to those clips; each must be one the command would take without it. stretch moves an audio clip's end (to) or start (from) and stretches its sample to fill it, pitch kept; stretch=<times> (0.25 to 4) on a new audio clip plays its sample that many times as long. crossfade gives two audio clips that overlap on a track matching fades over the overlap (the clip at the point and the one it overlaps) on the equal-power curve; fade_curve=linear|equal_power sets a clip's fade curve. vel= is a note clip's velocity: 1 to 127 (127 is full), or a share of full as vel=50% or vel=0.5. remove takes the clips that start in the bars; cut also cuts the clips that cross the edges of the bars, so exactly those bars go. The reply to a new or changed note clip counts its notes and names the lowest and highest; clip <track> <bars> shows the note text. name=<text> and color=<#rrggbb> (clip set; an empty value takes it off) name an audio clip and colour it on the timeline; they change no sound. take lists the takes of a loop recording on a track, picks one take for the whole range (the others mute), or comps: take <group> <take> <from> to <to> plays that take between the two places and mutes the others there (the takes are split at the places; later comps change only the mutes); take=<group>:<number> on a new clip makes it a take. transpose=<semitones> shifts an audio clip's pitch and keeps its length (-24 to 24, 0.25 is 25 cents). warp makes an audio clip keep its length in beats when the tempo changes: on keeps what it plays now (bpm= names the tempo of the sample), off plays the sample at its own speed, bpm changes that tempo. Markers pin seconds of the sample to a beat; between markers the sample stretches. A beat is a plain number of beats after the sample's first frame, or bar:beat, a place in the song. add, move (sample= moves it in the sample too), remove and clear change them; detect puts one on each transient of the sample in place of the old ones (lower dB finds more, default 9; snap= moves each to a note value). warp=<bpm> and warp_markers=<seconds>:<beat>,... on a new clip set the same.", true, false, c_clip),
    cmd!("pattern", ["pattern <track> <bars> <sample> \"<steps>\" [loop] [gain=] [step=1/8] [swing=<50-80>] [add]",
                      "pattern new <name> [bars=1] [step=1/16] [swing=50] [sig=4/4] [from=<pattern>]", "pattern clone <name> <new name>", "pattern rename <old> <new>",
                      "pattern set <name> [bars=] [step=] [swing=] [sig=]", "pattern row <name> <track> [\"<steps>\"] [sample=<sample>] [swing=<50-80>|none] [remove]",
                      "pattern notes <name> <track> [\"<notes>\"] [sample=<sample>] [octave=1] [remove]",
                      "pattern clip <name> <track> <bar[-bar]> [loop] [mute] [start=<beats>] [beats=<beats>]",
                      "pattern trim <track> <bar[:beat]> [clip=<index>] [left=<beats>] [beats=<beats>] [start=<beats>] [loop=on|off]",
                      "pattern unique <track> <bar[:beat]> [clip=<index>] [name=<new name>]",
                      "pattern place <name> <bar> [times=1]", "pattern unplace <name> <bar>", "pattern remove <name> [clips]", "pattern [list]"],
        ["pattern kick 9-16 kick \"x . . . x . . .\"", "pattern clap 9-16 clap \"- - - - x - - -\"", "pattern bass_a 9-16 bass \"0 1 - 2 . - 8 - | 0 1 - - 12 . - 3\" loop", "pattern hats 9-16 hat \"x x x x x x x x x x x x x x x x\" gain=-3", "pattern hats 9-16 hat \"x@100 x@50 x@80p-30 x@50p30\"",
         "pattern new beat bars=1 swing=58", "pattern row beat kick sample=kick \"x - - - x - - - x - - - x - - -\"", "pattern row beat hat \"x@60 - x@90 - x@60 - x@90 - x@60 - x@90 - x@60 - x@90 -\"", "pattern place beat 1 times=8", "pattern set beat swing=62", "pattern notes verse bass sample=bass \"1 . - 5, | 1 - 3 .\" octave=2", "pattern clip verse lane 9-16 loop", "pattern trim lane 9 left=2", "pattern unique lane 13", "roll bass pattern:verse add 5 2 0.5"],
        "Named patterns (the channel rack) and one-shot placement. A named pattern is a loop of hits on a step grid (1/4, 1/8, 1/16, 1/32 or triplets 1/4T to 1/32T) for 1 to 64 bars. Each row plays one song sample on one plain track: x is a hit, x@80 a hit at velocity 80 (127 is x, 0 dB; velocity sets the clip's gain; marks after a hit set its pan and pitch: p-40 pans 40% left (-100 to 100), t7 raises it 7 semitones (-24 to 24, two decimals; the sample plays faster or slower), f800 filters that hit alone through a low-pass at 800 Hz (20 to 19999) and q4 sets its resonance (0.5 to 12, needs an f), as in x@80p-40t7f800q4), - is a rest. A hit plays until the next hit of its row. swing (50 is straight, 66.7 is triplet) delays every second step; a row with swing=<50-80> on pattern row uses its own swing instead (swing=none goes back to the pattern's). sig= is the pattern's time signature, one for every bar (3/4) or one per bar (3/4,4/4): a bar has as many steps as fit its beats (12 sixteenths in 3/4 or 6/8, 14 in 7/8; a grid that does not fit the bar is refused), and the pattern can only sit on bars of that length. pattern place puts the pattern on the playlist as plain audio clips, one per hit; later changes to the pattern (row, set) make the placed clips again, so every placement follows. A clip you moved or changed by hand is left as it is. pattern unplace takes a placement back; pattern remove deletes the pattern (clips: and its placed clips). pattern notes gives a track notes in the pattern, as note text one pattern long (a track with an instrument plays them; on another track sample= names the sample); the piano roll edits them, and so does roll <track> pattern:<name>. pattern clip puts the pattern on the playlist as one block on <track>: <bar> plays one pass, <bar>-<bar> fills those bars, loop repeats the pattern inside the clip, start= is the beat of the pattern it starts at. A block plays every row and note part on its own track, so editing the pattern changes every clip of it. pattern trim moves a block's edges: left= (beats, more than 0 cuts, less than 0 adds), beats= (the length), start= and loop=on|off. clip move, copy and remove work on blocks too. pattern unique turns one block into its own copy of the pattern (name= names it). One-shot placement of a line over bars: pattern <track> <bars> <sample> \"<steps>\". Each bar of the line spreads over the song bar it lands on, so it follows time signatures (3/4, 6/8, 7/8) and signature changes; a bar may also have as many steps as the signature's top number (7 in 7/8). Steps: x = the sample, a number = that slice of it (bass.3), a name = another song sample, '.' holds the last hit one more step, '-' is a rest. A hit takes the velocity and marks of a row's step after an @: x@80, 3@60p-40, clap2@90t7 (x takes marks without one too: xp-40); the velocity adds to gain=. '|' ends a bar; a bar has 1, 2, 3, 4, 6, 8, 12, 16, 24 or 48 steps (8 = eighths, 16 = sixteenths, 12 = eighth triplets), or set step= (1/8, 1/16, 1/8T) and any length. The pattern repeats to fill the bars. loop repeats a held slice; without it a held slice plays once then rests. It replaces the track's clips that start in those bars unless add is given.", true, false, c_pattern),
    cmd!("roll", ["roll <track> <bar[:beat]> [clip=<index>]",
                  "roll <track> pattern:<name> <action> ...",
                  "roll <track> <bar[:beat]> add <bar:beat> <note>[,<note>...] [len=<beats>] [vel=1-127] [pan=-100..100] [fine=-100..100] [release=1-127] [mute] [slide]",
                  "roll <track> <bar[:beat]> remove <notes>",
                  "roll <track> <bar[:beat]> move|copy <notes> [by=<beats>] [pitch=<semitones>]",
                  "roll <track> <bar[:beat]> set <notes> [at=] [len=] [vel=] [pan=] [fine=] [release=] [note=] [mute|unmute] [slide|noslide]",
                  "roll <track> <bar[:beat]> slice <notes> <bar:beat>",
                  "roll <track> <bar[:beat]> quantize <notes> [grid=1/16] [strength=100%] [len]",
                  "roll <track> <bar[:beat]> chop <notes> [parts=2 | grid=1/16]",
                  "roll <track> <bar[:beat]> arp <notes> [dir=up|down|updown|random] [rate=1/16] [seed=1]",
                  "roll <track> <bar[:beat]> strum <notes> [by=0.125] [dir=up|down]",
                  "roll <track> <bar[:beat]> legato <notes>",
                  "roll <track> <bar[:beat]> humanize <notes> [time=0.0625] [vel=10] [seed=1]",
                  "roll <track> <bar[:beat]> transpose <notes> [pitch=<semitones>] [oct=<octaves>]",
                  "roll <track> <bar[:beat]> flip <notes> pitch|time",
                  "roll <track> <bar[:beat]> steps <notes> by=<scale steps>",
                  "roll <track> <bar[:beat]> stretch <notes> by=<times>",
                  "roll <track> <bar[:beat]> fit <notes>",
                  "roll <track> <bar[:beat]> bars <n>",
                  "roll <track> <bar[:beat]> bend [range=<semitones>]",
                  "roll <track> <bar[:beat]> bend add <bar:beat> <semitones> [curve=-1..1|hold]",
                  "roll <track> <bar[:beat]> bend set <point> [at=<bar:beat>] [to=<semitones>] [curve=-1..1|line|hold]",
                  "roll <track> <bar[:beat]> bend remove <points>",
                  "roll <track> <bar[:beat]> bend points <beat>,<semitones>[,<curve>|hold] ...",
                  "roll <track> <bar[:beat]> lanes",
                  "roll <track> <bar[:beat]> lane <name> add <bar:beat> <value> [curve=-1..1|hold]",
                  "roll <track> <bar[:beat]> lane <name> set <point> [at=<bar:beat>] [to=<value>] [curve=-1..1|line|hold]",
                  "roll <track> <bar[:beat]> lane <name> remove <points>",
                  "roll <track> <bar[:beat]> lane <name> clear",
                  "roll <track> <bar[:beat]> lane <name> points <beat>,<value>[,<curve>|hold] ...",
                  "roll <track> <bar[:beat]> bend clear"],
        ["roll sub 25", "roll sub 25 add 1:3 D#1 len=1 vel=100", "roll lead 9 add 2:1 1,3,5 len=2", "roll sub 25 move 2,3 by=0.5 pitch=12",
         "roll sub 25 set 1-4 vel=110,90,100,80", "roll lead 9 set 2 pan=-40 fine=15 release=64", "roll lead 9 quantize all grid=1/16 strength=50%", "roll lead 9 chop all parts=4", "roll lead 9 arp 1-3 dir=updown rate=1/8", "roll lead 9 strum all by=0.125 dir=down", "roll lead 9 humanize all time=0.0625 vel=8 seed=3", "roll lead 9 transpose all oct=-1", "roll lead 9 flip all pitch", "roll lead 9 steps all by=-1", "roll lead 9 stretch 1-4 by=2", "roll lead 9 fit all", "roll lead 9 bars 4",
         "roll lead 9 bend add 1:1 0", "roll lead 9 bend add 1:2 2 curve=-0.5", "roll lead 9 bend points 0,0 1,-2,hold 2,0", "roll lead 9 bend range=12", "roll lead 9 lane cc1 points 0,0 4,127", "roll lead 9 lane pressure add 1:2 90", "roll lead 9 lane pressure:60 add 1:3 100 curve=0.5"],
        "The notes of a note clip one by one (the clip that starts at bar[:beat]; clip=<index> picks one when several do). Alone it lists them, numbered from 1 in time order, low to high. Places are bar:beat in the clip (1:1 is its start), lengths and moves are beats, on a 1/48-beat grid. A note is a name (D#2) or a scale degree (5', b3). <notes> is a number from the list, 1,4,6, 2-5 or all. set takes one value for all or one per note (vel=110,90). pan is -100 (left) to 100 (right); fine is the pitch in cents, -100 to 100. release is the release velocity, 1 to 127, sent as the note off velocity (release=0 is the default). quantize grid is a note value (1/16, 1/8T, bar) or beats (0.5b); len quantizes the ends too. chop cuts each note into parts= equal parts (2 to 64) or at every grid line it crosses. arp turns each chord (picked notes that start together) into a run of single notes rate= apart over the chord's length: up or down in pitch, updown, or random (the same seed= always gives the same run). strum starts the notes of each chord by= apart, low to high (up) or high to low (down); the notes keep their ends. legato makes each picked note run to the start of the next picked note that starts later. humanize moves each start by up to time= beats and each velocity by up to vel= either way; the same seed= always gives the same result, and the new values are written into the note text. transpose moves notes by pitch= semitones and oct= octaves. flip mirrors the picked notes in pitch (around the middle of their range) or in time (inside the span they cover). steps moves notes along the scale of the key (by=1 is the next scale note), so a figure moved up keeps to the key. stretch makes the picked notes by= times as long, from where the first one starts. fit moves each picked note that starts on a beat and lasts half a beat or more to the nearest note of the chord the other tracks play there; shorter notes and notes between beats stay as passing notes. Each of these is one undo step. bars sets how long the note text is before it repeats. A note past the end of the note text makes it longer, repeating it first so the rest of the clip sounds the same. The clip's notes text is written back with velocities (5v90), pans (5p-40), fine pitch (5c15), release velocities (5r64), mutes (5m), slides (~5) and voices (;) where the notes need them. bend is the clip's pitch bend curve, for every note it plays on an instrument track (the built-in synth and sampler, or a plugin as MIDI pitch bend): alone it lists the points; add puts a point at bar:beat in the clip (a point already there is replaced), set changes one, remove takes points out, points sets the whole curve (beats from the clip start), clear takes it all out. Values are semitones within range= (1 to 48, default 2). The built-in synth and sampler play exactly those semitones, whatever their own Bend range is. A plugin gets MIDI pitch bend with range= as full bend, so set the plugin's own bend range to the same number. Between points the pitch moves in a line, a curve (-1..1: above 0 starts slow, below 0 fast) or holds until the next point; before the first point and after the last it holds.", true, false, super::roll::c_roll),
    cmd!("render", ["render [<bars> | <section> | all] [nomp3] [stems]"], ["render 9-16", "render drop", "render all"],
        "Render bars to reports/daw/<song>/ as WAV and MP3 and print the loudness, the master figures and per-bar levels.", false, false, c_render),
    cmd!("measure", ["measure [<bars> | <section> | all]"], ["measure drop", "measure 9-16", "measure all"],
        "Render and check bars against the genre's measured numbers and the reference project's section map: layers per bar, level per section, bass slices per bar in drops, clipping, and gain staging (how hot the mix arrives at the master and which tracks are loudest). Also the key: each sample as its clip plays it, the notes written outside the key, and what each track's stem sounds like (in key, the notes written, in tune). Each problem names the track, the bars and what to do.", false, false, c_measure),
    cmd!("show", ["show [<bars>|<section>|all] [sound]", "show sections", "show tracks", "show samples"], ["show", "show 9-16 sound", "show sections"],
        "The arrangement as a grid: one row per track (indented under its group), one column per bar. A digit is the number of clips starting in the bar, = a clip still playing, . nothing. The layers row counts sounding tracks per bar. sound renders and marks bars where the track is really audible (# above -60 dBFS). show sections gives one column per section (bars with sound / bars).", false, false, c_show),
    cmd!("undo", ["undo [<n>]"], ["undo", "undo 3"],
        "Step back n changes (default 1), yours or the agent's. The last 500 versions are kept; redo steps forward again until the next new change.", false, true, c_undo),
    cmd!("redo", ["redo [<n>]"], ["redo", "redo 2"],
        "Step forward again n undone changes (default 1). A new change after an undo ends redo.", false, true, c_redo),
    cmd!("changes", ["changes"], ["changes"],
        "What others (you in the editor, or another agent) changed since your last changes: time, who, the command and what it changed. Run it at the start of each turn. Treat hand edits as direction: keep them and carry the same intent to similar places.", false, true, c_changes),
    cmd!("notes", ["notes [all]"], ["notes", "notes all"],
        "Read the new notes from the editor; reading marks them read (the editor fades them into its History). notes all lists every note with when it was read and its answer.", false, true, c_notes),
    cmd!("note", ["note answer <id> \"<text>\"", "note add \"<text>\" [bars=<bars|section>] [tracks=a,b]", "note edit <id> \"<text>\"", "note remove <id>"],
        ["note answer 3 \"took the hats down 3 dB in both drops\"", "note add \"more growl here\" bars=33-40 tracks=bass_a"],
        "answer: the agent's answer to a note (the editor shows it under the note in History). add, edit and remove are the editor's: a note can be edited or removed until the agent reads it.", false, true, c_note),
    cmd!("offer", ["offer <name> \"<title>\" <bars|section>", "offer end", "offer remove <name>", "offer"], ["offer bass \"Bass\" drop1a", "offer end", "offer remove bass"],
        "Offer 2 to 6 versions of a sound for the editor's sound options panel. Start the block with offer, add options with option, close it with offer end: each option is checked on a copy of the song (the song itself does not change until a pick) and the offer is saved to <song>.options.toml. The bars are where the options play. offer alone lists the open offers.", false, true, c_offer),
    cmd!("option", ["option <n> \"<label>\" <command ...>", "option <n> \"<label>\" current"],
        ["option 1 \"FM growl\" sample bass resample track bsrc_fm 1-4 normalize -3 chop beats 1", "option 3 \"Both layered\" current"],
        "One command of an option in the offer being written. Repeat the line (the label may be left out) for more commands in the same option. current means the song as it is.", false, false, c_option),
    cmd!("pick", ["pick <offer> <n>", "pick <offer> none"], ["pick bass 2", "pick hats none"],
        "The editor's pick in the sound options panel: runs that option's commands on the song as one change (undo takes it back), or none when no option fits. Then commits the song's files.", true, false, c_pick),
    cmd!("picks", ["picks"], ["picks"],
        "Read the editor's picks from the sound options panel since your last picks: which option was picked, or none. Then lists the offers still open.", false, true, c_picks),
    cmd!("chords", ["chords <track> <bars> \"<chords>\" [style=close|open|root|shell|power] [voices=4] [range=C3-C5] [rhythm=\"x . - x\"] [vel=88] [sample=<name>] [key=\"D dorian\"]"],
        ["chords pad 9-16 \"Am9 | Fmaj7 | C/E . . G | E7b9\"", "chords keys verse \"i7 | iv7 | bVII9 | V7/iv\" style=shell rhythm=\"- x . - x . - x\"", "chords gtr 17-24 \"i5 | bVI5\" style=power range=E2-E4"],
        "Write a row of chords as a note clip. The voices are chosen together: shared notes are held, the others go to the nearest note, 7ths fall and leading notes rise, and low notes are spread. Chords are names (Am7, F#m7b5, Bbmaj9, E7#9, Dsus4, G5, C/E) or numerals of the key (i, bVII, V7/iv, iio7, IV/3); capital is major, small is minor, and b, # or n counts from the major scale, as in note text. Bars are between |; the chords of a bar share it evenly, . holds the chord before it, - is silence, and a short text repeats. style: close (within an octave), open (spread), root (the root lowest), shell (root, 3rd, 7th), power (root and 5th). rhythm= strikes the chord on each x, holds on ., rests on -; xv70 sets how hard. range= is where the voices may go. The result is an ordinary note clip: change it with roll. The bass is a part of its own.", true, false, super::harmony::c_chords),
    cmd!("harmony", ["harmony [<bars>|<section>|all]"], ["harmony", "harmony chorus", "harmony 9-16"],
        "Name the chord that all the pitched tracks play together in each bar, with its numeral in the key, without rendering. Then list where two tracks hold notes a semitone or a minor 9th apart and which note fits instead, where close notes are held below C3, and where one track swings steps that another plays straight. Passing notes, 7ths beside their root and a b9 over its root are not clashes. Drums are left out, and audio clips can't be read.", false, false, super::harmony::c_harmony),
    cmd!("repeats", ["repeats [<bars>|<section>|all]"], ["repeats", "repeats chase", "repeats 33-48"],
        "Compare what each track plays, bar by bar, with the earlier sections, without rendering, and list what repeats: the bars, the earlier section they repeat and the tracks. Notes count as the pitch, place and length they play; audio clips and step hits as sample and start. Without sections the song is cut in 8-bar blocks. One clip that spans both places doesn't count as a repeat. A section where every track loops every 1, 2, 4 or 8 bars gets its own line.", false, false, super::repeats::c_repeats),
    cmd!("done", ["done \"<summary>\""], ["done \"drop 1: hats down 3 dB, new fill in bar 32\""],
        "End your turn. The summary is the commit message: the song's own files (song, notes, options) are committed to the git repository that holds the song folder. Say in it which track plays each part the user asked for, what changes between the sections, which sounds you shaped, what is still wrong, and why you changed anything the user edited. done checks the turn first and refuses with a numbered list, the worst first: fix what a line names, render again with levels all, then run done again. A turn that built the song needs a render of the whole song newer than its last change. Some lines stop done only once, and a done with no change to the song since that stop is refused again. The guide topic done lists every line and its fix.", false, true, c_done),
    cmd!("genre", ["genre", "genre show <id> [<part>|all]", "genre show <id> all <n>", "genre template", "genre check <id>"], ["genre", "genre show deep_house", "genre show deep_house bass", "genre check dubstep"],
        "List the genres, show one, or write a new one. genre show <id> is the genre in short: what it is, its tempo and keys, the layers and their roles, the sections, the numbers measure checks a render against and the rules that always hold. Its last line names the parts of the file: genre show <id> <part> gives one whole (the drum patterns are in drums, the bass and lead recipes in bass and melody), all gives the whole file; a file too long for one reply comes in parts of up to 20,000 characters, cut between its sections: all is part 1, all 2 the next, and each part ends with the line that gives the next. genre template gives the format and the folder for a new genre, genre check tests the file.", false, false, c_genre),
    cmd!("help", ["help [<command> [<word>|all]]"], ["help", "help pattern", "help clip set", "help clip vel", "help track all"], "List the commands, or show one. A command with a long help shows its short form: every usage line and three examples. help <command> <word> then gives what the help says about one of its forms or options (its usage lines, the sentences and the examples that name the word), and help <command> all gives everything.", false, false, c_help),
];
