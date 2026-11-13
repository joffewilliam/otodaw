//! The built-in instruments of a song's tracks (`[plugins.<key>]` with `format = "builtin"`;
//! docs/instruments.md, "In songs") as engine devices: the synth with its preset, the drum
//! sampler with its pads, the sampler with its sample and slices, an instrument file with its
//! zones (`instfile.rs`), a generated instrument (`builtin::GENERATED`). The same device plays
//! live and offline.

use crate::samples::SampleSource;
use engine::Device;
use instruments::{DetectOptions, Drums, SampleBuf, Sampler, Synth, Zone};
use music_model::builtin;
use music_model::song::{PluginInst, Song};
use std::sync::Arc;

/// What sets a built-in device: the mapping keeps the playing device while this stays the same.
/// The samples' content keys are in it, so a changed sample rebuilds the device. The values are
/// not: a kept device takes changed values as set values (`Mapped::params`), so a held note
/// goes on sounding.
pub fn slot_key(song: &Song, p: &PluginInst, samples: &mut dyn SampleSource) -> String {
    let smp: Vec<String> = p
        .samples
        .iter()
        .map(|n| if n.is_empty() { String::new() } else { samples.content_key(song, n).unwrap_or_else(|e| format!("error {e}")) })
        .collect();
    // an instrument file: its definition, so a changed or newly installed one makes a new device;
    // an SFZ file the same
    let file = match (builtin::file_id(&p.id), music_model::sfz::path_of(&p.id)) {
        (Some(id), _) => music_model::instfile::library().get(id).map(|d| d.stamp.clone()).unwrap_or_else(|| "missing".into()),
        (None, Some(path)) => crate::sfz::stamp(path),
        (None, None) => String::new(),
    };
    format!("builtin:{}:{}:{}:{}{}", p.key, p.id, p.preset, smp.join(","), file)
}

fn buf(song: &Song, name: &str, samples: &mut dyn SampleSource, sr: f64) -> Result<(Arc<SampleBuf>, Vec<(usize, usize)>), String> {
    let b = samples.get(song, name)?;
    Ok((Arc::new(SampleBuf::from_audio(&b.data, sr)), b.slices.clone()))
}

/// The notes a built-in instrument is about to play and how it may read its audio: what an
/// instrument file needs to choose the zones it loads.
pub struct Plays<'a> {
    /// (key, velocity 0..1) of the track's notes.
    pub notes: &'a [(u8, f32)],
    /// An offline render: the audio is read before the device is returned.
    pub offline: bool,
}

/// A built-in device as the mapping takes it.
pub struct Made {
    pub device: Box<dyn Device>,
    /// An instrument file's zones, to ask for more of them later.
    pub zones: Option<Arc<crate::instfile::Zones>>,
    /// What to tell the user: files that can't be read, notes it has no samples for.
    pub notes: Vec<String>,
}

/// The device for built-in instrument `p` at sample rate `sr`, with its values set.
pub fn device(song: &Song, p: &PluginInst, samples: &mut dyn SampleSource, sr: f64) -> Result<Box<dyn Device>, String> {
    device_for(song, p, samples, sr, &Plays { notes: &[], offline: true }).map(|m| m.device)
}

/// `device`, for the notes it is about to play.
pub fn device_for(song: &Song, p: &PluginInst, samples: &mut dyn SampleSource, sr: f64, plays: &Plays<'_>) -> Result<Made, String> {
    let kind = builtin::kind_of(&p.id).ok_or_else(|| format!("'{}' is not a built-in instrument", p.id))?;
    let mut zones = None;
    let mut notes = vec![];
    let mut d: Box<dyn Device> = match kind {
        "synth" => Box::new(if p.preset.is_empty() { Synth::new() } else { Synth::preset(&p.preset).ok_or_else(|| format!("no synth preset '{}'", p.preset))? }),
        "drums" => {
            let mut d = Drums::new();
            for (i, n) in p.samples.iter().enumerate().take(builtin::PADS) {
                if !n.is_empty() {
                    d.set_pad(i, Some(buf(song, n, samples, sr)?.0));
                }
            }
            Box::new(d)
        }
        builtin::INSTRUMENT if music_model::sfz::path_of(&p.id).is_some() => {
            let path = music_model::sfz::path_of(&p.id).unwrap_or_default();
            let load = if plays.offline { crate::instfile::Load::Now(plays.notes) } else { crate::instfile::Load::Background(plays.notes) };
            let (s, z, problems) = crate::sfz::device(path, load)?;
            notes = problems;
            zones = Some(z);
            Box::new(s)
        }
        builtin::INSTRUMENT => {
            let lib = music_model::instfile::library();
            let def = lib.of_plugin(&p.id).ok_or("is not installed")?;
            let load = if plays.offline { crate::instfile::Load::Now(plays.notes) } else { crate::instfile::Load::Background(plays.notes) };
            let (s, z, problems) = crate::instfile::device(def, load);
            notes = problems;
            notes.extend(crate::instfile::outside(def, plays.notes));
            zones = Some(z);
            Box::new(s)
        }
        k if builtin::generated_kind(k).is_some() => instruments::generated::percussion_keys::make(k).ok_or_else(|| format!("no generated instrument '{k}'"))?,
        _ => {
            let mut s = Sampler::new();
            if let Some(n) = p.samples.first().filter(|n| !n.is_empty()) {
                let (b, slices) = buf(song, n, samples, sr)?;
                // a sample without a clear pitch plays at its own speed on middle C
                let root = samples.root(song, n)?.unwrap_or(60.0);
                s.set_zones(vec![Zone::new(b, root as f32)]);
                // slices: the sample's chop edit, or its transients
                if slices.len() > 1 && !n.contains('.') {
                    s.set_slice_points(slices.iter().map(|x| x.0).collect());
                    // the song's per-slice pitch, gain and reverse
                    if let Some(sd) = song.samples.get(n.as_str()) {
                        for x in &sd.slices {
                            if let Some(sl) = s.slice_mut(x.slice as usize) {
                                sl.pitch = x.pitch.v as f32;
                                sl.gain_db = x.gain_db.v as f32;
                                sl.reverse = x.reverse;
                            }
                        }
                    }
                } else {
                    s.detect_slices(&DetectOptions::default());
                }
            }
            Box::new(s)
        }
    };
    for q in &p.params {
        d.set_param(q.id, q.value.v);
    }
    Ok(Made { device: d, zones, notes })
}

// ------------------------------------------------- what a built-in instrument sounds like

/// How `sound` treats a kept measurement.
#[derive(Clone, Copy, PartialEq)]
pub enum Kept {
    /// Use it; measure only when there is none.
    Use,
    /// Only read it: measure nothing.
    Only,
    /// Measure again and keep the new result.
    Redo,
}

/// The measured sound of the built-in instrument with plugin id `id` (test notes played on it in
/// this process; the result is kept). None when `id` is not an instrument that loads by name:
/// the caller asks the plugin host. Some(Ok(None)): nothing is kept (`Kept::Only`).
pub fn sound(id: &str, kept: Kept) -> Option<Result<Option<music_model::seams::SoundFacts>, String>> {
    if let Some(g) = builtin::generated(id) {
        return Some(generated_sound(g, kept));
    }
    if music_model::sfz::path_of(id).is_some() {
        return Some(match kept {
            Kept::Only => Ok(None),
            _ => Err("an SFZ file's sound is not measured".into()),
        });
    }
    builtin::file_id(id)?;
    let lib = music_model::instfile::library();
    let Some(def) = lib.of_plugin(id) else {
        return Some(Err(format!("instrument '{id}' is not installed")));
    };
    Some(match kept {
        Kept::Use => crate::instfile::sound(def).map(Some),
        Kept::Only => Ok(crate::instfile::kept_sound(def)),
        Kept::Redo => crate::instfile::sound_again(def).map(Some),
    })
}

/// The id a generated instrument's measurement is kept under (`gen:marimba`).
fn generated_sound_id(g: &builtin::Generated) -> &str {
    g.id.trim_start_matches("builtin:")
}

/// A generated instrument with its default values, and the key its measurement is kept with: a
/// short note played on it now, so the kept measurement is redone when the code that makes its
/// sound changes.
fn generated_sound_key(g: &builtin::Generated) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    const FRAMES: usize = 256;
    let mut d = instruments::generated::percussion_keys::make(g.word).ok_or_else(|| format!("no generated instrument '{}'", g.word))?;
    d.prepare(crate::sound_test::RATE, FRAMES);
    d.reset();
    let (z, mut l, mut r) = (vec![0f32; FRAMES], vec![0f32; FRAMES], vec![0f32; FRAMES]);
    let on = [engine::Event::NoteOn { offset: 0, key: ((g.range.0 as u16 + g.range.1 as u16) / 2) as u8, velocity: 0.8, channel: 0, id: 1 }];
    let mut h = Sha256::new();
    h.update(g.id.as_bytes());
    h.update([g.range.0, g.range.1]);
    // a twentieth of a second
    for b in 0..10 {
        let t = engine::Transport { playing: true, frame: (b * FRAMES) as i64, sample_rate: crate::sound_test::RATE, bpm: 120.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
        d.process(engine::ProcessCtx { frames: FRAMES, input: [&z, &z], output: [&mut l, &mut r], sidechain: None, events: if b == 0 { &on } else { &[] }, automation: &[], transport: &t });
        for v in l.iter().chain(&r) {
            h.update(v.to_le_bytes());
        }
    }
    Ok(format!("{:x}", h.finalize())[..24].to_string())
}

/// The measured sound of a generated instrument at its default values: test notes on every key
/// of its range, the middle one described. Kept with the instrument files' measurements.
fn generated_sound(g: &builtin::Generated, kept: Kept) -> Result<Option<music_model::seams::SoundFacts>, String> {
    let (id, key) = (generated_sound_id(g), generated_sound_key(g)?);
    if kept != Kept::Redo {
        if let Some(f) = crate::instfile::kept_under(id, &key) {
            return Ok(Some(f));
        }
        if kept == Kept::Only {
            return Ok(None);
        }
    }
    let d = instruments::generated::percussion_keys::make(g.word).ok_or_else(|| format!("no generated instrument '{}'", g.word))?;
    let keys: Vec<u8> = (g.range.0..=g.range.1).collect();
    let held = keys.get(keys.len() / 2).copied();
    let mut f = crate::instfile::measure_device(d, keys, held, false)?;
    // the device sounds on every key; the instrument's keys are its range
    if f.sounds {
        f.low = f.low.max(g.range.0 as i64);
        f.high = f.high.min(g.range.1 as i64);
    }
    crate::instfile::keep_under(id, &key, &f);
    Ok(Some(f))
}

/// Drop the kept measurement of built-in instrument `id`. None when `id` is not one.
pub fn forget_sound(id: &str) -> Option<usize> {
    if let Some(g) = builtin::generated(id) {
        return Some(crate::instfile::forget_sound(generated_sound_id(g)) as usize);
    }
    if music_model::sfz::path_of(id).is_some() {
        return Some(0);
    }
    Some(crate::instfile::forget_sound(builtin::file_id(id)?) as usize)
}

/// What synth preset `name` measures as: test notes played on it in this process, the note that
/// is described on the key the preset is made for. The kept results are in the model
/// (`music_model::synth_sounds`), so a search does not play them again.
pub fn synth_preset_sound(name: &str) -> Result<music_model::seams::SoundFacts, String> {
    let info = instruments::synth::presets::info(name).ok_or_else(|| format!("no synth preset '{name}'"))?;
    let s = Synth::preset(name).ok_or_else(|| format!("no synth preset '{name}'"))?;
    // Not under key 48: the test's noise measure starts at 30 Hz and reads a part right at that
    // edge (a bass preset's low octave on key 36) as noise.
    let held = info.key.max(48);
    // the drum presets are hits: they don't sustain, however the test reads a very short one
    let mut f = crate::instfile::measure_device(Box::new(s), (24..=96).collect(), Some(held), info.group == "Drums")?;
    // The cents are not the sound test's: it reads a short note whose filter closes through it
    // as flat. `instruments/tests/synth_presets.rs` checks every preset is within 5 cents.
    f.off_cents = 0.0;
    Ok(f)
}
