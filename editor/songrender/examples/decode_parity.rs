//! Compare how the Rust editor reads MP3 and AIFF sources with how the Python editor reads them
//! (`edit.load_audio`: soundfile, then resample_poly to 48 kHz). The Python side is written by
//! `tools/py_samples.py --decode <list> <out folder>`.
//!
//!     cargo run --release -p music-songrender --example decode_parity -- <out folder>
//!
//! `<out>/decode.json` lists [source, python wav]; each row shows frames and the null depth.

use songrender::compare::null_db;
use songrender::samples::load_audio;
use std::path::PathBuf;

fn main() {
    let out = PathBuf::from(std::env::args().nth(1).expect("usage: decode_parity <out folder>"));
    let list: Vec<(String, String)> = serde_json::from_str(&std::fs::read_to_string(out.join("decode.json")).unwrap()).unwrap();
    println!("| source | frames rust / py | null dB |");
    println!("|---|---|---|");
    for (src, py) in list {
        let name = PathBuf::from(&src).file_name().unwrap().to_string_lossy().to_string();
        let t = load_audio(&PathBuf::from(&py)).unwrap();
        match load_audio(&PathBuf::from(&src)) {
            Ok(o) => {
                let k = o.frames().min(t.frames());
                let n = null_db([&o.left()[..k], &o.right()[..k]], [&t.left()[..k], &t.right()[..k]]);
                println!("| {name} | {} / {} | {n:.0} |", o.frames(), t.frames());
            }
            Err(e) => println!("| {name} | error: {e} | |"),
        }
    }
}
