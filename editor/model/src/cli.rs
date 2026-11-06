//! The `daw-rs` command line, as a library function so more than one binary can run it with
//! different audio: `daw-rs` (audio and the library through the Python tools) and `daw-rs-rust`
//! (`editor/songrender`: renders and measures in Rust).
//!
//! ```text
//! daw-rs [--who <name>] [--engine python|rust] <song> <command ...>     one command
//! daw-rs [--who <name>] [--engine python|rust] <song> -                 commands from stdin
//! daw-rs help [<command>]
//! ```
//!
//! `run` takes the arguments after the program name and a function that makes the seams for the
//! chosen engine. It prints to stdout like `daw.py` and returns the exit code.

use crate::commands::{help, run_batch, waiting_line, Env, Session};
use crate::seams::Backends;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::rc::Rc;

/// Which side renders and measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    /// The Python tools, through `tools/music/daw/rs_bridge.py`.
    Python,
    /// The Rust renderer (`editor/songrender`).
    Rust,
}

impl Engine {
    pub fn parse(s: &str) -> Option<Engine> {
        match s {
            "python" => Some(Engine::Python),
            "rust" => Some(Engine::Rust),
            _ => None,
        }
    }
}

/// Makes the seams for an engine; an error is shown as `error: <text>`.
pub type MakeBackends<'a> = &'a dyn Fn(Engine, &Env) -> Result<Backends, String>;

fn out(text: &str) {
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(text.as_bytes());
    let _ = o.write_all(b"\n");
    let _ = o.flush();
}

/// stdin as text: UTF-8 (a BOM is dropped), else cp1252.
fn decode(raw: &[u8]) -> String {
    let raw = raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(raw);
    match std::str::from_utf8(raw) {
        Ok(t) => t.to_string(),
        Err(_) => raw.iter().map(|b| cp1252(*b)).collect(),
    }
}

fn cp1252(b: u8) -> char {
    const HI: [u32; 32] = [
        0x20AC, 0xFFFD, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0xFFFD, 0x017D, 0xFFFD,
        0xFFFD, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0xFFFD, 0x017E, 0x0178,
    ];
    if (0x80..0xA0).contains(&b) {
        char::from_u32(HI[(b - 0x80) as usize]).unwrap()
    } else {
        b as char
    }
}

/// The leading options of a command line.
#[derive(Debug, PartialEq)]
pub struct Options {
    pub who: Option<String>,
    pub engine: Option<Engine>,
    /// The arguments after the options.
    pub rest: Vec<String>,
}

/// Take `--who <name>` and `--engine <python|rust>` (or `--who=<name>`) off the front, in any order.
pub fn parse_options(mut argv: Vec<String>) -> Result<Options, String> {
    let (mut who, mut engine) = (None, None);
    loop {
        let Some(first) = argv.first().cloned() else { break };
        let (flag, inline) = match first.split_once('=') {
            Some((f, v)) if f == "--who" || f == "--engine" => (f.to_string(), Some(v.to_string())),
            _ if first == "--who" || first == "--engine" => (first.clone(), None),
            _ => break,
        };
        argv.remove(0);
        let value = match inline {
            Some(v) => v,
            None if !argv.is_empty() => argv.remove(0),
            None if flag == "--who" => return Err("--who needs a name, like --who claude".into()),
            None => return Err("--engine needs python or rust".into()),
        };
        if flag == "--who" {
            who = Some(value);
        } else {
            engine = Some(Engine::parse(&value).ok_or_else(|| format!("--engine {value}: use python or rust"))?);
        }
    }
    Ok(Options { who, engine, rest: argv })
}

/// Run `daw-rs` with `argv` (the arguments after the program name). `default_engine` is the engine
/// when `--engine` is not given. Returns the exit code.
pub fn run(argv: Vec<String>, default_engine: Engine, make: MakeBackends) -> i32 {
    let opts = match parse_options(argv) {
        Ok(o) => o,
        Err(e) => {
            out(&e);
            return 2;
        }
    };
    let (who, argv) = (opts.who, opts.rest);
    let engine = opts.engine.unwrap_or(default_engine);
    if argv.is_empty() || ["-h", "--help", "help"].contains(&argv[0].as_str()) {
        let rest: Vec<String> = if argv.first().map(|a| a == "help").unwrap_or(false) { argv[1..].to_vec() } else { vec![] };
        return match help(&rest) {
            Ok(lines) => {
                out(&lines.join("\n"));
                0
            }
            Err(e) => {
                out(&format!("error: {e}"));
                1
            }
        };
    }
    if argv.len() == 1 {
        out("give a command after the song, or - to read commands from stdin (help lists them)");
        return 2;
    }
    let env = match Env::load() {
        Ok(e) => Rc::new(e),
        Err(e) => {
            out(&format!("error: {e}"));
            return 1;
        }
    };
    let backends = match make(engine, &env) {
        Ok(b) => Rc::new(RefCell::new(b)),
        Err(e) => {
            out(&format!("error: {e}"));
            return 1;
        }
    };
    let path = env.song_path(&argv[0]);
    let mut s = match Session::new(&path, who.as_deref(), env.clone(), backends) {
        Ok(s) => s,
        Err(e) => {
            out(&format!("error: {e}"));
            return 1;
        }
    };
    if argv[1..] == ["-".to_string()] {
        let t0 = std::time::Instant::now();
        let mut raw = vec![];
        let _ = std::io::stdin().read_to_end(&mut raw);
        let text = decode(&raw);
        let text = text.trim_start_matches('\u{feff}');
        let (lines, ok) = run_batch(&mut s, text);
        out(&lines.join("\n"));
        out(&format!("({} s)", crate::py::f(t0.elapsed().as_secs_f64(), 1)));
        return if ok { 0 } else { 1 };
    }
    let toks: Vec<String> = argv[1..].to_vec();
    let code = match s.run(&toks) {
        Ok(lines) => {
            out(&lines.join("\n"));
            0
        }
        Err(e) => {
            out(&format!("error: {e}"));
            1
        }
    };
    if let Some(w) = waiting_line(&s) {
        out(&w);
    }
    code
}

/// `daw-rs` with the Python tools behind the seams. With `--engine rust` it runs `daw-rs-rust`
/// (the binary next to this one, unless `DAW_RS_RUST` names another) with the same arguments, on
/// the same stdin, and returns its exit code.
pub fn run_python(argv: Vec<String>) -> i32 {
    if let Ok(o) = parse_options(argv.clone()) {
        if o.engine == Some(Engine::Rust) {
            return forward_to_rust(&argv);
        }
    }
    run(argv, Engine::Python, &|engine, env| match engine {
        Engine::Python => Ok(crate::pybridge::backends(&env.music())),
        Engine::Rust => unreachable!("--engine rust is forwarded to daw-rs-rust"),
    })
}

fn forward_to_rust(argv: &[String]) -> i32 {
    let exe = match std::env::var_os("DAW_RS_RUST") {
        Some(p) if !p.is_empty() => std::path::PathBuf::from(p),
        _ => {
            let me = std::env::current_exe().unwrap_or_default();
            me.with_file_name(format!("daw-rs-rust{}", std::env::consts::EXE_SUFFIX))
        }
    };
    if !exe.is_file() {
        out(&format!("error: --engine rust needs {} (build it with: cargo build --release -p music-songrender)", exe.display()));
        return 1;
    }
    match std::process::Command::new(&exe).args(argv).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            out(&format!("error: could not run {}: {e}", exe.display()));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn options_come_off_the_front_in_any_order() {
        let o = parse_options(v(&["--engine", "rust", "--who=claude", "song", "render"])).unwrap();
        assert_eq!(o, Options { who: Some("claude".into()), engine: Some(Engine::Rust), rest: v(&["song", "render"]) });
        let o = parse_options(v(&["song", "--who", "x"])).unwrap();
        assert_eq!((o.who, o.engine, o.rest), (None, None, v(&["song", "--who", "x"])));
    }

    #[test]
    fn bad_options_say_what_is_wrong() {
        assert_eq!(parse_options(v(&["--who"])).unwrap_err(), "--who needs a name, like --who claude");
        assert_eq!(parse_options(v(&["--engine", "perl"])).unwrap_err(), "--engine perl: use python or rust");
        assert_eq!(parse_options(v(&["--engine"])).unwrap_err(), "--engine needs python or rust");
    }
}
