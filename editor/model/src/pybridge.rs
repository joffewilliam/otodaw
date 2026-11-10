//! The seams backed by the Python tools: one `tools/music/daw/rs_bridge.py` process per
//! `daw-rs` run, started on the first call that needs audio or the library, speaking one JSON
//! line per request. This is how `daw-rs` builds samples, renders and searches the library
//! until the Rust engine (`editor/engine`) implements the traits.
//!
//! The Python used is `DAW_RS_PYTHON` when set, else the music venv
//! (`tools/music/venv/Scripts/python.exe` in the repo or the folder above it), else `python`.

use crate::py::PyVal;
use crate::seams::*;
use crate::song::Song;
use indexmap::IndexMap;
use serde_json::{json, Value};
use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::rc::Rc;

struct Proc {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

/// One bridge process, shared by the three seams.
pub struct PyBridge {
    script: PathBuf,
    python: PathBuf,
    proc: Option<Proc>,
    /// Extra environment for the process (the app passes MUSIC_SETTINGS).
    env: Vec<(String, PathBuf)>,
    /// Where the process's stderr goes (None: this process's stderr).
    log: Option<PathBuf>,
}

impl Drop for PyBridge {
    fn drop(&mut self) {
        if let Some(mut p) = self.proc.take() {
            drop(p.stdin);
            let _ = p.child.wait();
        }
    }
}

fn find_python(music: &Path) -> PathBuf {
    if let Ok(p) = std::env::var("DAW_RS_PYTHON") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let rel = Path::new("venv").join("Scripts").join("python.exe");
    let mut cands = vec![music.join(&rel)];
    // a worktree or checkout inside a folder that holds the venv: <folder>/tools/music/venv
    for up in music.ancestors().skip(1) {
        cands.push(up.join("tools").join("music").join(&rel));
    }
    cands.into_iter().find(|c| c.is_file()).unwrap_or_else(|| PathBuf::from("python"))
}

/// JSON from the bridge -> PyVal, with {"__float__": "nan"|"inf"|"-inf"} back to floats.
fn val(v: &Value) -> PyVal {
    match v {
        Value::Object(o) if o.len() == 1 && o.contains_key("__float__") => PyVal::Float(match o["__float__"].as_str() {
            Some("inf") => f64::INFINITY,
            Some("-inf") => f64::NEG_INFINITY,
            _ => f64::NAN,
        }),
        Value::Array(a) => PyVal::List(a.iter().map(val).collect()),
        Value::Object(o) => PyVal::Dict(o.iter().map(|(k, x)| (k.clone(), val(x))).collect()),
        o => PyVal::from_json(o),
    }
}

fn f(v: &Value, k: &str) -> f64 {
    match val(&v[k]) {
        PyVal::Float(x) => x,
        x => x.as_num().unwrap_or(f64::NAN),
    }
}

impl PyBridge {
    /// `music` is the tools/music folder that holds daw/rs_bridge.py.
    pub fn new(music: &Path) -> PyBridge {
        PyBridge { script: music.join("daw").join("rs_bridge.py"), python: find_python(music), proc: None, env: vec![], log: None }
    }

    /// Use this Python instead of the one `new` found.
    pub fn with_python(mut self, python: &Path) -> PyBridge {
        self.python = python.to_path_buf();
        self
    }

    /// Set an environment variable for the process.
    pub fn with_env(mut self, key: &str, value: &Path) -> PyBridge {
        self.env.push((key.to_string(), value.to_path_buf()));
        self
    }

    /// Write the process's stderr to `log` (made new each start) instead of this process's.
    pub fn with_log(mut self, log: &Path) -> PyBridge {
        self.log = Some(log.to_path_buf());
        self
    }

    /// The Python it runs.
    pub fn python(&self) -> &Path {
        &self.python
    }

    /// The process is running (it starts on the first call that needs it).
    pub fn running(&mut self) -> bool {
        match self.proc.as_mut() {
            Some(p) => matches!(p.child.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// Start the process now instead of on the first call, so that call doesn't wait for it.
    pub fn warm(&mut self) -> SR<()> {
        self.start().map(|_| ())
    }

    fn start(&mut self) -> SR<&mut Proc> {
        if self.proc.is_none() {
            let err = match &self.log {
                Some(f) => {
                    if let Some(d) = f.parent() {
                        let _ = std::fs::create_dir_all(d);
                    }
                    std::fs::File::create(f).map(Stdio::from).unwrap_or_else(|_| Stdio::null())
                }
                None => Stdio::inherit(),
            };
            let mut cmd = Command::new(&self.python);
            cmd.arg(&self.script).env("PYTHONIOENCODING", "utf-8").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(err);
            for (k, v) in &self.env {
                cmd.env(k, v);
            }
            #[cfg(windows)]
            if self.log.is_some() {
                // the app: no console window; daw-rs keeps its console for the bridge's stderr
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            }
            let mut child = cmd
                .spawn()
                .map_err(|e| SeamError::Internal(format!("OSError: could not start {} {}: {e} (at pybridge.rs)", self.python.display(), self.script.display())))?;
            let stdin = child.stdin.take().unwrap();
            let stdout = BufReader::new(child.stdout.take().unwrap());
            self.proc = Some(Proc { child, stdin, stdout });
        }
        Ok(self.proc.as_mut().unwrap())
    }

    /// Send one request; -> the reply's result.
    pub fn call(&mut self, op: &str, song: Option<&Song>, mut req: serde_json::Map<String, Value>) -> SR<Value> {
        req.insert("op".into(), json!(op));
        if let Some(s) = song {
            req.insert("song".into(), json!(s.dumps()));
            req.insert("path".into(), json!(s.path.as_ref().map(|p| p.to_string_lossy().to_string()).unwrap_or_default()));
        }
        let line = Value::Object(req).to_string();
        let p = self.start()?;
        let sent = writeln!(p.stdin, "{line}").and_then(|_| p.stdin.flush());
        let mut reply = String::new();
        let got = sent.and_then(|_| p.stdout.read_line(&mut reply));
        if got.is_err() || reply.is_empty() {
            self.proc = None;
            return Err(SeamError::Internal(format!("BrokenPipeError: the Python bridge {} stopped (at pybridge.rs)", self.script.display())));
        }
        let v: Value = serde_json::from_str(&reply).map_err(|e| SeamError::Internal(format!("ValueError: bad bridge reply: {e} (at pybridge.rs)")))?;
        if let Some(kind) = v.get("err").and_then(|x| x.as_str()) {
            let msg = v.get("msg").and_then(|x| x.as_str()).unwrap_or("").to_string();
            return Err(if kind == "user" { SeamError::User(msg) } else { SeamError::Internal(msg) });
        }
        Ok(v.get("ok").cloned().unwrap_or(Value::Null))
    }
}

fn m(pairs: &[(&str, Value)]) -> serde_json::Map<String, Value> {
    pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
}

/// The three seams on one shared bridge.
#[derive(Clone)]
pub struct Py(pub Rc<RefCell<PyBridge>>);

impl Py {
    fn call(&self, op: &str, song: Option<&Song>, req: serde_json::Map<String, Value>) -> SR<Value> {
        self.0.borrow_mut().call(op, song, req)
    }
}

impl SampleBuilder for Py {
    fn build(&mut self, song: &Song, name: &str) -> SR<BuiltSample> {
        let v = self.call("build", Some(song), m(&[("name", json!(name))]))?;
        Ok(BuiltSample {
            sr: v["sr"].as_u64().unwrap_or(0) as u32,
            frames: v["frames"].as_u64().unwrap_or(0) as usize,
            peak_db: f(&v, "peak_db"),
            slices: v["slices"]
                .as_array()
                .map(|a| a.iter().map(|p| (p[0].as_u64().unwrap_or(0) as usize, p[1].as_u64().unwrap_or(0) as usize)).collect())
                .unwrap_or_default(),
            build_s: f(&v, "build_s"),
        })
    }
    fn root_midi(&mut self, song: &Song, name: &str) -> SR<Option<f64>> {
        let v = self.call("root_midi", Some(song), m(&[("name", json!(name))]))?;
        Ok(if v.is_null() { None } else { val(&v).as_num() })
    }
    fn chroma_key(&mut self, song: &Song, name: &str) -> SR<KeyRead> {
        let v = self.call("chroma_key", Some(song), m(&[("name", json!(name))]))?;
        Ok(KeyRead { pc: v["pc"].as_i64(), mode: v["mode"].as_str().unwrap_or("").to_string(), corr: f(&v, "corr") })
    }
    fn write_wav(&mut self, song: &Song, name: &str, path: &Path) -> SR<()> {
        self.call("write_wav", Some(song), m(&[("name", json!(name)), ("out", json!(path.to_string_lossy()))]))?;
        Ok(())
    }
    fn write_wav32(&mut self, song: &Song, name: &str, path: &Path) -> SR<()> {
        self.call("write_wav32", Some(song), m(&[("name", json!(name)), ("out", json!(path.to_string_lossy()))]))?;
        Ok(())
    }
}

impl Renderer for Py {
    fn render(&mut self, song: &Song, first: i64, last: i64, out: &Path, mp3: bool, stems: bool) -> SR<RenderReport> {
        let v = self.call(
            "render",
            Some(song),
            m(&[("first", json!(first)), ("last", json!(last)), ("out", json!(out.to_string_lossy())), ("mp3", json!(mp3)), ("stems", json!(stems))]),
        )?;
        Ok(RenderReport {
            audio_s: f(&v, "audio_s"),
            took_s: f(&v, "took_s"),
            premaster_lufs: f(&v, "premaster_lufs"),
            premaster_peak: f(&v, "premaster_peak"),
            master_gain_db: f(&v, "master_gain_db"),
            limiter_gr_db: f(&v, "limiter_gr_db"),
            clip_over_db: f(&v, "clip_over_db"),
            clipped_samples_pct: f(&v, "clipped_samples_pct"),
            target_lufs: f(&v, "target_lufs"),
            lufs: f(&v, "lufs"),
            true_peak: f(&v, "true_peak"),
            bars: v["bars"]
                .as_array()
                .map(|a| a.iter().map(|b| (b[0].as_i64().unwrap_or(0), val(&b[1]).as_num().unwrap_or(f64::NAN))).collect())
                .unwrap_or_default(),
        })
    }
    fn sounding(&mut self, song: &Song, first: i64, last: i64, floor_db: f64) -> SR<IndexMap<String, Vec<bool>>> {
        let v = self.call("sounding", Some(song), m(&[("first", json!(first)), ("last", json!(last)), ("floor_db", json!(floor_db))]))?;
        Ok(v.as_array()
            .map(|a| {
                a.iter()
                    .map(|r| (r[0].as_str().unwrap_or("").to_string(), r[1].as_array().map(|x| x.iter().map(|b| b.as_bool().unwrap_or(false)).collect()).unwrap_or_default()))
                    .collect()
            })
            .unwrap_or_default())
    }
    fn measure(&mut self, song: &Song, first: i64, last: i64) -> SR<Vec<String>> {
        let v = self.call("measure", Some(song), m(&[("first", json!(first)), ("last", json!(last))]))?;
        Ok(v.as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default())
    }
}

fn raw_json(v: &PyVal) -> Value {
    // NaN is legal for Python's json.loads but not for serde_json: keep it as a marker the bridge decodes
    match v {
        PyVal::Float(x) if !x.is_finite() => json!({"__float__": if x.is_nan() { "nan" } else if *x > 0.0 { "inf" } else { "-inf" }}),
        PyVal::List(l) => Value::Array(l.iter().map(raw_json).collect()),
        PyVal::Dict(d) => Value::Object(d.iter().map(|(k, x)| (k.clone(), raw_json(x))).collect()),
        o => o.to_json(),
    }
}

impl Library for Py {
    fn parse_query(&mut self, args: &[String]) -> SR<IndexMap<String, PyVal>> {
        let v = self.call("lib_parse_query", None, m(&[("args", json!(args))]))?;
        match val(&v) {
            PyVal::Dict(d) => Ok(d),
            _ => Ok(IndexMap::new()),
        }
    }
    fn search(&mut self, query: &IndexMap<String, PyVal>) -> SR<Found> {
        let q = Value::Object(query.iter().map(|(k, x)| (k.clone(), raw_json(x))).collect());
        let v = self.call("lib_search", None, m(&[("query", q)]))?;
        let PyVal::Dict(mut d) = val(&v) else { return Ok(Found::default()) };
        let rows = match d.shift_remove("rows") {
            Some(PyVal::List(l)) => l,
            _ => vec![],
        };
        let total = d.get("total").and_then(PyVal::as_num).map_or(rows.len(), |n| n.max(0.0) as usize);
        let unused = match d.get("unused") {
            Some(PyVal::List(l)) => l.iter().map(PyVal::str).collect(),
            _ => vec![],
        };
        Ok(Found { rows, total, unused })
    }
    fn table(&mut self, rows: &[PyVal], show_tune: bool) -> SR<String> {
        let r = Value::Array(rows.iter().map(raw_json).collect());
        let v = self.call("lib_table", None, m(&[("rows", r), ("show_tune", json!(show_tune))]))?;
        Ok(v.as_str().unwrap_or("").to_string())
    }
    fn get(&mut self, id: &str) -> SR<Option<PyVal>> {
        let v = self.call("lib_get", None, m(&[("id", json!(id))]))?;
        Ok(if v.is_null() { None } else { Some(val(&v)) })
    }
    fn ids(&mut self) -> SR<Vec<String>> {
        let v = self.call("lib_ids", None, serde_json::Map::new())?;
        Ok(v.as_array().map(|a| a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default())
    }
}

/// Backends for `daw-rs`: all three seams on one Python bridge.
pub fn backends(music: &Path) -> Backends {
    backends_on(Py(Rc::new(RefCell::new(PyBridge::new(music)))))
}

/// All three seams on one bridge the caller keeps a handle to (to start it early or check it).
pub fn backends_on(p: Py) -> Backends {
    Backends { samples: Box::new(p.clone()), render: Box::new(p.clone()), library: Box::new(p) }
}
