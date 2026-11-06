//! Built samples from the Python tools, for the Rust renderer until the Rust sample editor
//! (`edits`) builds them: the Python bridge (`music_model::pybridge`) builds a sample, writes it as
//! a 32-bit float WAV in a scratch folder, and this reads it back. Nothing is rounded on the way,
//! so the renderer gets the samples the Python renderer would use.
//!
//! A built sample is kept for the life of the process while what it depends on stays as it is: the
//! song's sample definitions, tempo and key (the whole song for a `resample`, which renders
//! tracks).

use crate::measure::{ChromaKey, KeySource};
use crate::samples::{load_audio, slice_of, Built, SampleSource};
use music_model::pybridge::Py;
use music_model::seams::{SampleBuilder, SeamError};
use music_model::song::Song;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

fn msg(e: SeamError) -> String {
    match e {
        SeamError::User(m) | SeamError::Internal(m) => m,
    }
}

pub struct BridgeSamples {
    py: Py,
    dir: PathBuf,
    /// sample -> (stamp, built)
    whole: HashMap<String, (String, Arc<Built>)>,
    roots: HashMap<String, (String, Option<f64>)>,
    keys: HashMap<String, (String, ChromaKey)>,
    n: usize,
}

impl BridgeSamples {
    pub fn new(py: Py) -> BridgeSamples {
        let dir = std::env::temp_dir().join(format!("daw-rs-samples-{}", std::process::id()));
        BridgeSamples { py, dir, whole: HashMap::new(), roots: HashMap::new(), keys: HashMap::new(), n: 0 }
    }

    /// What a built sample depends on in `song`.
    fn stamp(song: &Song) -> String {
        let mut h = Sha256::new();
        let mut resamples = false;
        for (name, d) in &song.samples {
            h.update(format!("{name}\0{}\0{}\n", d.from, d.edits.join("\u{1}")));
            resamples |= d.edits.iter().any(|e| e.contains("resample"));
        }
        h.update(format!("{:?}\0{}\0{}", song.info.bpm.map(|b| b.v), song.info.key, song.info.bars));
        if resamples {
            h.update(song.dumps());
        }
        format!("{:x}", h.finalize())
    }

    fn built(&mut self, song: &Song, base: &str) -> Result<Arc<Built>, String> {
        let stamp = Self::stamp(song);
        if let Some((s, b)) = self.whole.get(base) {
            if *s == stamp {
                return Ok(b.clone());
            }
        }
        let info = self.py.build(song, base).map_err(msg)?;
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        self.n += 1;
        let file = self.dir.join(format!("{}_{base}.wav", self.n));
        let mut req = serde_json::Map::new();
        req.insert("name".into(), json!(base));
        req.insert("out".into(), json!(file.to_string_lossy()));
        self.py.0.borrow_mut().call("write_wav32", Some(song), req).map_err(msg)?;
        let data = load_audio(&file)?;
        let _ = std::fs::remove_file(&file);
        let b = Arc::new(Built { data: Arc::new(data), slices: info.slices });
        self.whole.insert(base.to_string(), (stamp, b.clone()));
        Ok(b)
    }
}

impl Drop for BridgeSamples {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl SampleSource for BridgeSamples {
    fn get(&mut self, song: &Song, name: &str) -> Result<Arc<Built>, String> {
        match name.split_once('.') {
            Some((base, i)) => {
                let whole = self.built(song, base)?;
                Ok(Arc::new(slice_of(&whole, name, i)?))
            }
            None => self.built(song, name),
        }
    }

    fn root(&mut self, song: &Song, name: &str) -> Result<Option<f64>, String> {
        let stamp = Self::stamp(song);
        if let Some((s, r)) = self.roots.get(name) {
            if *s == stamp {
                return Ok(*r);
            }
        }
        let r = self.py.root_midi(song, name).map_err(msg)?;
        self.roots.insert(name.to_string(), (stamp, r));
        Ok(r)
    }
}

impl KeySource for BridgeSamples {
    fn chroma_key(&mut self, song: &Song, name: &str) -> Result<ChromaKey, String> {
        let stamp = Self::stamp(song);
        if let Some((s, k)) = self.keys.get(name) {
            if *s == stamp {
                return Ok(k.clone());
            }
        }
        let k = self.py.chroma_key(song, name).map_err(msg)?;
        let k = ChromaKey { pc: k.pc, mode: k.mode, corr: k.corr };
        self.keys.insert(name.to_string(), (stamp, k.clone()));
        Ok(k)
    }
}
