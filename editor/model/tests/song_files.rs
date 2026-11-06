//! Every song in tools/music/songs reads and writes back the way song.py writes it.
//!
//! Set PY_DUMPS to a folder of `song.py` dumps (`Song.load(p).dumps()`, written by
//! tools/music/daw/parity/dump_songs.py) to compare against Python; without it the test
//! compares against the files themselves, which song.py wrote.

use music_model::song::Song;
use std::path::PathBuf;

fn songs() -> Vec<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/music/songs");
    let mut v: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".song.toml"))
        .collect();
    v.sort();
    v
}

#[test]
fn songs_round_trip_like_python() {
    let dumps = std::env::var("PY_DUMPS").ok().map(PathBuf::from);
    let mut bad = vec![];
    let all = songs();
    assert!(!all.is_empty());
    for p in &all {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let song = Song::load(p).unwrap_or_else(|e| panic!("{name}: {e}"));
        let want = match &dumps {
            Some(d) => std::fs::read_to_string(d.join(&name)).unwrap(),
            None => std::fs::read_to_string(p).unwrap().replace("\r\n", "\n"),
        };
        let got = song.dumps();
        if got != want {
            let line = got.lines().zip(want.lines()).position(|(a, b)| a != b).unwrap_or(0);
            bad.push(format!(
                "{name}: first difference at line {}:\n  rust:   {:?}\n  python: {:?}",
                line + 1,
                got.lines().nth(line),
                want.lines().nth(line)
            ));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}
