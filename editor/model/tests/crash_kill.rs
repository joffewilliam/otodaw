//! Forced kills while song commands run (T18 crash recovery).
//!
//! Runs the real `daw-rs` binary on a project song, one command per process, and kills most of
//! them at a random moment with TerminateProcess (`Child::kill`). After every run the song file
//! must read as a song, hold every command that finished (exit 0 before the kill), and every undo
//! step must read too. The next command must work, so a kill never leaves the song locked or
//! broken. `CRASH_SEED=<n>` repeats a run; `CRASH_RUNS=<n>` changes the count (default 200).

use music_model::song::Song;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn daw(dir: &Path, song: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_daw-rs"));
    c.arg(song).args(args).env("MUSIC_SETTINGS", dir.join("settings.toml")).stdout(Stdio::null()).stderr(Stdio::null()).stdin(Stdio::null());
    c
}

fn song_tracks(song: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(song).unwrap_or_else(|e| panic!("the song file can't be read: {e}"));
    let s = Song::loads(&text, Some(song)).unwrap_or_else(|e| panic!("the song file doesn't read as a song: {e}\n{text}"));
    s.tracks.iter().map(|t| t.name.clone()).collect()
}

fn check_history(history: &Path) {
    // every step that is listed reads: a step cut off mid-write is not listed
    for p in music_model::commands::step_files(history) {
        let text = music_model::commands::step_text(&p).unwrap_or_else(|e| panic!("undo step {} can't be read: {e}", p.display()));
        if let Some(text) = text {
            Song::loads(&text, None).unwrap_or_else(|e| panic!("undo step {} doesn't read: {e}", p.display()));
        }
    }
}

#[test]
fn killed_commands_never_break_the_song() {
    let dir: PathBuf = std::env::temp_dir().join(format!("crash-kill-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let project = dir.join("projects").join("crash");
    std::fs::create_dir_all(&project).unwrap();
    let posix = |p: &Path| p.to_string_lossy().replace('\\', "/");
    std::fs::write(
        dir.join("settings.toml"),
        format!(
            "tools = \"{}\"\nprojects = \"{}\"\nsong_folders = [\"{}\"]\nreports = \"{}\"\n",
            posix(&dir.join("tools")),
            posix(&dir.join("projects")),
            posix(&dir.join("songs")),
            posix(&dir.join("reports"))
        ),
    )
    .unwrap();
    let song = project.join("crash.song.toml");
    assert!(daw(&dir, &song, &["new", "bpm=140", "bars=8"]).status().unwrap().success());

    // how long one command takes, so the kills land before, during and after its write
    let mut times = vec![];
    for i in 0..5 {
        // timed from after the spawn: the kill wait starts there too
        let mut child = daw(&dir, &song, &["track", "add", &format!("warm{i}")]).spawn().unwrap();
        let t0 = Instant::now();
        assert!(child.wait().unwrap().success());
        times.push(t0.elapsed());
    }
    times.sort();
    let mut typical = times[2];

    let seed: u64 = std::env::var("CRASH_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or_else(|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() as u64 | 1
    });
    let runs: usize = std::env::var("CRASH_RUNS").ok().and_then(|s| s.parse().ok()).unwrap_or(200);
    eprintln!("crash_kill: seed {seed}, {runs} runs, one command takes about {} ms", typical.as_millis());
    let mut rng = Rng(seed);
    let mut done: Vec<String> = (0..5).map(|i| format!("warm{i}")).collect();
    let (mut killed, mut finished, mut applied_before_kill) = (0, 0, 0);
    // the usual time follows the machine's load: the middle of the last full runs. Under load the
    // first guess can be far off, so the test also runs on (up to three times as many runs) until
    // enough commands were killed to test anything.
    let mut recent: Vec<Duration> = times.clone();
    let mut i = 0;
    while i < runs || (killed <= runs / 3 && i < runs * 3) {
        let name = format!("t{i:04}");
        let mut child = daw(&dir, &song, &["track", "add", &name]).spawn().unwrap();
        let t0 = Instant::now();
        // a quarter run to the end; the rest are killed somewhere in 0..1.5x the usual time
        let wait = if rng.below(4) == 0 { None } else { Some(Duration::from_micros(rng.below(typical.as_micros() as u64 * 3 / 2))) };
        let ok = match wait {
            None => {
                let ok = child.wait().unwrap().success();
                recent.push(t0.elapsed());
                if recent.len() > 9 {
                    recent.remove(0);
                }
                let mut r = recent.clone();
                r.sort();
                typical = r[r.len() / 2];
                ok
            }
            Some(w) => {
                std::thread::sleep(w);
                match child.try_wait().unwrap() {
                    Some(st) => st.success(),
                    None => {
                        let _ = child.kill();
                        let _ = child.wait();
                        killed += 1;
                        false
                    }
                }
            }
        };
        let tracks = song_tracks(&song);
        if ok {
            finished += 1;
            done.push(name.clone());
        } else if tracks.contains(&name) {
            applied_before_kill += 1;
            done.push(name.clone()); // killed after its write: it stays, and must stay
        }
        for t in &done {
            assert!(tracks.contains(t), "run {i} (seed {seed}): finished command 'track add {t}' is missing from the song");
        }
        check_history(&project.join(".history"));
        i += 1;
    }
    // after all that, a plain command still works at once (no lock left behind)
    let t0 = Instant::now();
    assert!(daw(&dir, &song, &["track", "add", "after"]).status().unwrap().success());
    assert!(t0.elapsed() < Duration::from_secs(10), "the last command waited {:?} for a lock", t0.elapsed());
    assert!(song_tracks(&song).contains(&"after".to_string()));
    eprintln!("crash_kill: {i} runs, {killed} killed ({applied_before_kill} of them after their write), {finished} finished");
    assert!(killed > runs / 3, "too few kills ({killed}) to test anything; the timing guess is off");
    let _ = std::fs::remove_dir_all(&dir);
}
