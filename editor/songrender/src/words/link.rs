//! YouTube links for the word bank: which links are accepted and the yt-dlp command line.

use std::path::Path;

/// The video id of a YouTube link, or a plain error. Only http(s) on the YouTube hosts, and one
/// video per link.
pub fn video_id(url: &str) -> Result<String, String> {
    let bad = || "Use a YouTube video link.".to_string();
    let url = url.trim();
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad());
    }
    let lower = url.to_ascii_lowercase();
    let rest = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://")).ok_or_else(bad)?;
    let skip = url.len() - rest.len();
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let host = &rest[..end];
    if !["youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com", "youtu.be"].contains(&host) {
        return Err(bad());
    }
    let tail = &url[skip + end..];
    let (path, query) = match tail.split_once('?') {
        Some((p, q)) => (p, q.split('#').next().unwrap_or("")),
        None => (tail.split('#').next().unwrap_or(""), ""),
    };
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let id = if host == "youtu.be" {
        segments.first().map(|s| s.to_string())
    } else if segments.first() == Some(&"watch") {
        query.split('&').find_map(|kv| kv.strip_prefix("v=")).map(str::to_string)
    } else if segments.len() >= 2 && ["shorts", "embed", "live", "v"].contains(&segments[0]) {
        Some(segments[1].to_string())
    } else {
        None
    }
    .ok_or_else(bad)?;
    if id.len() != 11 || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(bad());
    }
    Ok(id)
}

/// The arguments after `python -I -m yt_dlp`. One video, no cookies, no sign-in and no config file;
/// the link comes after `--` so it can't be read as an option. Without ffmpeg yt-dlp keeps the
/// format it got and `to_mp3.py` makes the MP3.
pub fn fetch_args(url: &str, dir: &Path, ffmpeg: Option<&Path>) -> Vec<String> {
    let in_dir = |name: &str| dir.join(name).to_string_lossy().to_string();
    let mut a: Vec<String> = [
        "--ignore-config", "--no-cookies", "--no-cookies-from-browser", "--no-playlist", "--no-progress", "--no-warnings", "--encoding", "utf-8", "--js-runtimes", "node",
        "--match-filter", "!is_live", "-f", "bestaudio/best",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    a.extend(["--print-to-file".to_string(), "after_move:title".to_string(), in_dir("title.txt")]);
    a.extend(["-o".to_string(), in_dir("download.%(ext)s")]);
    if let Some(f) = ffmpeg {
        a.extend(["-x", "--audio-format", "mp3", "--audio-quality", "0", "--ffmpeg-location"].iter().map(|s| s.to_string()));
        a.push(f.to_string_lossy().to_string());
    }
    a.push("--".to_string());
    a.push(url.trim().to_string());
    a
}

/// A name for a folder from a title or file name: lower-case letters, digits, `_` and `-`, at most
/// 60 characters. May be empty.
pub fn slug(text: &str) -> String {
    let mut n: String = text.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    while n.contains("__") {
        n = n.replace("__", "_");
    }
    let n = n.trim_matches(['_', '-']).to_string();
    let n: String = n.chars().take(60).collect();
    let n = n.trim_matches(['_', '-']).to_string();
    // Windows keeps these names
    let up = n.to_ascii_uppercase();
    if ["CON", "PRN", "AUX", "NUL"].contains(&up.as_str()) || ((up.starts_with("COM") || up.starts_with("LPT")) && up.len() == 4) {
        return format!("{n}_");
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_links_accepted() {
        for u in [
            "https://www.youtube.com/watch?v=BaW_jenozKc",
            "http://youtube.com/watch?list=x&v=BaW_jenozKc&t=3",
            "https://m.youtube.com/watch?v=BaW_jenozKc#t=1",
            "https://music.youtube.com/watch?v=BaW_jenozKc",
            "https://youtu.be/BaW_jenozKc?si=abc",
            "https://www.youtube.com/shorts/BaW_jenozKc",
            "HTTPS://WWW.YOUTUBE.COM/watch?v=BaW_jenozKc",
        ] {
            assert_eq!(video_id(u).as_deref(), Ok("BaW_jenozKc"), "{u}");
        }
    }

    #[test]
    fn words_links_refused() {
        for u in [
            "ftp://youtube.com/watch?v=BaW_jenozKc",
            "https://youtube.com.evil.example/watch?v=BaW_jenozKc",
            "https://evil.example/youtube.com/watch?v=BaW_jenozKc",
            "https://notyoutube.com/watch?v=BaW_jenozKc",
            "https://user@youtube.com/watch?v=BaW_jenozKc",
            "https://www.youtube.com/playlist?list=PL123",
            "https://www.youtube.com/watch?v=short",
            "https://www.youtube.com/watch",
            "https://youtu.be/",
            "--exec=calc",
            "https://www.youtube.com/watch?v=BaW_jenozKc --exec calc",
        ] {
            assert!(video_id(u).is_err(), "{u}");
        }
    }

    #[test]
    fn words_download_arguments_are_safe() {
        let a = fetch_args("https://youtu.be/BaW_jenozKc", Path::new("D:/x"), None);
        let sep = a.iter().position(|s| s == "--").unwrap();
        assert_eq!(sep, a.len() - 2);
        assert_eq!(a[sep + 1], "https://youtu.be/BaW_jenozKc");
        assert!(a.contains(&"--no-playlist".to_string()));
        assert!(a.contains(&"--ignore-config".to_string()));
        assert!(!a.iter().any(|s| s == "--cookies" || s == "--cookies-from-browser" || s == "--username" || s == "--netrc"));
        assert!(!a.contains(&"-x".to_string()));
        let with = fetch_args("https://youtu.be/BaW_jenozKc", Path::new("D:/x"), Some(Path::new("D:/ff/ffmpeg.exe")));
        assert!(with.contains(&"-x".to_string()) && with.contains(&"D:/ff/ffmpeg.exe".to_string()));
    }

    #[test]
    fn words_names_are_safe_for_folders() {
        assert_eq!(slug("N.W.A - Dope (Remix) [Vocals]"), "n_w_a_-_dope_remix_vocals");
        assert_eq!(slug("..\\..//evil:name*?"), "evil_name");
        assert_eq!(slug("日本語"), "");
        assert_eq!(slug("CON"), "con_");
        assert_eq!(slug(&"a".repeat(200)).len(), 60);
    }
}
