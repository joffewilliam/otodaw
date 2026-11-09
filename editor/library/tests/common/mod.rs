//! Shared by the tests that compare against the real Python index.
use std::path::{Path, PathBuf};

/// The sample folder a real Python index also covers, if a scan included one: the common parent
/// of every entry outside `libs`. Empty when the index holds only `libs`.
pub fn sample_folders_in<'a>(keys: impl Iterator<Item = &'a String>, libs: &Path) -> Vec<PathBuf> {
    let inside = format!("{}/", libs.to_string_lossy().replace('\\', "/"));
    let mut common: Option<Vec<&str>> = None;
    for key in keys.filter(|k| !k.starts_with(&inside)) {
        let parts: Vec<&str> = key.split('/').collect();
        let dir = &parts[..parts.len() - 1];
        common = Some(match common {
            None => dir.to_vec(),
            Some(c) => c.iter().zip(dir).take_while(|(a, b)| a == b).map(|(a, _)| *a).collect(),
        });
    }
    common.map(|c| vec![PathBuf::from(c.join("/"))]).unwrap_or_default()
}
