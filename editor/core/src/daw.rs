//! One run of the command layer (`music_model`, in this process) that starts and ends with the
//! call, for the app's rare changes: a new project, a rename, import, render and check. Hand
//! edits and the agent's tools use the warm sessions in `session.rs` instead. Every change to a
//! song file goes through the command layer, never straight to the file (docs/editor.md, part 1).

use crate::session::{model_settings, Audio};
use crate::settings::Settings;
use music_model::commands::{run_batch, Env, Session};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

/// What a run printed, and whether every command worked.
#[derive(Debug, Clone)]
pub struct Output {
    pub text: String,
    pub ok: bool,
}

impl Output {
    /// The first error line (`  error: ...` in a batch), or the last line.
    pub fn error_line(&self) -> String {
        error_line(&self.text.lines().collect::<Vec<_>>())
    }
}

/// The first `error:` line of a command's output without the `error:`, or its last line.
pub fn error_line<S: AsRef<str>>(lines: &[S]) -> String {
    if let Some(l) = lines.iter().map(|l| l.as_ref().trim_start()).find(|l| l.starts_with("error:")) {
        return l.trim_start_matches("error:").trim().to_string();
    }
    lines.last().map(|l| l.as_ref().trim().to_string()).unwrap_or_default()
}

/// Run `commands` (one per line) on `song` as `who`, as `daw.py --who <who> <song> -` does. The
/// Rust audio and library seams live for the duration of the call.
pub fn run(settings: &Settings, song: &Path, who: &str, commands: &str) -> Result<Output, String> {
    let file = crate::settings::settings_file();
    let make = Audio::rust(settings);
    let audio = make();
    let env = Rc::new(Env::new(model_settings(settings, &file)));
    let mut s = Session::new(song, Some(who), env, Rc::new(RefCell::new(audio.backends)))?;
    let (out, ok) = run_batch(&mut s, commands);
    Ok(Output { text: out.join("\n"), ok })
}

/// A value for a `key=value` token: quoted, since keys hold spaces ("F minor").
pub fn quote(v: &str) -> String {
    if !v.contains('"') {
        format!("\"{v}\"")
    } else {
        format!("'{v}'")
    }
}

/// The templates a new song can start from, as (name, factory): the factory ones, then the
/// user's (in the templates folder beside the settings file).
pub fn templates(settings: &Settings) -> Vec<(String, bool)> {
    templates_for(settings, &crate::settings::settings_file())
}

fn templates_for(settings: &Settings, file: &Path) -> Vec<(String, bool)> {
    use music_model::commands::templates::{factory_dir, list_in};
    let env = Env::new(model_settings(settings, file));
    let user = file.parent().map(|p| p.to_path_buf()).unwrap_or_default().join("templates");
    list_in(user, factory_dir(&env)).into_iter().map(|(n, _, f)| (n, f)).collect()
}

#[cfg(test)]
mod template_tests {
    use super::*;

    #[test]
    fn a_new_song_is_offered_the_factory_templates_and_the_users() {
        let d = std::env::temp_dir().join(format!("music-templates-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let code = d.join("code");
        std::fs::create_dir_all(code.join("tools/music/templates")).unwrap();
        std::fs::write(code.join("tools/music/templates/Factory one.template.toml"), "").unwrap();
        std::fs::create_dir_all(d.join("user/templates")).unwrap();
        std::fs::write(d.join("user/templates/Mine.template.toml"), "").unwrap();
        let file = d.join("user/settings.toml");
        let s = Settings::load_from(&file, &code).unwrap();
        let got = templates_for(&s, &file);
        assert!(got.contains(&("Factory one".to_string(), true)), "{got:?}");
        assert!(got.contains(&("Mine".to_string(), false)), "{got:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
