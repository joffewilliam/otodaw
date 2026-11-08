//! The user's marks on library samples: the samples they starred and the tags they gave. They
//! belong to the user, not to a song or to the library index, so they are kept in a file of their
//! own beside the settings file (`sample-tags.json`) and survive a restart and a rescan of the
//! library. A sample is named by its library id.
//!
//! ```json
//! { "favourites": ["pack/kick_56"], "tags": { "pack/kick_56": ["punchy", "mine"] } }
//! ```

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const FILE_NAME: &str = "sample-tags.json";
/// The longest a user tag can be, in characters.
pub const TAG_MAX: usize = 32;

/// The file in a folder (the folder of the settings file).
pub fn file_in(dir: &Path) -> PathBuf {
    dir.join(FILE_NAME)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct UserLib {
    /// Library ids, in the order starred.
    pub favourites: Vec<String>,
    /// Library id -> its tags, sorted.
    pub tags: BTreeMap<String, Vec<String>>,
}

/// A tag as it is kept: lower case, one word (spaces become `-`). Empty or too long is refused.
pub fn clean_tag(t: &str) -> Result<String, String> {
    let words: Vec<&str> = t.split_whitespace().collect();
    let tag = words.join("-").to_lowercase();
    if tag.is_empty() {
        return Err("A tag needs a word.".into());
    }
    if tag.chars().count() > TAG_MAX {
        return Err(format!("A tag is at most {TAG_MAX} characters."));
    }
    if tag.contains(['=', '"', ',']) {
        return Err("A tag can't have =, a comma or a quote.".into());
    }
    Ok(tag)
}

impl UserLib {
    /// Read the file. A missing file is no marks; a file that doesn't read is an error, so a save
    /// never writes over the user's marks with a blank list.
    pub fn load(file: &Path) -> Result<UserLib, String> {
        let text = match std::fs::read_to_string(file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(UserLib::default()),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        let bad = |what: &str| format!("{}: {what}", file.display());
        let v: Value = serde_json::from_str(&text).map_err(|e| bad(&e.to_string()))?;
        let mut u = UserLib::default();
        if let Some(f) = v.get("favourites") {
            let a = f.as_array().ok_or_else(|| bad("favourites must be a list"))?;
            for x in a {
                let id = x.as_str().ok_or_else(|| bad("favourites holds sample ids"))?;
                if !u.favourites.iter().any(|i| i == id) {
                    u.favourites.push(id.to_string());
                }
            }
        }
        if let Some(t) = v.get("tags") {
            let o = t.as_object().ok_or_else(|| bad("tags must be an object"))?;
            for (id, list) in o {
                let a = list.as_array().ok_or_else(|| bad("each sample has a list of tags"))?;
                for x in a {
                    let tag = clean_tag(x.as_str().ok_or_else(|| bad("tags are words"))?).map_err(|e| bad(&e))?;
                    u.add_tag(id, &tag);
                }
            }
        }
        Ok(u)
    }

    /// Write the file (all at once, so a kill leaves the old file or the new one). Nothing to keep
    /// removes the file.
    pub fn save(&self, file: &Path) -> Result<(), String> {
        if self.favourites.is_empty() && self.tags.is_empty() {
            return match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("{}: {e}", file.display())),
                _ => Ok(()),
            };
        }
        if let Some(d) = file.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let v = json!({ "favourites": self.favourites, "tags": self.tags });
        let mut text = serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?;
        text.push('\n');
        crate::durable::write_beside(file, text.as_bytes())
    }

    pub fn is_favourite(&self, id: &str) -> bool {
        self.favourites.iter().any(|i| i == id)
    }

    /// Star or unstar. -> whether anything changed.
    pub fn set_favourite(&mut self, id: &str, on: bool) -> bool {
        let had = self.is_favourite(id);
        if on && !had {
            self.favourites.push(id.to_string());
        } else if !on && had {
            self.favourites.retain(|i| i != id);
        }
        had != on
    }

    pub fn tags_of(&self, id: &str) -> &[String] {
        self.tags.get(id).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn has_tag(&self, id: &str, tag: &str) -> bool {
        self.tags_of(id).iter().any(|t| t == tag)
    }

    /// Add a clean tag. -> whether anything changed.
    pub fn add_tag(&mut self, id: &str, tag: &str) -> bool {
        let list = self.tags.entry(id.to_string()).or_default();
        if list.iter().any(|t| t == tag) {
            return false;
        }
        list.push(tag.to_string());
        list.sort();
        true
    }

    /// Take a tag off. -> whether anything changed.
    pub fn remove_tag(&mut self, id: &str, tag: &str) -> bool {
        let Some(list) = self.tags.get_mut(id) else { return false };
        let n = list.len();
        list.retain(|t| t != tag);
        let changed = list.len() != n;
        if list.is_empty() {
            self.tags.remove(id);
        }
        changed
    }

    /// Every tag with the number of samples that have it, most used first, then by name.
    pub fn tag_counts(&self) -> Vec<(String, usize)> {
        let mut m: BTreeMap<&str, usize> = BTreeMap::new();
        for list in self.tags.values() {
            for t in list {
                *m.entry(t).or_default() += 1;
            }
        }
        let mut v: Vec<(String, usize)> = m.into_iter().map(|(t, n)| (t.to_string(), n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// The ids that have a tag, sorted.
    pub fn with_tag(&self, tag: &str) -> Vec<&str> {
        self.tags.iter().filter(|(_, l)| l.iter().any(|t| t == tag)).map(|(i, _)| i.as_str()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("userlib-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn tags_are_one_lower_case_word() {
        assert_eq!(clean_tag("  Punchy Kick ").unwrap(), "punchy-kick");
        assert!(clean_tag("   ").is_err());
        assert!(clean_tag("a=b").is_err());
        assert!(clean_tag(&"x".repeat(33)).is_err());
    }

    #[test]
    fn marks_survive_a_save_and_a_load() {
        let d = dir("round");
        let f = file_in(&d);
        assert_eq!(UserLib::load(&f).unwrap(), UserLib::default());
        let mut u = UserLib::default();
        assert!(u.set_favourite("p/a", true));
        assert!(!u.set_favourite("p/a", true));
        u.set_favourite("p/b", true);
        assert!(u.add_tag("p/a", "mine"));
        assert!(u.add_tag("p/a", "dark"));
        assert!(!u.add_tag("p/a", "dark"));
        u.add_tag("p/b", "mine");
        u.save(&f).unwrap();
        let back = UserLib::load(&f).unwrap();
        assert_eq!(back, u);
        assert_eq!(back.tags_of("p/a"), ["dark", "mine"]);
        assert_eq!(back.favourites, ["p/a", "p/b"]);
        assert_eq!(back.tag_counts(), [("mine".to_string(), 2), ("dark".to_string(), 1)]);
        assert_eq!(back.with_tag("mine"), ["p/a", "p/b"]);
        // taking everything off removes the file
        let mut u = back;
        assert!(u.remove_tag("p/a", "dark") && !u.remove_tag("p/a", "dark"));
        u.remove_tag("p/a", "mine");
        u.remove_tag("p/b", "mine");
        u.set_favourite("p/a", false);
        u.set_favourite("p/b", false);
        u.save(&f).unwrap();
        assert!(!f.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_that_does_not_read_is_an_error_not_blank() {
        let d = dir("bad");
        let f = file_in(&d);
        std::fs::write(&f, "{ not json").unwrap();
        assert!(UserLib::load(&f).is_err());
        std::fs::write(&f, r#"{"favourites": "x"}"#).unwrap();
        assert!(UserLib::load(&f).unwrap_err().contains("favourites must be a list"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
