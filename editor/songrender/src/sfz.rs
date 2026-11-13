//! SFZ files as engine devices (docs/sfz.md): the regions `music_model::sfz` reads, played by the
//! sampler in SFZ mode (`instruments::Sampler::sfz`). The audio is read as an instrument file's is
//! (`instfile.rs`): before an offline render the zones its notes play, in live play on a thread
//! of its own, and files two zones share are one copy.

use crate::instfile::{attach, Load, Zones};
use instruments::sampler::{p, SfzLoop, SfzTrigger, SfzZone, ZoneEnv};
use instruments::{Later, Sampler, Zone};
use music_model::instfile::{Def, Envelope, Kind, ZoneDef};
use music_model::sfz::{LoopMode, Region, Sfz, Trigger};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// The SFZ file at `path` as an instrument definition: what the audio loading needs (each
/// region's file, keys and velocities). Its zones are in the regions' order.
fn def_of(sfz: &Sfz) -> Def {
    Def {
        id: format!("sfz_{}", sfz.stamp),
        name: sfz.name.clone(),
        family: "sfz".into(),
        programs: vec![],
        words: vec![],
        kind: Kind::Pitched,
        range: sfz.range(),
        licence: String::new(),
        credit: String::new(),
        gain_db: 0.0,
        loop_crossfade_ms: 0.0,
        envelope: Envelope { attack_ms: 0.0, decay_ms: 0.0, sustain: 1.0, release_ms: 0.0 },
        zones: sfz
            .regions
            .iter()
            .map(|r| ZoneDef {
                file: r.sample.to_string_lossy().to_string(),
                root: r.root,
                keys: r.keys,
                vel: r.vel,
                rr: 1,
                tune: r.tune,
                gain_db: r.gain_db,
                loop_frames: None,
                one_shot: false,
                choke: 0,
            })
            .collect(),
        key_names: BTreeMap::new(),
        sound: None,
        dir: sfz.path.parent().map(Path::to_path_buf).unwrap_or_default(),
        stamp: sfz.stamp.clone(),
    }
}

/// The player's zone for region `r`, its audio coming through `later`.
fn zone_of(r: &Region, z: &ZoneDef, later: Arc<Later>) -> Zone {
    let (lo, hi) = z.vel_share();
    let mut zone = Zone::later(later, r.root as f32).keys(r.keys.0, r.keys.1).vels(lo, hi);
    zone.tune_cents = r.tune as f32;
    zone.gain_db = r.gain_db as f32;
    zone.loop_frames = r.loop_frames.map(|(a, b)| (a as usize, b as usize));
    let ms = |s: f64| (s * 1000.0) as f32;
    zone.sfz = Some(Box::new(SfzZone {
        trigger: match r.trigger {
            Trigger::Attack => SfzTrigger::Attack,
            Trigger::Release => SfzTrigger::Release,
            Trigger::First => SfzTrigger::First,
            Trigger::Legato => SfzTrigger::Legato,
        },
        seq: r.seq,
        rand: (r.rand.0 as f32, r.rand.1 as f32),
        offset: r.offset as usize,
        end: r.end.map(|e| e as usize),
        env: ZoneEnv {
            delay_ms: ms(r.ampeg.delay + r.delay),
            attack_ms: ms(r.ampeg.attack),
            hold_ms: ms(r.ampeg.hold),
            decay_ms: ms(r.ampeg.decay),
            sustain: (r.ampeg.sustain / 100.0) as f32,
            release_ms: ms(r.ampeg.release),
        },
        vel_track: (r.amp_veltrack / 100.0) as f32,
        pan: (r.pan / 100.0) as f32,
        keytrack: (r.keytrack / 100.0) as f32,
        loop_mode: r.loop_mode.map(|m| match m {
            LoopMode::NoLoop => SfzLoop::NoLoop,
            LoopMode::OneShot => SfzLoop::OneShot,
            LoopMode::Continuous => SfzLoop::Continuous,
            LoopMode::Sustain => SfzLoop::Sustain,
        }),
        rt_decay: r.rt_decay as f32,
        group: r.group,
        off_by: r.off_by,
        sw_last: r.sw_last,
        reverse: r.reverse,
    }));
    zone
}

/// The SFZ file's stamp: changes when it, a file it includes, or the set of its samples that are
/// there changes. "missing" when it can't be read.
pub fn stamp(path: &str) -> String {
    match music_model::sfz::load(Path::new(path)) {
        Ok(s) => format!("{}{}", s.stamp, s.missing.as_ref().map(|m| m.0).unwrap_or(0)),
        Err(_) => "missing".into(),
    }
}

/// The player for the SFZ file at `path`, its audio read as `load` says. Second: the zones, to
/// ask for more (`Zones::want`). Third: what to tell the user (opcodes it leaves out, missing
/// samples, files that could not be read).
pub fn device(path: &str, load: Load<'_>) -> Result<(Sampler, Arc<Zones>, Vec<String>), String> {
    let sfz = music_model::sfz::load(Path::new(path))?;
    let def = Arc::new(def_of(&sfz));
    let mut s = Sampler::sfz();
    // an SFZ loop has no crossfade unless the file asks for one (loop_crossfade isn't read)
    s.set_own(p::XFADE, 0.0);
    if let Some(k) = sfz.keyswitch {
        s.set_keyswitch(k.lo, k.hi, k.default);
    }
    let (zones, problems) = attach(&def, load, &mut s, |i, later| zone_of(&sfz.regions[i], &def.zones[i], later));
    let mut notes = sfz.notes();
    notes.extend(problems);
    Ok((s, zones, notes))
}
