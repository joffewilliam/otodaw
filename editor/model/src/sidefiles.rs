//! The two files beside a song that the editor and the agent share (port of
//! tools/music/daw/notes.py): `<song>.notes.toml` (the user's notes) and `<song>.options.toml`
//! (the agent's sound offers and the user's picks). Both are written whole, in a fixed key order,
//! through a temp file.

use crate::py::PyVal;
use crate::song::{file_name, name_ok, toml_err, val};
use std::path::{Path, PathBuf};

pub const STATES: [&str; 3] = ["open", "picked", "none"];

pub fn now() -> String {
    crate::changes::now()
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_file_name(format!("{}.tmp", file_name(path)));
    std::fs::write(&tmp, text.as_bytes()).map_err(|e| format!("{}: {}", tmp.display(), e))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {}", path.display(), e))
}

fn load(path: &Path) -> Result<PyVal, String> {
    if !path.exists() {
        return Ok(PyVal::Dict(Default::default()));
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {}", file_name(path), e))?;
    match text.parse::<toml::Table>() {
        Ok(t) => Ok(PyVal::from_toml(&toml::Value::Table(t))),
        Err(e) => Err(format!("{}: not valid TOML: {}", file_name(path), toml_err(&e, &text))),
    }
}

fn check(d: &PyVal, keys: &[&str], where_: &str) -> Result<(), String> {
    let PyVal::Dict(m) = d else { return Err(format!("{where_}: must be a table")) };
    let mut bad: Vec<&String> = m.keys().filter(|k| !keys.contains(&k.as_str())).collect();
    bad.sort();
    if !bad.is_empty() {
        return Err(format!(
            "{where_}: unknown key {}; allowed: {}",
            bad.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "),
            keys.join(", ")
        ));
    }
    Ok(())
}

fn list(v: Option<&PyVal>) -> Vec<PyVal> {
    match v {
        Some(PyVal::List(l)) => l.clone(),
        _ => vec![],
    }
}

fn s_or(v: Option<&PyVal>, d: &str) -> String {
    v.map(|x| x.str()).unwrap_or_else(|| d.to_string())
}

// ---------------------------------------------------------------- notes
#[derive(Clone, Debug)]
pub struct Note {
    pub id: i64,
    pub text: String,
    pub written: String,
    pub read: String,
    pub bars: Option<Vec<PyVal>>,
    pub tracks: Option<Vec<PyVal>>,
    pub answer: String,
}

pub const NOTE_KEYS: [&str; 7] = ["id", "text", "bars", "tracks", "written", "read", "answer"];

pub struct NotesFile {
    pub path: PathBuf,
    pub notes: Vec<Note>,
}

impl NotesFile {
    pub fn open(path: &Path) -> Result<NotesFile, String> {
        let d = load(path)?;
        let name = file_name(path);
        check(&d, &["notes"], &name)?;
        let mut notes = vec![];
        for (i, n) in list(d.get("notes")).iter().enumerate() {
            let w = format!("{name} notes[{i}]");
            check(n, &NOTE_KEYS, &w)?;
            let id = match n.get("id") {
                Some(PyVal::Int(i)) => *i,
                Some(PyVal::Bool(b)) => *b as i64,
                _ => return Err(format!("{w}: needs id (a number) and text")),
            };
            let Some(PyVal::Str(text)) = n.get("text") else { return Err(format!("{w}: needs id (a number) and text")) };
            let opt_list = |k: &str| match n.get(k) {
                None | Some(PyVal::None) => None,
                Some(PyVal::List(l)) => Some(l.clone()),
                Some(o) => Some(vec![o.clone()]),
            };
            notes.push(Note {
                id,
                text: text.clone(),
                written: s_or(n.get("written"), ""),
                read: s_or(n.get("read"), ""),
                bars: opt_list("bars"),
                tracks: opt_list("tracks"),
                answer: s_or(n.get("answer"), ""),
            });
        }
        Ok(NotesFile { path: path.to_path_buf(), notes })
    }

    pub fn get(&mut self, nid: i64) -> Result<&mut Note, String> {
        if !self.notes.iter().any(|n| n.id == nid) {
            let ids: Vec<String> = self.notes.iter().map(|n| n.id.to_string()).collect();
            return Err(format!("no note {}; notes: {}", nid, if ids.is_empty() { "none".into() } else { ids.join(", ") }));
        }
        Ok(self.notes.iter_mut().find(|n| n.id == nid).unwrap())
    }

    pub fn unread(&self) -> Vec<usize> {
        (0..self.notes.len()).filter(|&i| self.notes[i].read.is_empty()).collect()
    }

    pub fn add(&mut self, text: &str, bars: Option<Vec<PyVal>>, tracks: Option<Vec<PyVal>>) -> Result<usize, String> {
        if crate::py::strip(text).is_empty() {
            return Err("the note is empty".into());
        }
        let id = self.notes.iter().map(|n| n.id).max().unwrap_or(0) + 1;
        self.notes.push(Note { id, text: text.into(), written: now(), read: String::new(), bars, tracks, answer: String::new() });
        Ok(self.notes.len() - 1)
    }

    pub fn dumps(&self) -> String {
        let mut out = vec!["# Notes for the agent (docs/editor.md, part 5). The editor writes them; the agent marks them read.".to_string()];
        for n in &self.notes {
            out.push(String::new());
            out.push("[[notes]]".into());
            out.push(format!("id = {}", n.id));
            out.push(format!("text = {}", val(&PyVal::Str(n.text.clone()))));
            if let Some(b) = &n.bars {
                if !b.is_empty() {
                    out.push(format!("bars = {}", val(&PyVal::List(b.clone()))));
                }
            }
            if let Some(t) = &n.tracks {
                if !t.is_empty() {
                    out.push(format!("tracks = {}", val(&PyVal::List(t.clone()))));
                }
            }
            out.push(format!("written = {}", val(&PyVal::Str(n.written.clone()))));
            out.push(format!("read = {}", val(&PyVal::Str(n.read.clone()))));
            if !n.answer.is_empty() {
                out.push(format!("answer = {}", val(&PyVal::Str(n.answer.clone()))));
            }
        }
        out.join("\n") + "\n"
    }

    pub fn save(&self) -> Result<(), String> {
        write(&self.path, &self.dumps())
    }
}

// ---------------------------------------------------------------- options
#[derive(Clone, Debug)]
pub struct OptionDef {
    pub n: i64,
    pub label: String,
    pub commands: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Offer {
    pub name: String,
    pub title: String,
    pub where_: String,
    pub bars: Vec<PyVal>,
    pub by: String,
    pub offered: String,
    pub options: Vec<OptionDef>,
    pub state: String,
    pub picked: i64,
    pub pick_time: String,
    pub read: String,
}

impl Offer {
    pub fn option(&self, n: i64) -> Result<&OptionDef, String> {
        self.options.iter().find(|o| o.n == n).ok_or_else(|| {
            format!(
                "offer {} has options {}, not {}",
                self.name,
                self.options.iter().map(|o| o.n.to_string()).collect::<Vec<_>>().join(", "),
                n
            )
        })
    }
    pub fn place(&self) -> String {
        if !self.where_.is_empty() {
            self.where_.clone()
        } else {
            let b = |i: usize| self.bars.get(i).map(|v| v.str()).unwrap_or_default();
            format!("bars {}-{}", b(0), b(1))
        }
    }
}

pub const OFFER_KEYS: [&str; 11] = ["name", "title", "where", "bars", "by", "offered", "state", "picked", "pick_time", "read", "options"];

pub struct OptionsFile {
    pub path: PathBuf,
    pub offers: Vec<Offer>,
}

fn int_of(v: &PyVal) -> i64 {
    match v {
        PyVal::Int(i) => *i,
        PyVal::Float(f) => *f as i64,
        PyVal::Bool(b) => *b as i64,
        PyVal::Str(s) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

impl OptionsFile {
    pub fn open(path: &Path) -> Result<OptionsFile, String> {
        let d = load(path)?;
        let name = file_name(path);
        check(&d, &["offers"], &name)?;
        let mut offers = vec![];
        for (i, o) in list(d.get("offers")).iter().enumerate() {
            let w = format!("{name} offers[{i}]");
            check(o, &OFFER_KEYS, &w)?;
            for k in ["name", "bars", "state"] {
                if o.get(k).is_none() {
                    return Err(format!("{w}: missing {k}"));
                }
            }
            let state = o.get("state").unwrap().str();
            if !STATES.contains(&state.as_str()) {
                return Err(format!("{w}: state '{state}': use {}", STATES.join(", ")));
            }
            let mut opts = vec![];
            for (j, p) in list(o.get("options")).iter().enumerate() {
                check(p, &["n", "label", "commands"], &format!("{w} options[{j}]"))?;
                opts.push(OptionDef {
                    n: p.get("n").map(int_of).ok_or_else(|| "n".to_string())?,
                    label: s_or(p.get("label"), ""),
                    commands: list(p.get("commands")).iter().map(|c| c.str()).collect(),
                });
            }
            let oname = o.get("name").unwrap().str();
            offers.push(Offer {
                title: s_or(o.get("title"), &oname),
                name: oname,
                where_: s_or(o.get("where"), ""),
                bars: list(o.get("bars")),
                by: s_or(o.get("by"), ""),
                offered: s_or(o.get("offered"), ""),
                options: opts,
                state,
                picked: o.get("picked").map(int_of).unwrap_or(0),
                pick_time: s_or(o.get("pick_time"), ""),
                read: s_or(o.get("read"), ""),
            });
        }
        Ok(OptionsFile { path: path.to_path_buf(), offers })
    }

    pub fn open_offer(&self, name: &str) -> Option<usize> {
        self.offers.iter().position(|o| o.name == name && o.state == "open")
    }

    /// Add an offer; an open offer of the same name is replaced.
    pub fn put(&mut self, offer: Offer) -> Result<(), String> {
        if !name_ok(&offer.name) {
            return Err(format!("offer name '{}': use letters, digits, '_' and '-' only", offer.name));
        }
        self.offers.retain(|o| !(o.name == offer.name && o.state == "open"));
        self.offers.push(offer);
        Ok(())
    }

    pub fn remove(&mut self, name: &str) -> Result<Offer, String> {
        let Some(i) = self.open_offer(name) else {
            let have: Vec<&str> = self.offers.iter().filter(|x| x.state == "open").map(|x| x.name.as_str()).collect();
            return Err(format!("no open offer '{}'; open offers: {}", name, if have.is_empty() { "none".into() } else { have.join(", ") }));
        };
        Ok(self.offers.remove(i))
    }

    pub fn unread_picks(&self) -> Vec<usize> {
        (0..self.offers.len()).filter(|&i| self.offers[i].state != "open" && self.offers[i].read.is_empty()).collect()
    }

    pub fn dumps(&self) -> String {
        let s = |x: &str| val(&PyVal::Str(x.to_string()));
        let mut out = vec!["# Sound offers from the agent and your picks (docs/editor.md, part 6).".to_string()];
        for o in &self.offers {
            out.push(String::new());
            out.push("[[offers]]".into());
            out.push(format!("name = {}", s(&o.name)));
            out.push(format!("title = {}", s(&o.title)));
            out.push(format!("where = {}", s(&o.where_)));
            out.push(format!("bars = {}", val(&PyVal::List(o.bars.clone()))));
            out.push(format!("by = {}", s(&o.by)));
            out.push(format!("offered = {}", s(&o.offered)));
            out.push(format!("state = {}", s(&o.state)));
            if o.state == "picked" {
                out.push(format!("picked = {}", o.picked));
            }
            out.push(format!("pick_time = {}", s(&o.pick_time)));
            out.push(format!("read = {}", s(&o.read)));
            for p in &o.options {
                out.push(String::new());
                out.push("[[offers.options]]".into());
                out.push(format!("n = {}", p.n));
                out.push(format!("label = {}", s(&p.label)));
                if p.commands.is_empty() {
                    out.push("commands = []".into());
                } else {
                    let mut c = "commands = [\n".to_string();
                    for x in &p.commands {
                        c.push_str(&format!("  {},\n", s(x)));
                    }
                    c.push(']');
                    out.push(c);
                }
            }
        }
        out.join("\n") + "\n"
    }

    pub fn save(&self) -> Result<(), String> {
        write(&self.path, &self.dumps())
    }
}
