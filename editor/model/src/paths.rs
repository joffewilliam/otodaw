//! Paths as Python's pathlib writes them (`D:\a\b`, no `\\?\`), and the code folder.

use std::path::{Path, PathBuf};

/// `Path(text)` as pathlib holds it: on Windows `/` becomes `\`, doubled separators and `.` parts go.
pub fn pyp(text: &str) -> PathBuf {
    if !cfg!(windows) {
        return PathBuf::from(text);
    }
    let t = text.replace('/', "\\");
    let (prefix, rest) = if t.starts_with("\\\\") {
        // UNC: \\server\share\...
        let parts: Vec<&str> = t[2..].splitn(3, '\\').collect();
        if parts.len() >= 2 {
            (format!("\\\\{}\\{}\\", parts[0], parts[1]), parts.get(2).copied().unwrap_or("").to_string())
        } else {
            (String::new(), t.clone())
        }
    } else if t.len() >= 2 && t.as_bytes()[1] == b':' {
        let drive = &t[..2];
        let rest = &t[2..];
        if rest.starts_with('\\') {
            (format!("{drive}\\"), rest.trim_start_matches('\\').to_string())
        } else {
            (drive.to_string(), rest.to_string())
        }
    } else if t.starts_with('\\') {
        ("\\".to_string(), t.trim_start_matches('\\').to_string())
    } else {
        (String::new(), t.clone())
    };
    let parts: Vec<&str> = rest.split('\\').filter(|p| !p.is_empty() && *p != ".").collect();
    let body = parts.join("\\");
    if prefix.is_empty() && body.is_empty() {
        return PathBuf::from(".");
    }
    PathBuf::from(format!("{prefix}{body}"))
}

/// Strip the `\\?\` prefix Windows puts on canonical paths.
pub fn plain(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(r) = s.strip_prefix("\\\\?\\UNC\\") {
        return PathBuf::from(format!("\\\\{r}"));
    }
    if let Some(r) = s.strip_prefix("\\\\?\\") {
        return PathBuf::from(r.to_string());
    }
    p.to_path_buf()
}

/// An absolute path with `..` folded (Path.resolve for a path that does not exist).
pub fn absolute(p: &Path) -> PathBuf {
    let full = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    let mut out = PathBuf::new();
    for c in full.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            o => out.push(o.as_os_str()),
        }
    }
    pyp(&out.to_string_lossy())
}

/// Path.resolve(): the real path when it exists, else the absolute path.
pub fn resolve(p: &Path) -> PathBuf {
    match std::fs::canonicalize(p) {
        Ok(c) => plain(&c),
        Err(_) => {
            // resolve the longest existing parent, keep the rest
            let a = absolute(p);
            let mut head = a.clone();
            let mut tail: Vec<std::ffi::OsString> = vec![];
            while !head.exists() {
                match head.file_name() {
                    Some(n) => tail.push(n.to_os_string()),
                    None => return a,
                }
                if !head.pop() {
                    return a;
                }
            }
            let mut r = std::fs::canonicalize(&head).map(|c| plain(&c)).unwrap_or(head);
            for n in tail.iter().rev() {
                r.push(n);
            }
            r
        }
    }
}

/// `path.as_posix()`.
pub fn posix(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

/// The code folder (the repository that holds tools/music): MUSIC_CODE, else the first folder
/// above this program or the current folder that has tools/music/daw, else the folder this crate
/// was built in.
pub fn code_dir() -> PathBuf {
    if let Ok(c) = std::env::var("MUSIC_CODE") {
        if !c.trim().is_empty() {
            return pyp(c.trim());
        }
    }
    let has = |d: &Path| d.join("tools").join("music").join("daw").join("commands.py").is_file() || installed_code(d);
    let mut starts: Vec<PathBuf> = vec![];
    if let Ok(e) = std::env::current_exe() {
        starts.push(e);
    }
    if let Ok(c) = std::env::current_dir() {
        starts.push(c);
    }
    for s in starts {
        let mut d = Some(s.as_path());
        while let Some(x) = d {
            if has(x) {
                return plain(&std::fs::canonicalize(x).unwrap_or(x.to_path_buf()));
            }
            d = x.parent();
        }
    }
    let built = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    plain(&std::fs::canonicalize(&built).unwrap_or(built))
}

/// An installed app's code folder: the install folder, which holds the recipes and the command
/// guide but none of the Python tools.
pub fn installed_code(d: &Path) -> bool {
    d.join("tools").join("music").join("framework").join("recipes").is_dir() && d.join("docs").join("guide").join("index.md").is_file()
}

/// Is `code` the folder of the running program (an installed app) rather than a checkout?
pub fn is_install(code: &Path) -> bool {
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf));
    match exe_dir {
        Some(d) => {
            let c = |p: &Path| plain(&std::fs::canonicalize(p).unwrap_or(p.to_path_buf()));
            c(&d) == c(code)
        }
        None => false,
    }
}

/// The reports folder when the settings name none: `<code>/reports/daw` in a checkout;
/// `%LOCALAPPDATA%/music-editor/reports` in an installed app, so nothing is written into the
/// install folder and uninstalling keeps it.
pub fn default_reports(code: &Path) -> PathBuf {
    if is_install(code) {
        let base = std::env::var("LOCALAPPDATA").ok().filter(|s| !s.is_empty()).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        return base.join("music-editor").join("reports");
    }
    code.join("reports").join("daw")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(windows)]
    fn pathlib_style() {
        assert_eq!(pyp("D:/a//b/./c.toml").to_string_lossy(), "D:\\a\\b\\c.toml");
        assert_eq!(pyp("songs/x").to_string_lossy(), "songs\\x");
        assert_eq!(plain(Path::new("\\\\?\\D:\\x")).to_string_lossy(), "D:\\x");
    }
}
