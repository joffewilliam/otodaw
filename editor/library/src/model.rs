//! Adapter from the shared index to the command model's library seam.
use crate::{Library, Query};
use indexmap::IndexMap;
use music_model::{py::{self, PyVal}, seams::{Library as LibrarySeam, SeamError, SR}};
use std::path::Path;

pub struct ModelLibrary(pub Library);
impl ModelLibrary {
    pub fn load(path: &Path) -> Result<Self, String> { Library::load(path).map(Self) }
}
fn value(v: &Option<String>) -> PyVal { v.as_ref().map(|s| PyVal::Str(s.clone())).unwrap_or(PyVal::None) }
fn record(r: &crate::Record) -> PyVal {
    let raw = r.raw.clone().unwrap_or_else(|| serde_json::to_value(r).expect("record serializes"));
    PyVal::from_json(&raw)
}
fn query(q: &IndexMap<String, PyVal>) -> Query {
    let s = |k: &str| q.get(k).filter(|x| !matches!(x, PyVal::None)).map(PyVal::str);
    let n = |k: &str| q.get(k).and_then(PyVal::as_num);
    let words = match q.get("words") {
        Some(PyVal::List(xs)) => xs.iter().map(PyVal::str).collect(),
        Some(PyVal::Str(s)) => s.split_whitespace().map(str::to_owned).collect(),
        _ => vec![],
    };
    Query { ty:s("type"), key:s("key"), bpm:s("bpm"), length_max:n("length_max"), length_min:n("length_min"), kind:s("kind"), pack:s("pack"), bright:s("bright"), words, limit:Some(n("limit").map(|v| v.max(0.0) as usize).unwrap_or(20)) }
}
impl LibrarySeam for ModelLibrary {
    fn parse_query(&mut self, args: &[String]) -> SR<IndexMap<String, PyVal>> {
        let q = crate::parse_cli_query(args).map_err(SeamError::User)?;
        let mut out = IndexMap::new();
        out.insert("type".into(), value(&q.ty));
        out.insert("words".into(), PyVal::List(q.words.into_iter().map(PyVal::Str).collect()));
        for (k,v) in [("key",q.key), ("bpm",q.bpm), ("kind",q.kind), ("pack",q.pack), ("bright",q.bright)] { if let Some(v)=v { out.insert(k.into(), PyVal::Str(v)); } }
        for (k,v) in [("length_max",q.length_max), ("length_min",q.length_min)] { if let Some(v)=v { out.insert(k.into(), PyVal::Float(v)); } }
        if let Some(v)=q.limit { out.insert("limit".into(), PyVal::Int(v as i64)); }
        Ok(out)
    }
    fn find(&mut self, q: &IndexMap<String, PyVal>) -> SR<Vec<PyVal>> {
        let hits=self.0.find(&query(q)).map_err(SeamError::User)?;
        Ok(hits.iter().map(|h| {
            let mut v=record(self.0.record(h));
            if let PyVal::Dict(ref mut m)=v {
                m.shift_remove("m");
                m.insert("score".into(), PyVal::Float(h.score));
                m.insert("tune".into(), h.tune.map(|v| PyVal::Int(v as i64)).unwrap_or(PyVal::None));
                m.insert("note".into(), PyVal::Str(h.note.clone()));
            }
            v
        }).collect())
    }
    fn get(&mut self, id: &str) -> SR<Option<PyVal>> { Ok(self.0.get(id).map(record)) }
    fn ids(&mut self) -> SR<Vec<String>> { Ok(self.0.records.iter().map(|r| r.id.clone()).collect()) }
    fn table(&mut self, rows: &[PyVal], show_tune: bool) -> SR<String> { table(rows, show_tune) }
}

fn table(rows: &[PyVal], show_tune: bool) -> SR<String> {
    if rows.is_empty() { return Ok("(no match)".into()); }
    let mut head: Vec<String> = ["id","kind","type","bpm","key","len","peak","hz","tags"].iter().map(|s| s.to_string()).collect();
    if show_tune { head.insert(5,"tune".into()); }
    let mut lines=vec![head];
    for row in rows {
        let PyVal::Dict(r)=row else { return Err(SeamError::User("invalid library record".into())); };
        let get=|k: &str| r.get(k).unwrap_or(&PyVal::None);
        let string=|k: &str| if get(k).truthy() { get(k).str() } else { "-".into() };
        let tags=|n:usize| match get("tags") { PyVal::List(xs)=>xs.iter().take(n).map(PyVal::str).collect::<Vec<_>>().join(" "), _=>String::new() };
        let kind=string("kind");
        let mut vals=if kind=="instrument" {
            vec![string("id"),"instr".into(),string("type"),"-".into(),"-".into(),"-".into(),"-".into(),"-".into(),format!("{} {} {}",get("engine").str(),get("range").str(),tags(3))]
        } else {
            let bpm=get("bpm").as_num().filter(|v| *v!=0.0).map(|v| format!("{}{}",py::g(v),if get("bpm_source").str()=="measured" {"*"}else{""})).unwrap_or_else(|| "-".into());
            let mut key=string("key");
            if get("key").truthy() && get("key_source").str().starts_with("measured") { key.push('*'); }
            if get("root_note").truthy() && kind=="one_shot" { key.push_str(&format!("({})",get("root_note").str())); }
            let number=|k: &str| get(k).as_num().unwrap_or(0.0);
            vec![string("id"),if kind=="loop"{"loop"}else{"shot"}.into(),string("type"),bpm,key,py::f(number("length_s"),2),py::f(number("peak_db")+0.0,1).replace("-0.0","0.0"),py::f(number("centroid_hz"),0),tags(4)]
        };
        if show_tune { let tune=if kind=="instrument" {"-".into()} else {get("tune").as_num().map(|n|format!("{:+}",n as i64)).unwrap_or_else(||"-".into())}; vals.insert(5,tune); }
        lines.push(vals);
    }
    let widths: Vec<usize>=(0..lines[0].len()).map(|i| lines.iter().map(|r| r[i].chars().count()).max().unwrap_or(0)).collect();
    let out=lines.iter().map(|r| r.iter().enumerate().map(|(i,s)| format!("{}{}",s," ".repeat(widths[i]-s.chars().count()))).collect::<Vec<_>>().join("  ")).collect::<Vec<_>>().join("\n");
    Ok(format!("{out}\n(* = measured, not from the name)"))
}
