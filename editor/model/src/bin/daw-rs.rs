//! `daw-rs`: the command line of the Rust song model, run like tools/music/daw/daw.py.
//!
//!     daw-rs <song> <command ...>     run one command
//!     daw-rs <song> -                 run commands from stdin, one per line
//!     daw-rs help [<command>]
//!
//! `--who <name>` (or `--who=<name>`) first names who runs the commands. Audio and the sample
//! library go through the Python tools (src/pybridge.rs) until the Rust engine takes over.

use music_model::commands::{help, run_batch, waiting_line, Env, Session};
use music_model::pybridge;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::rc::Rc;

fn main() {
    std::process::exit(run());
}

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

fn run() -> i32 {
    let mut argv: Vec<String> = std::env::args().skip(1).collect();
    let mut who: Option<String> = None;
    if argv.first().map(|a| a.starts_with("--who")).unwrap_or(false) {
        if argv[0].starts_with("--who=") {
            who = Some(argv.remove(0)[6..].to_string());
        } else if argv.len() > 1 {
            argv.remove(0);
            who = Some(argv.remove(0));
        } else {
            out("--who needs a name, like --who claude");
            return 2;
        }
    }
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
    let backends = Rc::new(RefCell::new(pybridge::backends(&env.music())));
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
        out(&format!("({} s)", music_model::py::f(t0.elapsed().as_secs_f64(), 1)));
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
