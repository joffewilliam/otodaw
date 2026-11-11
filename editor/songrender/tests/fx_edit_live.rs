//! A built-in effect edited while the song plays makes no click, by measurement: the song text is
//! mapped with the real mapping (`map_song`, the same `Ids` from edit to edit, as the live player
//! keeps them) and played through the engine's real-time path in 256-frame blocks.
//!
//! - A changed value (a gain, a cutoff, a reverb's wet) keeps the device: the value is set on the
//!   playing device, which smooths it, and a reverb's tail rings on.
//! - Bypass on or off keeps the device and crossfades with the dry signal.
//! - A change a playing device can't take (the filter's kind, a compressor's lookahead, an effect
//!   added or removed) builds a new device, and the engine crossfades.

use engine::clip::AudioData;
use engine::graph::{DeviceId, DeviceSource};
use engine::{AudioSide, Engine, EngineConfig};
use music_model::song::Song;
use songrender::mapping::{map_song, Ids, MapOptions, Mapped};
use songrender::samples::{Built, SampleSource};
use std::sync::Arc;

const SR: f64 = 48000.0;
const BLOCK: usize = 256;
/// The edit is handed in here; the switch lands on bar 2.
const EDIT: usize = 48128;
const BAR2: usize = 96000;

struct Mem(Arc<Built>);
impl SampleSource for Mem {
    fn get(&mut self, _: &Song, _: &str) -> Result<Arc<Built>, String> {
        Ok(self.0.clone())
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(Some(60.0))
    }
}

fn built(x: Vec<f32>) -> Arc<Built> {
    Arc::new(Built { data: Arc::new(AudioData::stereo(x.clone(), x)), slices: vec![] })
}
fn one() -> Arc<Built> {
    built(vec![1.0; 20 * 48000])
}
fn cosine() -> Vec<f32> {
    (0..20 * 48000).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 100.0 * i as f64 / SR).cos()) as f32).collect()
}

/// One track `t` with the effects `fx` (TOML list items), playing sample `k` over bars 1 to 8.
fn song(fx: &str) -> Song {
    let text = format!(
        "[song]\nname = \"t\"\ngenre = \"riddim\"\nbpm = 120.0\nkey = \"C minor\"\nbars = 8\n\n[samples.k]\nfrom = \"k.wav\"\n\n[[tracks]]\nname = \"t\"\nfx = [{fx}]\n\n[[clips]]\ntrack = \"t\"\nbars = [1, 8]\nsample = \"k\"\nfade_in_ms = 0.0\n"
    );
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}\n{text}"))
}

struct Played {
    out: Vec<f32>,
    /// The track's inserts after the edit: (device id, built new).
    after: Vec<(u64, bool)>,
    before: Vec<u64>,
    set: usize,
    /// The latency of track `t`'s inserts before and after the edit.
    lat: (u32, u32),
}

/// Play `a`, hand in `b` at `EDIT`; the left channel of 3 s.
fn edit(src: &Arc<Built>, a: &str, b: &str) -> Played {
    edit_songs(src, song(a), Some(song(b)))
}

/// Play `first`, hand in `second` at `EDIT` (none: no edit); the left channel of 3 s.
fn edit_songs(src: &Arc<Built>, first: Song, second: Option<Song>) -> Played {
    let opts = MapOptions { sample_rate: SR, max_block: BLOCK, origin: 0, solo: vec![], offline: false };
    let mut ids = Ids::new();
    let mut mem = Mem(src.clone());
    let (mut eng, mut audio): (Engine, AudioSide) = Engine::new(EngineConfig { sample_rate: SR, block: BLOCK, threads: 0 });
    let inserts = |m: &Mapped| -> Vec<(u64, bool)> {
        let n = m.spec.nodes.iter().find(|n| n.id == m.nodes["t"]).unwrap();
        n.inserts.iter().map(|s| (s.id.0, !matches!(s.device, DeviceSource::Keep))).collect()
    };
    let playing = |m: &Mapped| -> Vec<DeviceId> {
        let n = m.spec.nodes.iter().find(|n| n.id == m.nodes["t"]).unwrap();
        n.inserts.iter().filter(|s| !s.bypass).map(|s| s.id).collect()
    };
    let latency = |eng: &Engine, ids: &[DeviceId]| ids.iter().map(|&d| eng.device_latency(d).unwrap()).sum::<u32>();
    let m = map_song(&first, &mut ids, &mut mem, &opts, &|_| false).unwrap();
    let before = inserts(&m).iter().map(|x| x.0).collect();
    let on = playing(&m);
    eng.submit(m.spec).unwrap();
    let mut lat = (latency(&eng, &on), 0);
    eng.play();
    let mut after = vec![];
    let mut set = 0;
    let frames = 3 * 48000;
    let mut l = vec![0f32; frames];
    let mut r = vec![0f32; frames];
    let mut done = 0;
    while done < frames {
        if let (EDIT, Some(second)) = (done, second.as_ref()) {
            let m = {
                let keep = |id| eng.has_device(id);
                map_song(second, &mut ids, &mut mem, &opts, &keep).unwrap()
            };
            after = inserts(&m);
            let on = playing(&m);
            eng.submit(m.spec).unwrap();
            lat.1 = latency(&eng, &on);
            set = m.params.len();
            for (d, id, v) in m.params {
                eng.set_param(d, id, v);
            }
        }
        let n = BLOCK.min(frames - done);
        audio.process(&mut l[done..done + n], &mut r[done..done + n]);
        done += n;
        eng.poll();
    }
    assert!(eng.settled());
    Played { out: l, after, before, set, lat }
}

fn max_step(x: &[f32]) -> f32 {
    x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0, f32::max)
}

fn rms_db(x: &[f32]) -> f64 {
    10.0 * (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len() as f64).max(1e-300).log10()
}

#[test]
fn a_changed_value_goes_to_the_playing_device() {
    let p = edit(&one(), "\"gain -12dB\"", "\"gain -6dB\"");
    assert_eq!(p.after, vec![(p.before[0], false)], "the device is kept");
    assert_eq!(p.set, 1, "one value is set on it");
    // -12 dB to -6 dB is 0.25 of gain: no frame takes more than a hundredth of that
    let step = max_step(&p.out[40000..]);
    assert!(step < 0.0025, "largest step {step}");
    assert!((p.out[EDIT - 1] - 0.251_188_64).abs() < 1e-5);
    assert!((p.out[BAR2] - 0.501_187_2).abs() < 1e-4, "at -6 dB before the next bar: {}", p.out[BAR2]);

    // a filter's cutoff, on a tone: the step stays the tone's own
    let tone = cosine();
    let natural = max_step(&tone[..48000]);
    let p = edit(&built(tone), "\"filter lp cutoff=8000Hz\"", "\"filter lp cutoff=300Hz\"");
    assert_eq!(p.after, vec![(p.before[0], false)]);
    let step = max_step(&p.out[40000..]);
    assert!(step < 1.1 * natural, "largest step {step}, the tone's own {natural}");
}

#[test]
fn a_reverb_tail_rings_on_when_a_value_changes() {
    // the sound stops 20 ms before the bar line the graph switches on: the tail rings across it
    let burst: Vec<f32> = cosine().iter().enumerate().map(|(i, v)| if i < 95_000 { *v } else { 0.0 }).collect();
    let p = edit(&built(burst), "\"reverb size=80% wet=50%\"", "\"reverb size=80% wet=45%\"");
    assert_eq!(p.after, vec![(p.before[0], false)]);
    assert_eq!(p.set, 1);
    let (c, d) = (rms_db(&p.out[BAR2 - 480..BAR2]), rms_db(&p.out[BAR2..BAR2 + 480]));
    assert!(c > -40.0 && (c - d).abs() < 1.0, "tail {c:.1} dB in the 10 ms before the bar line, {d:.1} dB in the 10 ms after");
    assert!(max_step(&p.out[95_500..]) < 0.01, "largest step in the tail {}", max_step(&p.out[95_500..]));
}

#[test]
fn bypass_keeps_the_device_and_crossfades() {
    // 0.75 of gain over the 5 ms crossfade
    let limit = 1.05 * 0.75 / 240.0;
    let p = edit(&one(), "\"gain -12dB\"", "\"gain -12dB bypass\"");
    assert_eq!(p.after, vec![(p.before[0], false)]);
    assert!(max_step(&p.out[40000..]) < limit, "bypass on: {}", max_step(&p.out[40000..]));
    assert!((p.out[BAR2 - 1] - 0.251_188_64).abs() < 1e-5 && (p.out[BAR2 + 300] - 1.0).abs() < 1e-5);
    let p = edit(&one(), "\"gain -12dB bypass\"", "\"gain -12dB\"");
    assert_eq!(p.after, vec![(p.before[0], false)]);
    assert!(max_step(&p.out[40000..]) < limit, "bypass off: {}", max_step(&p.out[40000..]));
    assert!((p.out[BAR2 - 1] - 1.0).abs() < 1e-5 && (p.out[BAR2 + 300] - 0.251_188_64).abs() < 1e-5);
}

#[test]
fn a_change_the_device_cannot_take_builds_a_new_one_and_crossfades() {
    let limit = 1.05 * 0.75 / 240.0;
    // added and removed
    let p = edit(&one(), "", "\"gain -12dB\"");
    assert!(p.after.len() == 1 && p.after[0].1);
    assert!(max_step(&p.out[40000..]) < limit, "added: {}", max_step(&p.out[40000..]));
    let p = edit(&one(), "\"gain -12dB\"", "");
    assert!(p.after.is_empty());
    assert!(max_step(&p.out[40000..]) < limit, "removed: {}", max_step(&p.out[40000..]));
    assert!((p.out[BAR2 + 300] - 1.0).abs() < 1e-5);
    // another effect in its place
    let p = edit(&one(), "\"gain -12dB\"", "\"width 100%\"");
    assert!(p.after[0].1 && p.after[0].0 != p.before[0]);
    // the old one fades out as the new one fades in: no frame steps more than a full 5 ms fade
    assert!(max_step(&p.out[40000..]) < 1.05 / 240.0, "replaced: {}", max_step(&p.out[40000..]));
    // the filter's kind is a choice, not a value: a new device
    let tone = cosine();
    let natural = max_step(&tone[..48000]);
    let p = edit(&built(tone), "\"filter lp cutoff=2000Hz\"", "\"filter hp cutoff=2000Hz\"");
    assert!(p.after[0].1 && p.after[0].0 != p.before[0], "{:?} after {:?}", p.after, p.before);
    assert_eq!(p.set, 0);
    assert!(max_step(&p.out[40000..]) < 1.1 * natural, "filter kind: {}", max_step(&p.out[40000..]));
    // a compressor's lookahead changes its latency: a new device, so the graph lines up again
    let p = edit(&one(), "\"comp threshold=-20dB lookahead=0ms\"", "\"comp threshold=-20dB lookahead=5ms\"");
    assert!(p.after[0].1 && p.after[0].0 != p.before[0], "{:?} after {:?}", p.after, p.before);
    // its threshold is a value
    let p = edit(&one(), "\"comp threshold=-20dB\"", "\"comp threshold=-10dB\"");
    assert_eq!(p.after, vec![(p.before[0], false)]);
}

/// A 60 Hz cosine at 0.5: the bar line lands on a peak, where a device that starts cold steps
/// the most.
fn low() -> Vec<f32> {
    (0..20 * 48000).map(|i| (0.5 * (2.0 * std::f64::consts::PI * 60.0 * i as f64 / SR).cos()) as f32).collect()
}

/// What a switch from `a` to `b` may step by: the engine crossfades from the sound before (`a`
/// played on, with its latency) to the sound after (`b` as it plays when it was there all
/// along, with its latency). A step of `(1 - w) a + w b` is at most the larger of the two
/// sounds' own steps plus the largest difference of the two over the 5 ms fade. Over the
/// switch: 240 frames plus the latest a side starts (the latency of a device that starts cold).
fn crossfade_limit(a: &[f32], b: &[f32]) -> f32 {
    let w = BAR2 - 2..BAR2 + 240 + 400;
    let own = max_step(&a[w.clone()]).max(max_step(&b[w.clone()]));
    let diff = a[w.clone()].iter().zip(&b[w]).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
    1.05 * (own + diff / 240.0)
}

#[test]
fn a_latent_effect_added_removed_bypassed_or_replaced_makes_no_click() {
    // clip (2x oversampled), tape and filter report latency: a device that starts cold puts out
    // its first sound that late, and the sound moves by the change in latency
    let tone = low();
    let natural = max_step(&tone[..48000]);
    let mut bad = vec![];
    for (a, b) in [
        ("", "\"tape\""),
        ("\"tape\"", ""),
        ("\"tape\"", "\"tape bypass\""),
        ("\"tape bypass\"", "\"tape\""),
        ("", "\"clip\""),
        ("\"clip\"", ""),
        ("\"clip\"", "\"clip bypass\""),
        ("\"clip bypass\"", "\"clip\""),
        ("\"tape\"", "\"clip\""),
        ("\"filter lp cutoff=2000Hz\"", "\"tape\""),
    ] {
        let src = built(tone.clone());
        let p = edit(&src, a, b);
        assert!(p.lat.0.max(p.lat.1) > 0, "{a} -> {b}: no latency {:?}", p.lat);
        let limit = crossfade_limit(&edit_songs(&src, song(a), None).out, &edit_songs(&src, song(b), None).out);
        let step = max_step(&p.out[40000..]);
        if step >= limit {
            bad.push(format!("[{a}] -> [{b}]: step {step}, {:.3} x the tone's own, limit {:.3} x (latency {:?})", step / natural, limit / natural, p.lat));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

/// Track `t` with the effects `fx` and no clips, track `u` playing sample `k`.
fn two(fx: &str) -> Song {
    let text = format!(
        "[song]
name = \"t\"
genre = \"riddim\"
bpm = 120.0
key = \"C minor\"
bars = 8

[samples.k]
from = \"k.wav\"

[[tracks]]
name = \"t\"
fx = [{fx}]

[[tracks]]
name = \"u\"

[[clips]]
track = \"u\"
bars = [1, 8]
sample = \"k\"
fade_in_ms = 0.0
"
    );
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}
{text}"))
}

#[test]
fn a_latent_effect_on_one_track_moves_the_others_without_a_click() {
    // tape on the silent track `t`: the tone on `u` is delayed to line up, so it moves
    let tone = low();
    let natural = max_step(&tone[..48000]);
    let mut bad = vec![];
    for (a, b) in [("", "\"tape\""), ("\"tape\"", ""), ("", "\"clip\""), ("\"clip\"", "")] {
        let src = built(tone.clone());
        let p = edit_songs(&src, two(a), Some(two(b)));
        assert!(p.lat.0 != p.lat.1, "{a} -> {b}: {:?}", p.lat);
        let limit = crossfade_limit(&edit_songs(&src, two(a), None).out, &edit_songs(&src, two(b), None).out);
        let step = max_step(&p.out[40000..]);
        if step >= limit {
            bad.push(format!("[{a}] -> [{b}]: step {step}, {:.3} x the tone's own, limit {:.3} x (latency {:?})", step / natural, limit / natural, p.lat));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
}

