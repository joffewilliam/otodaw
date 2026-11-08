//! The per-track render cache: a cached render is the full render to the bit, and each kind of
//! change renders again exactly the tracks it reaches.

use engine::clip::AudioData;
use music_model::py::PyVal;
use music_model::song::{Num, Song};
use songrender::samples::{Built, SampleSource};
use songrender::{render_song, render_song_cached, RenderCache, RenderConfig, RenderRequest, Rendered};
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;

/// Samples by name: a decaying tone per sample, its pitch from the name.
struct Src(HashMap<String, Arc<Built>>);

fn tone(f: f64, amp: f64) -> Arc<Built> {
    let n = 48000;
    let l: Vec<f32> = (0..n).map(|i| (amp * (-(i as f64) / 7000.0).exp() * (2.0 * std::f64::consts::PI * f * i as f64 / 48000.0).sin()) as f32).collect();
    let r: Vec<f32> = l.iter().enumerate().map(|(i, v)| v * (1.0 - i as f32 / (2 * n) as f32)).collect();
    Arc::new(Built { data: Arc::new(AudioData::stereo(l, r)), slices: vec![] })
}

impl Src {
    fn new() -> Src {
        Src([("k".to_string(), tone(55.0, 0.9)), ("t".to_string(), tone(330.0, 0.5)), ("b".to_string(), tone(110.0, 0.6))].into_iter().collect())
    }
}

impl SampleSource for Src {
    fn get(&mut self, _: &Song, name: &str) -> Result<Arc<Built>, String> {
        self.0.get(name).cloned().ok_or_else(|| format!("no sample {name}"))
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(Some(45.0))
    }
}

/// kick and hat play into the drums group; hat and lead send to the verb return; bass ducks
/// from the kick (the duck adds latency); the drums group has a compressor.
const SONG: &str = r#"
[song]
name = "t"
genre = "riddim"
bpm = 140.0
key = "C minor"
bars = 6

[samples.k]
from = "k.wav"

[samples.t]
from = "t.wav"

[samples.b]
from = "b.wav"

[[tracks]]
name = "kick"
group = "drums"
volume_db = -3.0
fx = ["eq lowcut 30Hz"]

[[tracks]]
name = "hat"
group = "drums"
pan = 0.25
sends = { verb = -10.0 }

[[tracks]]
name = "bass"
sidechain = { from = "kick", depth_db = 6.0, release_ms = 110.0 }
fx = ["eq lowcut 30Hz", "filter lp cutoff=700Hz res=0.3"]

[[tracks]]
name = "lead"
sends = { verb = -8.0 }
fx = ["comp threshold=-18dB ratio=4 attack=5ms release=60ms"]

[[tracks]]
name = "drums"
kind = "group"
fx = ["comp threshold=-12dB ratio=3 attack=10ms release=80ms"]

[[tracks]]
name = "verb"
kind = "return"
fx = ["reverb size=60% wet=100%"]

[[clips]]
track = "kick"
bars = [1, 6]
sample = "k"
notes = "1 . 1 . | 1 . 1 ."

[[clips]]
track = "hat"
bars = [2, 5]
sample = "t"
loop = true
gain_db = -4.0

[[clips]]
track = "bass"
bars = [1, 4]
sample = "b"
notes = "1 . 3 . | 5 . . ."

[[clips]]
track = "lead"
bars = [3, 6]
sample = "t"
notes = "1 3 5 8"

[[automation]]
track = "bass"
param = "volume_db"
points = [[1.0, -6.0], [3.0, 0.0]]

[[automation]]
track = "bass"
param = "cutoff"
fx = 2
points = [[1.0, 300.0], [2.0, 2000.0]]
"#;

fn song() -> Song {
    Song::loads(SONG, None).unwrap_or_else(|e| panic!("{e}"))
}

fn cfg() -> RenderConfig {
    let mut c = RenderConfig::new(&Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(".."));
    c.threads = 2;
    c
}

fn req(first: i64, last: i64) -> RenderRequest {
    RenderRequest { first, last, stems: true, master: true }
}

fn bits(x: &[Vec<f32>; 2]) -> Vec<u32> {
    x.iter().flat_map(|c| c.iter().map(|v| v.to_bits())).collect()
}

/// The master, the mix before it and every stem, bit for bit.
fn same(a: &Rendered, b: &Rendered, what: &str) {
    assert!(bits(&a.audio) == bits(&b.audio), "{what}: the master differs");
    assert!(bits(&a.premaster) == bits(&b.premaster), "{what}: the mix before the master differs");
    assert_eq!(a.stems.keys().collect::<Vec<_>>(), b.stems.keys().collect::<Vec<_>>(), "{what}: stems");
    for (n, s) in &a.stems {
        assert!(bits(s) == bits(&b.stems[n]), "{what}: stem {n} differs");
    }
    assert_eq!(a.lufs.to_bits(), b.lufs.to_bits(), "{what}: LUFS");
}

fn rendered(s: &Song, r: &Rendered) -> BTreeSet<String> {
    s.tracks.iter().map(|t| t.name.clone()).filter(|n| !r.cached.contains(n)).collect()
}

fn set(v: &[&str]) -> BTreeSet<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn track<'a>(s: &'a mut Song, name: &str) -> &'a mut music_model::song::Track {
    s.tracks.iter_mut().find(|t| t.name == name).unwrap()
}

fn clip<'a>(s: &'a mut Song, name: &str) -> &'a mut music_model::song::Clip {
    s.clips.iter_mut().find(|c| c.track == name).unwrap()
}

#[test]
fn cold_and_warm_renders_are_the_full_render() {
    let s = song();
    let full = render_song(&s, &mut Src::new(), &cfg(), &req(1, 6)).unwrap();
    let mut cache = RenderCache::new();
    let cold = render_song_cached(&s, &mut Src::new(), &cfg(), &req(1, 6), &mut cache).unwrap();
    same(&full, &cold, "cold");
    assert!(cold.cached.is_empty());
    assert_eq!(cache.len(), s.tracks.len());
    let warm = render_song_cached(&s, &mut Src::new(), &cfg(), &req(1, 6), &mut cache).unwrap();
    same(&full, &warm, "warm");
    assert_eq!(rendered(&s, &warm), set(&[]));
    // a bar range in the middle of the song, cold then warm
    let full = render_song(&s, &mut Src::new(), &cfg(), &req(3, 4)).unwrap();
    let mut cache = RenderCache::new();
    same(&full, &render_song_cached(&s, &mut Src::new(), &cfg(), &req(3, 4), &mut cache).unwrap(), "range cold");
    same(&full, &render_song_cached(&s, &mut Src::new(), &cfg(), &req(3, 4), &mut cache).unwrap(), "range warm");
}

type Change = fn(&mut Song, &mut Src);

#[test]
fn each_change_renders_what_it_reaches() {
    let all = ["kick", "hat", "bass", "lead", "drums", "verb"];
    let table: Vec<(&str, Change, &[&str])> = vec![
        ("nothing", |_, _| {}, &[]),
        ("kick clip gain", |s, _| clip(s, "kick").gain_db.v -= 2.0, &["kick", "drums", "bass"]),
        ("kick clip mute", |s, _| clip(s, "kick").mute = true, &["kick", "drums", "bass"]),
        ("kick notes", |s, _| clip(s, "kick").notes = Some("1 . . . | 1 . 1 .".into()), &["kick", "drums", "bass"]),
        ("kick effect", |s, _| track(s, "kick").fx = vec!["eq lowcut 60Hz".into()], &["kick", "drums", "bass"]),
        ("kick volume", |s, _| track(s, "kick").volume_db.v = -6.0, &["drums"]),
        ("kick mute", |s, _| track(s, "kick").mute = true, &["drums"]),
        ("hat pan", |s, _| track(s, "hat").pan.v = -0.5, &["drums", "verb"]),
        ("hat send level", |s, _| *track(s, "hat").sends.get_mut("verb").unwrap() = Num::f(-4.0), &["verb"]),
        ("hat send removed", |s, _| track(s, "hat").sends.clear(), &["verb"]),
        ("hat leaves the group", |s, _| track(s, "hat").group = String::new(), &["drums"]),
        ("bass sidechain depth", |s, _| {
            track(s, "bass").sidechain.insert("depth_db".into(), PyVal::Float(9.0));
        }, &["bass"]),
        ("bass effect automation", |s, _| s.automation[1].points[1].value = Num::f(1500.0), &["bass"]),
        ("bass volume automation", |s, _| s.automation[0].points[0].value = Num::f(-9.0), &[]),
        ("lead effect", |s, _| track(s, "lead").fx = vec!["comp threshold=-20dB ratio=4 attack=5ms release=60ms".into()], &["lead", "verb"]),
        ("drums effect", |s, _| track(s, "drums").fx = vec![], &["drums"]),
        ("drums volume", |s, _| track(s, "drums").volume_db.v = 1.0, &[]),
        ("verb effect", |s, _| track(s, "verb").fx = vec!["reverb size=40% wet=100%".into()], &["verb"]),
        ("sample edit", |_, src| { src.0.insert("t".into(), tone(330.0, 0.4)); }, &["hat", "lead", "drums", "verb"]),
        ("tracks reordered", |s, _| s.tracks.swap(0, 1), &["drums"]),
        ("track renamed", |s, _| { track(s, "lead").name = "lead2".into(); clip(s, "lead").track = "lead2".into(); }, &["lead2", "verb"]),
        ("tempo", |s, _| s.info.bpm.as_mut().unwrap().v = 150.0, &all),
    ];
    let base = song();
    // each row on its own thread: rows share nothing
    std::thread::scope(|sc| {
        let rows: Vec<_> = table
            .into_iter()
            .map(|(what, change, want)| {
                let base = &base;
                sc.spawn(move || {
                    let mut cache = RenderCache::new();
                    render_song_cached(base, &mut Src::new(), &cfg(), &req(1, 6), &mut cache).unwrap();
                    let mut s = base.clone();
                    let mut src = Src::new();
                    change(&mut s, &mut src);
                    let full = render_song(&s, &mut src, &cfg(), &req(1, 6)).unwrap_or_else(|e| panic!("{what}: {e}"));
                    let got = render_song_cached(&s, &mut src, &cfg(), &req(1, 6), &mut cache).unwrap_or_else(|e| panic!("{what}: {e}"));
                    same(&full, &got, what);
                    assert_eq!(rendered(&s, &got), set(want), "{what}: rendered again");
                })
            })
            .collect();
        let failed = rows.into_iter().filter_map(|h| h.join().err()).count();
        assert_eq!(failed, 0, "{failed} rows failed (messages above)");
    });
}

#[test]
fn a_new_bar_range_renders_everything() {
    let s = song();
    let mut cache = RenderCache::new();
    render_song_cached(&s, &mut Src::new(), &cfg(), &req(1, 6), &mut cache).unwrap();
    let full = render_song(&s, &mut Src::new(), &cfg(), &req(2, 5)).unwrap();
    let got = render_song_cached(&s, &mut Src::new(), &cfg(), &req(2, 5), &mut cache).unwrap();
    same(&full, &got, "range");
    assert!(got.cached.is_empty());
}

#[test]
fn removed_tracks_leave_the_cache() {
    let mut s = song();
    let mut cache = RenderCache::new();
    render_song_cached(&s, &mut Src::new(), &cfg(), &req(1, 6), &mut cache).unwrap();
    s.tracks.retain(|t| t.name != "lead");
    s.clips.retain(|c| c.track != "lead");
    let full = render_song(&s, &mut Src::new(), &cfg(), &req(1, 6)).unwrap();
    let got = render_song_cached(&s, &mut Src::new(), &cfg(), &req(1, 6), &mut cache).unwrap();
    same(&full, &got, "lead removed");
    assert_eq!(rendered(&s, &got), set(&["verb"]));
    assert_eq!(cache.len(), s.tracks.len());
}
