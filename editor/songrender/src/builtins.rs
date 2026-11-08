//! The built-in instruments of a song's tracks (`[plugins.<key>]` with `format = "builtin"`;
//! docs/instruments.md, "In songs") as engine devices: the synth with its preset, the drum
//! sampler with its pads, the sampler with its sample and slices. The same device plays live
//! and offline.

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
    format!("builtin:{}:{}:{}:{}", p.key, p.id, p.preset, smp.join(","))
}

fn buf(song: &Song, name: &str, samples: &mut dyn SampleSource, sr: f64) -> Result<(Arc<SampleBuf>, Vec<(usize, usize)>), String> {
    let b = samples.get(song, name)?;
    Ok((Arc::new(SampleBuf::from_audio(&b.data, sr)), b.slices.clone()))
}

/// The device for built-in instrument `p` at sample rate `sr`, with its values set.
pub fn device(song: &Song, p: &PluginInst, samples: &mut dyn SampleSource, sr: f64) -> Result<Box<dyn Device>, String> {
    let kind = builtin::kind_of(&p.id).ok_or_else(|| format!("'{}' is not a built-in instrument", p.id))?;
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
    Ok(d)
}
