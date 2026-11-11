//! The notes each model is fitted against: which recording of a real instrument, and how the
//! model plays the same note. Used by `examples/measure_percussion_keys.rs` and by the tests
//! (which compare against stored numbers, not against the recordings).
//!
//! Velocities: the loud recording of a note is velocity 1; a softer one gets the velocity whose
//! level (velocity squared) matches how much quieter its peak is.

use engine::{Device, Event, ProcessCtx, Transport};

pub struct Case {
    pub instrument: &'static str,
    pub label: &'static str,
    /// Path of the recording under the reference library folder.
    pub recording: String,
    /// The key the model plays.
    pub note: u8,
    /// A pitched note (mode frequencies are shown as ratios to the key's frequency).
    pub pitched: bool,
    pub velocity: f32,
    /// Seconds the key is held and seconds rendered.
    pub hold: f64,
    pub seconds: f64,
    /// For the measurement: how many modes, the lowest frequency, and how far apart two modes
    /// must be (a ratio).
    pub max_modes: usize,
    pub min_hz: f64,
    pub apart: f64,
}

fn bar(instrument: &'static str, label: &'static str, recording: String, note: u8, velocity: f32, seconds: f64) -> Case {
    Case { instrument, label, recording, note, pitched: true, velocity, hold: seconds, seconds, max_modes: 4, min_hz: 0.0, apart: 1.15 }
}

fn drum(label: &'static str, recording: String, note: u8, velocity: f32, seconds: f64, max_modes: usize, min_hz: f64) -> Case {
    Case { instrument: "drum kit", label, recording, note, pitched: false, velocity, hold: 0.1, seconds, max_modes, min_hz, apart: 1.04 }
}

const MARIMBA: &str = "VCSL/Idiophones/Struck Idiophones/Marimba/";
const XYLO: &str = "VCSL/Idiophones/Struck Idiophones/Xylophone/Medium Mallets/";
const VIBES: &str = "VCSL/Idiophones/Struck Idiophones/Vibraphone/Soft Mallets/";

/// Every reference note. The recordings name their notes an octave lower than MIDI does (their
/// "C4" sounds 523 Hz), so the keys here are 12 above the file names.
pub fn cases() -> Vec<Case> {
    let m = |f: &str| format!("{MARIMBA}{f}");
    let x = |f: &str| format!("{XYLO}{f}");
    let v = |f: &str| format!("{VIBES}{f}");
    let rusty = |f: &str| format!("libs/big_rusty_drums/Samples/{f}");
    let rhodes = |f: &str| format!("libs/discordgm_rhodes/005-Electric Piano 1/{f}");
    let organ = |f: &str| format!("libs/freepats_organ/DrawbarOrganEmulation-SFZ-20190712/samples/{f}");
    let cow = |f: &str| format!("VCSL/Idiophones/Struck Idiophones/Cowbells/{f}");
    let mut out = vec![
        bar("marimba", "low soft", m("Marimba_hit_Outrigger_C2_med_01.wav"), 48, 0.33, 6.0),
        bar("marimba", "low loud", m("Marimba_hit_Outrigger_C2_loud_01.wav"), 48, 1.0, 6.0),
        bar("marimba", "middle soft", m("Marimba_hit_Outrigger_C4_soft_01.wav"), 72, 0.23, 3.0),
        bar("marimba", "middle loud", m("Marimba_hit_Outrigger_C4_loud_01.wav"), 72, 1.0, 3.0),
        bar("marimba", "high soft", m("Marimba_hit_Outrigger_C6_med_01.wav"), 96, 0.37, 1.5),
        bar("marimba", "high loud", m("Marimba_hit_Outrigger_C6_loud_01.wav"), 96, 1.0, 1.5),
        bar("xylophone", "low soft", x("Xylo_Medium_G3_pp_01_far.wav"), 67, 0.32, 3.0),
        bar("xylophone", "low loud", x("Xylo_Medium_G3_ff_01_far.wav"), 67, 1.0, 3.0),
        bar("xylophone", "middle soft", x("Xylo_Medium_C5_pp_01_far.wav"), 84, 0.34, 1.8),
        bar("xylophone", "middle loud", x("Xylo_Medium_C5_ff_01_far.wav"), 84, 1.0, 1.8),
        bar("xylophone", "high soft", x("Xylo_Medium_C7_pp_01_far.wav"), 108, 0.35, 0.9),
        bar("xylophone", "high loud", x("Xylo_Medium_C7_ff_01_far.wav"), 108, 1.0, 0.9),
        // the two lowest bars of this instrument have almost no fundamental in the recording
        // (their tubes look shut), so the low reference is the C above them
        bar("vibraphone", "low soft", v("Vibes_soft_C3_v1_rr2_Main.wav"), 60, 0.65, 10.0),
        bar("vibraphone", "low loud", v("Vibes_soft_C3_v2_rr1_Main.wav"), 60, 1.0, 10.0),
        bar("vibraphone", "middle soft", v("Vibes_soft_B3_v1_rr1_Main.wav"), 71, 0.4, 12.0),
        bar("vibraphone", "middle loud", v("Vibes_soft_B3_v2_rr1_Main.wav"), 71, 1.0, 12.0),
        bar("vibraphone", "high soft", v("Vibes_soft_E5_v1_rr1_Main.wav"), 88, 0.24, 5.5),
        bar("vibraphone", "high loud", v("Vibes_soft_E5_v2_rr1_Main.wav"), 88, 1.0, 5.5),
        Case { instrument: "cowbell", label: "soft", recording: cow("Cowbell1_Normal_v2_rr1_Mid.wav"), note: 60, pitched: false, velocity: 0.43, hold: 0.1, seconds: 0.95, max_modes: 8, min_hz: 150.0, apart: 1.04 },
        Case { instrument: "cowbell", label: "loud", recording: cow("Cowbell1_Normal_v3_rr1_Mid.wav"), note: 60, pitched: false, velocity: 1.0, hold: 0.1, seconds: 0.95, max_modes: 8, min_hz: 150.0, apart: 1.04 },
        drum("kick soft", rusty("kick_24/kick/kick/k_vl3_rr1.flac"), 36, 0.39, 1.7, 5, 25.0),
        drum("kick loud", rusty("kick_24/kick/kick/k_vl13_rr1.flac"), 36, 1.0, 1.7, 5, 25.0),
        drum("snare soft", rusty("snare_14/center/oh/sn_center_vl3_rr1.flac"), 38, 0.44, 1.9, 6, 100.0),
        drum("snare loud", rusty("snare_14/center/oh/sn_center_vl9_rr1.flac"), 38, 1.0, 1.9, 6, 100.0),
        drum("closed hi-hat soft", rusty("hihat_14/cl/oh/ht_cl_vl2_rr1.flac"), 42, 0.56, 1.2, 6, 200.0),
        drum("closed hi-hat loud", rusty("hihat_14/cl/oh/ht_cl_vl6_rr1.flac"), 42, 1.0, 1.2, 6, 200.0),
        drum("open hi-hat soft", rusty("hihat_14/open/oh/ht_open_vl2_rr1.flac"), 46, 0.59, 9.0, 6, 200.0),
        drum("open hi-hat loud", rusty("hihat_14/open/oh/ht_open_vl6_rr1.flac"), 46, 1.0, 9.0, 6, 200.0),
        drum("tom soft", rusty("tom_14/center/cl/t14_vl2_rr1.flac"), 45, 0.51, 2.5, 5, 50.0),
        drum("tom loud", rusty("tom_14/center/cl/t14_vl6_rr1.flac"), 45, 1.0, 2.5, 5, 50.0),
        drum("crash soft", rusty("crash_17/cr/oh/cr_vl2_rr1.flac"), 49, 0.5, 12.0, 6, 200.0),
        drum("crash loud", rusty("crash_17/cr/oh/cr_vl5_rr1.flac"), 49, 1.0, 12.0, 6, 200.0),
    ];
    // the tine piano library has one dynamic a note (a medium stroke)
    for (label, file, note, seconds) in [("low", "A_040__E2_3.wav", 40u8, 5.0), ("middle", "A_062__D4_3.wav", 62, 5.0), ("high", "A_086__D6_4.wav", 86, 3.5)] {
        out.push(Case { instrument: "tine electric piano", label, recording: rhodes(file), note, pitched: true, velocity: 0.7, hold: seconds, seconds, max_modes: 8, min_hz: 0.0, apart: 1.15 });
    }
    // the organ library is a recording of an organ emulation with a turning speaker, one registration
    for (label, file, note) in [("low", "C2.wav", 36u8), ("middle", "C4.wav", 60), ("high", "C6.wav", 84)] {
        out.push(Case { instrument: "drawbar organ", label, recording: organ(file), note, pitched: true, velocity: 0.8, hold: 3.0, seconds: 3.0, max_modes: 9, min_hz: 0.0, apart: 1.04 });
    }
    for c in &mut out {
        if c.pitched && c.min_hz == 0.0 {
            c.min_hz = 0.7 * crate::util::key_hz(c.note as f64) * if c.instrument == "drawbar organ" { 0.5 } else { 1.0 };
        }
    }
    out
}

/// The instrument set up the way the reference recording was made: no motor, no speaker, one
/// channel.
pub fn reference_device(instrument: &str) -> Option<Box<dyn Device>> {
    let mut d = super::make(instrument)?;
    let ids: Vec<(String, u32)> = d.params().iter().map(|p| (p.name.clone(), p.id)).collect();
    let mut set = |name: &str, v: f64| {
        if let Some((_, id)) = ids.iter().find(|(n, _)| n == name) {
            d.set_param(*id, v);
        }
    };
    set("Stereo width", 0.0);
    set("Motor speed", 0.0);
    set("Tremolo depth", 0.0);
    set("Rotary speaker", 0.0);
    if instrument == "drawbar organ" {
        // the nearest drawbar setting to the one the reference recording was made with
        set("Drive", 0.0);
        for (name, v) in super::organ::DRAWBAR_NAMES.iter().zip([6.0, 8.0, 4.0, 3.0, 1.0, 0.0, 0.0, 0.0, 4.0]) {
            set(name, v);
        }
    }
    Some(d)
}

/// Play one note on a device: mono samples at `sr`.
pub fn play(d: &mut dyn Device, note: u8, velocity: f32, hold: f64, seconds: f64, sr: f64) -> Vec<f32> {
    let block = 256;
    d.prepare(sr, block);
    let frames = (seconds * sr) as usize;
    let off_at = ((hold * sr) as usize).min(frames.saturating_sub(1));
    let t = Transport { playing: true, frame: 0, sample_rate: sr, bpm: 120.0, beat: 0.0, bar: 0, bar_start_beat: 0.0, sig_num: 4, sig_den: 4, loop_range: None, pieces: Default::default() };
    let z = vec![0f32; block];
    let (mut l, mut r) = (vec![0f32; block], vec![0f32; block]);
    let mut out = Vec::with_capacity(frames);
    let mut done = 0;
    while done < frames {
        let n = block.min(frames - done);
        let mut ev: Vec<Event> = vec![];
        if done == 0 {
            ev.push(Event::NoteOn { offset: 0, key: note, velocity, channel: 0, id: 1 });
        }
        if off_at >= done && off_at < done + n && hold < seconds {
            ev.push(Event::NoteOff { offset: (off_at - done) as u32, key: note, channel: 0, id: 1, velocity: 0.0 });
        }
        ev.sort_by_key(|e| (e.offset(), e.rank()));
        d.process(ProcessCtx { frames: n, input: [&z[..n], &z[..n]], output: [&mut l[..n], &mut r[..n]], sidechain: None, events: &ev, automation: &[], transport: &t });
        out.extend(l[..n].iter().zip(&r[..n]).map(|(a, b)| 0.5 * (a + b)));
        done += n;
    }
    out
}

/// The model's version of a reference note.
pub fn render_case(c: &Case, sr: f64) -> Vec<f32> {
    match reference_device(c.instrument) {
        Some(mut d) => play(d.as_mut(), c.note, c.velocity, c.hold, c.seconds, sr),
        None => vec![0.0; (c.seconds * sr) as usize],
    }
}
