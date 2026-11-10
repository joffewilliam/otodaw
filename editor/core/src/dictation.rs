//! Speech to text for the chat's microphone button. `start` opens the input and wakes the speech
//! model's process (tools/music/word_bank/dictate.py, in the word bank's Python), so the model
//! loads while you talk; `stop` closes the input and returns what was said. The process stays loaded
//! between presses and ends itself after ten idle minutes. Like the word bank it needs
//! `<tools>/word_bank_venv`, so it is off without it.

use crate::settings::Settings;
use recording::dictate::{self, Capture};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The script travels in the program, so any build can run it; it is written beside the Python.
const SCRIPT: &str = include_str!("../../../tools/music/word_bank/dictate.py");
/// A press shorter than this is a slip, not speech.
const MIN_SECONDS: f64 = 0.4;
/// A clip whose loudest sample is under this is a muted or wrong microphone.
const SILENT: f32 = 0.002;
/// How long one clip may take, the model's first load included.
const ANSWER_LIMIT: Duration = Duration::from_secs(180);
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn venv(s: &Settings) -> PathBuf {
    s.tools.join("word_bank_venv")
}

fn python(s: &Settings) -> PathBuf {
    if cfg!(windows) {
        venv(s).join("Scripts").join("python.exe")
    } else {
        venv(s).join("bin").join("python")
    }
}

/// True when the word bank's Python is there.
pub fn available(s: &Settings) -> bool {
    python(s).is_file()
}

/// The script's path, written when missing or out of date.
fn script(s: &Settings) -> Result<PathBuf, String> {
    let dir = venv(s).join("word_bank_scripts");
    let f = dir.join("dictate.py");
    if std::fs::read_to_string(&f).ok().as_deref() != Some(SCRIPT) {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(&f, SCRIPT).map_err(|e| e.to_string())?;
    }
    Ok(f)
}

fn work_folder() -> Result<PathBuf, String> {
    let d = crate::settings::cache_folder().join("dictation");
    std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
    Ok(d)
}

// ------------------------------------------------------------------ what the clip is

#[derive(Debug, PartialEq)]
enum Clip {
    Speech,
    TooShort,
    Silent,
}

fn judge(samples: &[f32]) -> Clip {
    if dictate::seconds(samples) < MIN_SECONDS {
        Clip::TooShort
    } else if dictate::peak(samples) < SILENT {
        Clip::Silent
    } else {
        Clip::Speech
    }
}

// ------------------------------------------------------------------ the speech process

#[derive(Debug, PartialEq)]
enum Reply {
    Ready,
    Text(String),
    Error(String),
}

/// One line of the script's output.
fn parse_reply(line: &str) -> Option<Reply> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if let Some(t) = v.get("text").and_then(|t| t.as_str()) {
        return Some(Reply::Text(t.to_string()));
    }
    if let Some(e) = v.get("error").and_then(|e| e.as_str()) {
        return Some(Reply::Error(e.to_string()));
    }
    v.get("ready").is_some().then_some(Reply::Ready)
}

/// The last error line of the script's stderr, short.
fn short_error(stderr: &str) -> String {
    let line = stderr.lines().rev().find(|l| l.trim_start().starts_with("ERROR")).or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty())).unwrap_or("Speech to text stopped.");
    line.trim().trim_start_matches("ERROR:").trim().chars().take(160).collect()
}

struct Server {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    stderr: PathBuf,
}

impl Server {
    fn spawn(s: &Settings) -> Result<Server, String> {
        Server::spawn_with(&python(s), &script(s)?)
    }

    fn spawn_with(python: &Path, script: &Path) -> Result<Server, String> {
        let stderr = work_folder()?.join("stderr.txt");
        let err = std::fs::File::create(&stderr).map_err(|e| e.to_string())?;
        let mut c = Command::new(python);
        c.arg("-I").arg(script).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::from(err));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = c.spawn().map_err(|e| format!("starting Python: {e}"))?;
        let stdin = child.stdin.take().ok_or("no input to the speech program")?;
        let out = child.stdout.take().ok_or("no output from the speech program")?;
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                if tx.send(l).is_err() {
                    break;
                }
            }
        });
        Ok(Server { child, stdin, lines, stderr })
    }

    fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    fn why(&self) -> String {
        short_error(&String::from_utf8_lossy(&std::fs::read(&self.stderr).unwrap_or_default()))
    }

    /// The text of the clip at `wav`. A clip that takes too long ends the process.
    fn ask(&mut self, wav: &Path) -> Result<String, String> {
        writeln!(self.stdin, "{}", wav.display()).and_then(|_| self.stdin.flush()).map_err(|_| self.why())?;
        let t0 = Instant::now();
        loop {
            let left = ANSWER_LIMIT.saturating_sub(t0.elapsed());
            match self.lines.recv_timeout(left) {
                Ok(l) => match parse_reply(&l) {
                    Some(Reply::Text(t)) => return Ok(t),
                    Some(Reply::Error(e)) => return Err(e),
                    _ => {}
                },
                Err(RecvTimeoutError::Timeout) => {
                    let _ = self.child.kill();
                    return Err("Took too long.".into());
                }
                Err(RecvTimeoutError::Disconnected) => return Err(self.why()),
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ------------------------------------------------------------------ the button's side

#[derive(Default)]
struct Inner {
    capture: Option<Capture>,
    server: Option<Server>,
}

/// What the app holds: one microphone press at a time.
#[derive(Clone, Default)]
pub struct Dictation(Arc<Mutex<Inner>>);

impl Dictation {
    /// Open the default input and wake the speech process. Does nothing when already listening.
    pub fn start(&self, s: &Settings) -> Result<(), String> {
        if !available(s) {
            return Err("Not available.".into());
        }
        let mut i = self.0.lock().unwrap();
        if i.capture.is_some() {
            return Ok(());
        }
        let capture = Capture::start(None)?;
        if !i.server.as_mut().is_some_and(Server::alive) {
            i.server = Some(Server::spawn(s)?);
        }
        i.capture = Some(capture);
        Ok(())
    }

    /// Close the input and return what was said: empty for a press too short to be speech.
    pub fn stop(&self) -> Result<String, String> {
        let mut i = self.0.lock().unwrap();
        let samples = i.capture.take().ok_or("Not listening.")?.finish();
        match judge(&samples) {
            Clip::TooShort => return Ok(String::new()),
            Clip::Silent => return Err("The microphone heard nothing.".into()),
            Clip::Speech => {}
        }
        let wav = work_folder()?.join("clip.wav");
        dictate::write_wav(&wav, &samples)?;
        let server = i.server.as_mut().ok_or("Speech to text is not running.")?;
        let r = server.ask(&wav);
        let _ = std::fs::remove_file(&wav);
        if !server.alive() {
            i.server = None;
        }
        r
    }

    /// Close the input and throw away what it heard.
    pub fn cancel(&self) {
        self.0.lock().unwrap().capture = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_is_speech_too_short_or_silent() {
        let n = dictate::RATE as usize;
        let loud = |len: usize| (0..len).map(|i| if i % 2 == 0 { 0.2 } else { -0.2 }).collect::<Vec<f32>>();
        assert_eq!(judge(&loud(n)), Clip::Speech);
        assert_eq!(judge(&loud(n / 10)), Clip::TooShort);
        assert_eq!(judge(&vec![0.0005; n]), Clip::Silent);
    }

    #[test]
    fn replies_are_read_from_the_scripts_lines() {
        assert_eq!(parse_reply(r#"{"ready": true}"#), Some(Reply::Ready));
        assert_eq!(parse_reply(r#"{"text": "kick on 1 and 3"}"#), Some(Reply::Text("kick on 1 and 3".into())));
        assert_eq!(parse_reply(r#"{"text": ""}"#), Some(Reply::Text(String::new())));
        assert_eq!(parse_reply(r#"{"error": "no such file"}"#), Some(Reply::Error("no such file".into())));
        assert_eq!(parse_reply("a warning from a library"), None);
    }

    #[test]
    fn the_error_is_the_scripts_last_error_line() {
        assert_eq!(short_error("noise\nERROR: model not found\n"), "model not found");
        assert_eq!(short_error("one\ntwo\n"), "two");
        assert_eq!(short_error(""), "Speech to text stopped.");
    }

    /// By hand: the real speech process on a real clip. Needs the word bank's Python and a mono
    /// 16 kHz WAV of speech:
    ///
    ///     DICTATE_TEST_WAV=clip.wav cargo test -p music-editor-core --lib dictation -- --ignored --nocapture
    ///
    /// `DICTATE_TEST_PYTHON` names the Python (default: the one in the tools folder of this machine's settings).
    #[test]
    #[ignore = "needs the word bank's Python and a clip; run it by hand"]
    fn the_speech_process_turns_a_clip_into_text() {
        let wav = PathBuf::from(std::env::var("DICTATE_TEST_WAV").expect("DICTATE_TEST_WAV: a mono 16 kHz WAV of speech"));
        let python = std::env::var("DICTATE_TEST_PYTHON").map(PathBuf::from).unwrap_or_else(|_| python(&Settings::load().expect("settings")));
        let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/music/word_bank/dictate.py");
        let mut server = Server::spawn_with(&python, &script).expect("start the speech process");
        for round in 0..2 {
            let t0 = Instant::now();
            let text = server.ask(&wav).expect("a transcript");
            println!("clip {round}: {text:?} in {:.1} s", t0.elapsed().as_secs_f32());
            assert!(!text.trim().is_empty());
        }
        assert!(server.ask(Path::new("missing.wav")).is_err(), "a missing file is an error, and the process stays up");
        assert!(server.alive());
    }
}
