//! The outside programs a word bank job runs: yt-dlp, demucs and faster-whisper, all from the
//! bank's own Python environment. Tests use a fake `Runner`.

use super::link;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// CREATE_NO_WINDOW and BELOW_NORMAL_PRIORITY_CLASS.
pub const CREATE_NO_WINDOW_BELOW_NORMAL: u32 = 0x0800_0000 | 0x0000_4000;

/// The scripts travel in the program, so any build can run them; they are written beside the
/// Python that runs them. The text is the files in tools/music/word_bank.
const SCRIPTS: [(&str, &str); 3] = [
    ("transcribe.py", include_str!("../../../../tools/music/word_bank/transcribe.py")),
    ("separate.py", include_str!("../../../../tools/music/word_bank/separate.py")),
    ("to_mp3.py", include_str!("../../../../tools/music/word_bank/to_mp3.py")),
];

const FETCH_LIMIT: Duration = Duration::from_secs(30 * 60);
const SEPARATE_LIMIT: Duration = Duration::from_secs(3 * 60 * 60);
const TRANSCRIBE_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);

/// What a download left in the folder.
#[derive(Clone, Debug, PartialEq)]
pub struct Fetched {
    pub file: PathBuf,
    pub title: String,
}

/// The stages' work. Each returns a short error line.
pub trait Runner {
    /// Download a link's audio into `dir` as an MP3.
    fn fetch(&self, url: &str, dir: &Path) -> Result<Fetched, String>;
    /// Write `vocals.wav` and `no_vocals.wav` into `dir`.
    fn separate(&self, audio: &Path, dir: &Path) -> Result<(), String>;
    /// Write the word times of `audio` to `out`.
    fn transcribe(&self, audio: &Path, out: &Path) -> Result<(), String>;
}

/// The ffmpeg in the tools folder, if there is one.
pub fn find_ffmpeg(tools: &Path) -> Option<PathBuf> {
    let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    [tools.join(name), tools.join("ffmpeg").join(name), tools.join("ffmpeg").join("bin").join(name)].into_iter().find(|p| p.is_file())
}

/// The real programs, from `<tools>/word_bank_venv`.
pub struct PythonRunner {
    tools: PathBuf,
}

impl PythonRunner {
    pub fn new(tools: &Path) -> PythonRunner {
        PythonRunner { tools: tools.to_path_buf() }
    }

    fn python(&self) -> PathBuf {
        let venv = self.tools.join("word_bank_venv");
        if cfg!(windows) {
            venv.join("Scripts").join("python.exe")
        } else {
            venv.join("bin").join("python")
        }
    }

    /// Run the bank's Python on `args` in `dir` and wait, up to `limit`. `-I` keeps what is in the
    /// job's folder from being imported.
    fn run(&self, args: &[String], dir: &Path, limit: Duration) -> Result<(), String> {
        let err_file = dir.join("job_stderr.txt");
        let err = std::fs::File::create(&err_file).map_err(|e| e.to_string())?;
        let mut c = Command::new(self.python());
        c.arg("-I").args(args).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::from(err));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(CREATE_NO_WINDOW_BELOW_NORMAL);
        }
        let mut child = c.spawn().map_err(|e| format!("starting Python: {e}"))?;
        let t0 = Instant::now();
        let status = loop {
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(s) => break s,
                None if t0.elapsed() > limit => {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::remove_file(&err_file);
                    return Err("Took too long.".into());
                }
                None => std::thread::sleep(Duration::from_millis(200)),
            }
        };
        let text = String::from_utf8_lossy(&std::fs::read(&err_file).unwrap_or_default()).to_string();
        let _ = std::fs::remove_file(&err_file);
        if status.success() {
            return Ok(());
        }
        Err(short_error(&text))
    }

    /// The named script's path, written when missing or out of date.
    fn script(&self, name: &str) -> Result<String, String> {
        let (_, text) = SCRIPTS.iter().find(|(n, _)| *n == name).ok_or("no such script")?;
        let dir = self.tools.join("word_bank_venv").join("word_bank_scripts");
        let f = dir.join(name);
        if std::fs::read_to_string(&f).ok().as_deref() != Some(*text) {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            std::fs::write(&f, text).map_err(|e| e.to_string())?;
        }
        Ok(f.to_string_lossy().to_string())
    }
}

/// The last error line of a program's output, short. The fallback names the exit only.
pub(crate) fn short_error(stderr: &str) -> String {
    let line = stderr.lines().rev().find(|l| l.trim_start().starts_with("ERROR")).or_else(|| stderr.lines().rev().find(|l| !l.trim().is_empty())).unwrap_or("The program failed.");
    let line = line.trim().trim_start_matches("ERROR:").trim();
    line.chars().take(160).collect()
}

impl Runner for PythonRunner {
    fn fetch(&self, url: &str, dir: &Path) -> Result<Fetched, String> {
        let ffmpeg = find_ffmpeg(&self.tools);
        let mut args: Vec<String> = vec!["-m".into(), "yt_dlp".into()];
        args.extend(link::fetch_args(url, dir, ffmpeg.as_deref()));
        self.run(&args, dir, FETCH_LIMIT)?;
        let file = std::fs::read_dir(dir).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).find(|p| p.file_stem().is_some_and(|s| s == "download") && p.extension().is_some_and(|e| e != "part")).ok_or("No audio came back for that link.")?;
        let mp3 = dir.join("source.mp3");
        if file.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp3")) {
            std::fs::rename(&file, &mp3).map_err(|e| e.to_string())?;
        } else {
            self.run(&[self.script("to_mp3.py")?, file.to_string_lossy().to_string(), mp3.to_string_lossy().to_string()], dir, FETCH_LIMIT)?;
            let _ = std::fs::remove_file(&file);
        }
        let t = dir.join("title.txt");
        let title = std::fs::read_to_string(&t).unwrap_or_default().trim().to_string();
        let _ = std::fs::remove_file(&t);
        Ok(Fetched { file: mp3, title })
    }

    fn separate(&self, audio: &Path, dir: &Path) -> Result<(), String> {
        self.run(&[self.script("separate.py")?, audio.to_string_lossy().to_string(), dir.to_string_lossy().to_string()], dir, SEPARATE_LIMIT)
    }

    fn transcribe(&self, audio: &Path, out: &Path) -> Result<(), String> {
        let dir = out.parent().unwrap_or(Path::new("."));
        self.run(&[self.script("transcribe.py")?, audio.to_string_lossy().to_string(), out.to_string_lossy().to_string()], dir, TRANSCRIBE_LIMIT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_errors_are_short_and_take_the_error_line() {
        assert_eq!(short_error("noise\nERROR: Video unavailable\nmore"), "Video unavailable");
        assert_eq!(short_error(""), "The program failed.");
        assert!(short_error(&format!("ERROR: {}", "x".repeat(900))).len() <= 160);
    }
}
