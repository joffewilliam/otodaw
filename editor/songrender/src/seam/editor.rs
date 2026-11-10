//! The Rust sample editor (`edits::Editor`) behind the model's seams: one editor shared by the
//! `SampleBuilder` seam (the `sample`, `synth`, `clip`, `pattern`, `audition` commands) and the
//! renderer (`SampleSource` and the chroma key of `measure`), so a sample built for a command is
//! the sample the next render plays, from the same memory cache.

use crate::edits::Editor;
use crate::measure::{ChromaKey, KeySource};
use crate::samples::{Built, SampleSource};
use music_model::seams::{BuiltSample, KeyRead, SampleBuilder, SliceFacts, SR};
use music_model::song::Song;
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

/// One editor for every seam of a session.
#[derive(Clone)]
pub struct SharedEditor(pub Rc<RefCell<Editor>>);

impl SharedEditor {
    pub fn new(ed: Editor) -> SharedEditor {
        SharedEditor(Rc::new(RefCell::new(ed)))
    }
}

impl SampleBuilder for SharedEditor {
    fn build(&mut self, song: &Song, name: &str) -> SR<BuiltSample> {
        self.0.borrow_mut().build(song, name)
    }
    fn root_midi(&mut self, song: &Song, name: &str) -> SR<Option<f64>> {
        self.0.borrow_mut().root_midi(song, name)
    }
    fn chroma_key(&mut self, song: &Song, name: &str) -> SR<KeyRead> {
        SampleBuilder::chroma_key(&mut *self.0.borrow_mut(), song, name)
    }
    fn write_wav(&mut self, song: &Song, name: &str, path: &Path) -> SR<()> {
        self.0.borrow_mut().write_wav(song, name, path)
    }
    fn write_wav32(&mut self, song: &Song, name: &str, path: &Path) -> SR<()> {
        self.0.borrow_mut().write_wav32(song, name, path)
    }
    fn slice_facts(&mut self, song: &Song, name: &str) -> SR<Vec<SliceFacts>> {
        self.0.borrow_mut().slice_facts(song, name)
    }
    fn pitch_classes(&mut self, song: &Song, name: &str) -> SR<Option<music_model::theory::PitchRead>> {
        self.0.borrow_mut().pitch_classes(song, name)
    }
}

impl SampleSource for SharedEditor {
    fn get(&mut self, song: &Song, name: &str) -> Result<Arc<Built>, String> {
        self.0.borrow_mut().get(song, name)
    }
    fn root(&mut self, song: &Song, name: &str) -> Result<Option<f64>, String> {
        self.0.borrow_mut().root(song, name)
    }
    fn content_key(&mut self, song: &Song, name: &str) -> Result<String, String> {
        self.0.borrow_mut().content_key(song, name)
    }
}

impl KeySource for SharedEditor {
    fn chroma_key(&mut self, song: &Song, name: &str) -> Result<ChromaKey, String> {
        KeySource::chroma_key(&mut *self.0.borrow_mut(), song, name)
    }
}
