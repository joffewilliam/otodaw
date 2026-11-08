//! The genre check on a WAV, like `python tools/music/framework/genre_check.py song.wav genre.toml [bpm]`
//! (to compare the Rust port with Python on the same audio).
//!
//!     cargo run --release -p music-songrender --example genre_check -- <song.wav> <genre.toml> [bpm]

use songrender::measure::genre::{run, Report};
use songrender::samples::load_audio;
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 2 {
        eprintln!("usage: genre_check <song.wav> <genre.toml> [bpm]");
        std::process::exit(2);
    }
    let audio = load_audio(Path::new(&a[0])).unwrap_or_else(|e| panic!("{e}"));
    let genre: toml::Value = toml::from_str(&std::fs::read_to_string(&a[1]).unwrap()).unwrap();
    let bpm = a.get(2).map(|b| b.parse::<f64>().unwrap());
    let mut rep = Report::default();
    run(&mut rep, [audio.left(), audio.right()], 48000.0, &genre, bpm, 0.0, 4.0, None);
    println!("{}", rep.text());
}
