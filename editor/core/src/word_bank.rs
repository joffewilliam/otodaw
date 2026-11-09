//! The word bank for the File menu and the agent guide. A private experiment: all of it is off
//! unless `<tools>/word_bank_venv` exists, and the installer doesn't create that folder. The work
//! is in `songrender::words`.

use crate::settings::Settings;
use music_model::seams::WordSource;
use songrender::words::Bank;
use std::path::PathBuf;

const START: &str = "<!-- word-bank -->";
const END: &str = "<!-- /word-bank -->";

pub fn available(s: &Settings) -> bool {
    s.tools.join("word_bank_venv").is_dir()
}

fn bank(s: &Settings) -> Result<Bank, String> {
    if !available(s) {
        return Err("Not available.".into());
    }
    Ok(Bank::new(&s.tools))
}

/// Queue audio files. Returns immediately after copying them; the work is in the background.
pub fn add_files(s: &Settings, files: &[PathBuf]) -> Result<Vec<String>, String> {
    let b = bank(s)?;
    let lines = b.add_files(files, false)?;
    b.kick();
    Ok(lines)
}

/// Queue a YouTube link.
pub fn add_link(s: &Settings, url: &str) -> Result<Vec<String>, String> {
    let b = bank(s)?;
    if !url.trim().to_ascii_lowercase().starts_with("http") {
        return Err("Use a YouTube video link.".into());
    }
    let lines = b.add_target(url, false)?;
    b.kick();
    Ok(lines)
}

/// Every source and its status; carries on with work a closed program left behind.
pub fn progress(s: &Settings) -> Vec<WordSource> {
    let Ok(b) = bank(s) else { return vec![] };
    b.kick();
    b.sources_now()
}

/// In `main`: true when this process was started to run the queue, and has.
pub fn worker_main(args: &[String]) -> bool {
    songrender::words::worker_main(args)
}

/// The agent guide without its word bank section.
pub fn strip_section(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(a) = rest.find(START) {
        out.push_str(&rest[..a]);
        match rest[a..].find(END) {
            Some(b) => rest = rest[a + b + END.len()..].trim_start_matches(['\r', '\n']),
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// The agent guide as these settings may show it.
pub fn visible_guide(s: &Settings, guide: String) -> String {
    if available(s) {
        guide
    } else {
        strip_section(&guide)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(tag: &str, venv: bool) -> (Settings, PathBuf) {
        let d = std::env::temp_dir().join(format!("wb_core_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        if venv {
            std::fs::create_dir_all(d.join("word_bank_venv")).unwrap();
        }
        let mut s = Settings::load_from(&d.join("none.toml"), &d).unwrap();
        s.tools = d.clone();
        (s, d)
    }

    #[test]
    fn words_section_comes_out_of_the_guide() {
        let g = "a\n\n<!-- word-bank -->\n## Word bank\nsecret\n<!-- /word-bank -->\n\nb\n";
        assert_eq!(strip_section(g), "a\n\nb\n");
        assert_eq!(strip_section("plain"), "plain");
        let (off, d) = settings("guide_off", false);
        assert!(!visible_guide(&off, g.to_string()).contains("secret"));
        let _ = std::fs::remove_dir_all(d);
        let (on, d) = settings("guide_on", true);
        assert!(visible_guide(&on, g.to_string()).contains("secret"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn words_app_calls_are_refused_without_the_python_folder() {
        let (s, d) = settings("off", false);
        assert!(!available(&s));
        assert_eq!(add_files(&s, &[d.join("a.wav")]).unwrap_err(), "Not available.");
        assert_eq!(add_link(&s, "https://youtu.be/BaW_jenozKc").unwrap_err(), "Not available.");
        assert!(progress(&s).is_empty());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn words_links_must_be_links_in_the_app() {
        let (s, d) = settings("link", true);
        assert!(add_link(&s, "C:/secret.mp3").is_err());
        assert!(add_link(&s, "https://example.com/watch?v=BaW_jenozKc").is_err());
        let _ = std::fs::remove_dir_all(d);
    }
}
