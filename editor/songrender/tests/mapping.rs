//! The mapping: graph shape for small songs, stable ids across edits, solo, note and audio clips.

use engine::clip::AudioData;
use engine::graph::{DeviceSource, NodeSpec, Output, Tap, Target};
use music_model::song::{Num, Song};
use songrender::mapping::{clip_notes, map_song, solo_mutes, Ids, MapOptions, Mapped};
use songrender::samples::{Built, SampleSource};
use std::sync::Arc;

/// Every sample is the same 1 s stereo ramp; root C4.
struct Mem(Arc<Built>);

impl Mem {
    fn new() -> Mem {
        let n = 48000;
        let l: Vec<f32> = (0..n).map(|i| i as f32 / n as f32).collect();
        Mem(Arc::new(Built { data: Arc::new(AudioData::stereo(l.clone(), l)), slices: vec![] }))
    }
}

impl SampleSource for Mem {
    fn get(&mut self, _: &Song, _: &str) -> Result<Arc<Built>, String> {
        Ok(self.0.clone())
    }
    fn root(&mut self, _: &Song, _: &str) -> Result<Option<f64>, String> {
        Ok(Some(60.0))
    }
}

const SONG: &str = r#"
[song]
name = "t"
genre = "riddim"
bpm = 120.0
key = "C minor"
bars = 8

[samples.k]
from = "kick.wav"

[[tracks]]
name = "kick"
group = "drums"
volume_db = -3.0
fx = ["eq lowcut 40Hz"]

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
name = "drums"
kind = "group"
fx = ["comp threshold=-12dB ratio=3 attack=10ms release=80ms"]

[[tracks]]
name = "verb"
kind = "return"
fx = ["reverb size=60% wet=100%"]

[[clips]]
track = "kick"
bars = [1, 4]
sample = "k"
gain_db = -2.0

[[clips]]
track = "hat"
bars = [2, 2]
sample = "k"
start = 0.25
loop = true
fade_in_ms = 10.0
reverse = true

[[clips]]
track = "bass"
bars = [1, 2]
sample = "k"
notes = "1 . 3 . | 5 . . ."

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

fn map(s: &Song, ids: &mut Ids, opts: &MapOptions) -> Mapped {
    map_song(s, ids, &mut Mem::new(), opts, &|_| true).unwrap_or_else(|e| panic!("{e}"))
}

fn node<'a>(m: &'a Mapped, name: &str) -> &'a NodeSpec {
    let id = m.nodes[name];
    m.spec.nodes.iter().find(|n| n.id == id).unwrap()
}

fn new_devices(n: &NodeSpec) -> Vec<bool> {
    n.instrument.iter().chain(n.inserts.iter()).map(|s| matches!(s.device, DeviceSource::New(_))).collect()
}

#[test]
fn graph_shape() {
    let s = song();
    let m = map(&s, &mut Ids::new(), &MapOptions::default());
    // five tracks and the master node
    assert_eq!(m.spec.nodes.len(), 6);
    let (kick, hat, bass, drums, verb) = (node(&m, "kick"), node(&m, "hat"), node(&m, "bass"), node(&m, "drums"), node(&m, "verb"));
    assert_eq!(kick.output, Output::Node(m.nodes["drums"]));
    assert_eq!(hat.output, Output::Node(m.nodes["drums"]));
    assert_eq!(bass.output, Output::Master);
    assert_eq!(drums.output, Output::Master);
    assert_eq!(verb.output, Output::Master);
    assert_eq!(kick.volume_db, -3.0);
    assert_eq!(hat.pan, 0.25);
    // post-fader send
    assert_eq!(hat.sends.len(), 1);
    assert_eq!(hat.sends[0].to, m.nodes["verb"]);
    assert_eq!(hat.sends[0].level_db, -10.0);
    assert!(!hat.sends[0].pre_fader);
    // effects in order, the duck last, keyed on the kick's effects output
    assert_eq!(kick.inserts.len(), 1);
    assert_eq!(bass.inserts.len(), 3);
    let sc = bass.inserts[2].sidechain.expect("duck keyed on the kick");
    assert_eq!(sc.from, m.nodes["kick"]);
    assert_eq!(sc.tap, Tap::PreFader);
    assert!(bass.inserts[..2].iter().all(|d| d.sidechain.is_none()));
    // note clips play through the note player; audio clips are engine clips
    assert!(bass.instrument.is_some() && bass.clips.notes.len() == 1 && bass.clips.audio.is_empty());
    assert!(kick.instrument.is_none() && kick.clips.audio.len() == 1);
    assert!(drums.clips.audio.is_empty() && drums.clips.notes.is_empty() && drums.inserts.len() == 1);
    // automation: the fader, and fx 2's cutoff on the device it names
    assert_eq!(bass.automation.len(), 2);
    assert_eq!(bass.automation[0].target, Target::Volume);
    match bass.automation[1].target {
        Target::Param { device, .. } => assert_eq!(device, bass.inserts[1].id),
        t => panic!("{t:?}"),
    }
    // the master stage runs after the engine
    assert_eq!(m.spec.master.ceiling_dbtp, None);
    assert_eq!(m.spec.master.gain_db, 0.0);
}

#[test]
fn audio_clips_as_render_py() {
    let s = song();
    let m = map(&s, &mut Ids::new(), &MapOptions::default());
    let k = &node(&m, "kick").clips.audio[0];
    // 120 bpm: a bar is 2 s
    assert_eq!((k.start, k.length, k.offset), (0, 4 * 96000, 0));
    assert!((k.gain - 10f32.powf(-2.0 / 20.0)).abs() < 1e-7);
    assert_eq!(k.looped, None);
    let h = &node(&m, "hat").clips.audio[0];
    assert_eq!((h.start, h.length, h.offset), (96000, 96000, 12000));
    assert_eq!(h.looped, Some((12000, 48000)));
    assert_eq!(h.fade_in, 480);
    assert!(h.reverse);
}

#[test]
fn note_text_to_frames() {
    let s = song();
    let c = s.clips.iter().find(|c| c.track == "bass").unwrap();
    // 2 bars at 120 bpm (a beat is 24000 frames); a dot holds the note
    let notes = clip_notes(&s, c, 2 * 96000, 48000.0).unwrap();
    let starts: Vec<u64> = notes.iter().map(|n| n.start).collect();
    assert_eq!(starts, vec![0, 48000, 96000]);
    let lens: Vec<u64> = notes.iter().map(|n| n.len).collect();
    assert_eq!(lens, vec![48000, 48000, 96000]);
    // degrees 1, 3, 5 of C minor: C, Eb, G
    assert_eq!(notes[1].key - notes[0].key, 3);
    assert_eq!(notes[2].key - notes[0].key, 7);
}

#[test]
fn note_velocity_mute_voices_and_slides() {
    let s = song();
    let mut c = s.clips.iter().find(|c| c.track == "bass").unwrap().clone();
    c.velocity = 100;
    // voice 1: a half-velocity note, a muted one, a slide after a rest; voice 2: one held note
    c.notes = Some("1v64 3m - ~5 ; 1' . . .".into());
    let notes = clip_notes(&s, &c, 96000, 48000.0).unwrap();
    let v1: Vec<_> = notes.iter().filter(|n| n.voice == 0).collect();
    let v2: Vec<_> = notes.iter().filter(|n| n.voice == 1).collect();
    assert_eq!(v1.len(), 2);
    assert!((v1[0].vel - (100.0 * 64.0 / 127.0 / 127.0) as f32).abs() < 1e-6);
    // the slide note's note before it is lengthened over the muted note and the rest
    assert_eq!((v1[0].start, v1[0].len), (0, 72000));
    assert!(v1[1].slide && v1[1].start == 72000 && v1[1].key - v1[0].key == 7);
    assert!((v1[1].vel - (100.0 / 127.0) as f32).abs() < 1e-6);
    assert_eq!((v2.len(), v2[0].len, v2[0].key - v1[0].key), (1, 96000, 12));
}

#[test]
fn a_pattern_that_fills_the_clip_does_not_repeat_for_a_sliver() {
    // 140 bpm: 8 bars round up to a fraction of a frame over 32 beats
    let mut s = song();
    s.info.bpm = Some(Num::f(140.0));
    let c = s.clips.iter().find(|c| c.track == "bass").unwrap().clone();
    let len = (s.bar_time(9.0) * 48000.0).round() as u64;
    assert!(len as f64 / 48000.0 / s.beat_s() > 32.0);
    let notes = clip_notes(&s, &c, len, 48000.0).unwrap();
    assert_eq!(notes.len(), 12);
    assert!(notes.iter().all(|n| n.start < len));
}

#[test]
fn ids_stay_and_unchanged_devices_are_kept() {
    let mut s = song();
    let mut ids = Ids::new();
    let a = map(&s, &mut ids, &MapOptions::default());
    // change the bass's filter and the kick's volume
    s.set_fx("bass", vec!["eq lowcut 30Hz".into(), "filter lp cutoff=900Hz res=0.3".into()]).unwrap();
    s.set_track("kick", |t| t.volume_db = Num::f(-4.0)).unwrap();
    let b = map(&s, &mut ids, &MapOptions::default());
    assert_eq!(a.nodes, b.nodes);
    let (ab, bb) = (node(&a, "bass"), node(&b, "bass"));
    // every device kept: a filter whose cutoff changed stays, and the playing device gets the value
    assert_eq!(new_devices(bb), vec![false, false, false, false]);
    assert_eq!(ab.instrument.as_ref().unwrap().id, bb.instrument.as_ref().unwrap().id);
    assert_eq!(ab.inserts[0].id, bb.inserts[0].id);
    assert_eq!(ab.inserts[1].id, bb.inserts[1].id);
    assert_eq!(ab.inserts[2].id, bb.inserts[2].id);
    let cutoff = dsp::spec::parse("filter").unwrap().params().iter().find(|p| p.name == "cutoff").unwrap().id;
    assert_eq!(b.params, vec![(bb.inserts[1].id, cutoff, 900.0)]);
    // the filter's kind is not a value a playing device takes: a new device (new id)
    s.set_fx("bass", vec!["eq lowcut 30Hz".into(), "filter hp cutoff=900Hz res=0.3".into()]).unwrap();
    let b2 = map(&s, &mut ids, &MapOptions::default());
    let b2b = node(&b2, "bass");
    assert_eq!(new_devices(b2b), vec![false, false, true, false]);
    assert_ne!(ab.inserts[1].id, b2b.inserts[1].id);
    assert!(b2.params.is_empty());
    // bypass is the slot's: the device stays
    s.set_fx("bass", vec!["eq lowcut 30Hz bypass".into(), "filter hp cutoff=900Hz res=0.3".into()]).unwrap();
    let b3 = map(&s, &mut ids, &MapOptions::default());
    let b3b = node(&b3, "bass");
    assert_eq!(new_devices(b3b), vec![false, false, false, false]);
    assert!(b3b.inserts[0].bypass && b3b.inserts[0].id == ab.inserts[0].id);
    s.set_fx("bass", vec!["eq lowcut 30Hz".into(), "filter hp cutoff=900Hz res=0.3".into()]).unwrap();
    map(&s, &mut ids, &MapOptions::default());
    // a fader change keeps every device
    assert_eq!(new_devices(node(&b, "kick")), vec![false]);
    // a new clip rebuilds the note player only
    let mut c = s.clips.iter().find(|c| c.track == "bass").unwrap().clone();
    c.bars = [5, 6];
    s.add_clip(c).unwrap();
    let d = map(&s, &mut ids, &MapOptions::default());
    assert_eq!(new_devices(node(&d, "bass")), vec![true, false, false, false]);
    // the first mapping builds every device
    assert!(new_devices(ab).iter().all(|n| *n));
    // a rename keeps the node and its devices
    ids.rename("hat", "hats");
    s.rename_track("hat", "hats").unwrap();
    let e = map(&s, &mut ids, &MapOptions::default());
    assert_eq!(e.nodes["hats"], a.nodes["hat"]);
    assert_eq!(new_devices(node(&e, "hats")), Vec::<bool>::new());
}

#[test]
fn a_device_the_engine_lacks_is_rebuilt() {
    let s = song();
    let mut ids = Ids::new();
    map(&s, &mut ids, &MapOptions::default());
    let m = map_song(&s, &mut ids, &mut Mem::new(), &MapOptions::default(), &|_| false).unwrap();
    assert!(new_devices(node(&m, "bass")).iter().all(|n| *n));
}

#[test]
fn solo_mutes_the_rest() {
    let s = song();
    let names = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut muted: Vec<String> = solo_mutes(&s, &names(&["hat"])).unwrap().into_iter().collect();
    muted.sort();
    // the hat plays through its group and keeps its reverb
    assert_eq!(muted, names(&["bass", "kick"]));
    let mut muted: Vec<String> = solo_mutes(&s, &names(&["drums"])).unwrap().into_iter().collect();
    muted.sort();
    assert_eq!(muted, names(&["bass"]));
    assert!(solo_mutes(&s, &[]).unwrap().is_empty());
    assert!(solo_mutes(&s, &names(&["nope"])).is_err());
    let m = map(&s, &mut Ids::new(), &MapOptions { solo: names(&["bass"]), ..MapOptions::default() });
    assert!(node(&m, "kick").mute && node(&m, "hat").mute && node(&m, "drums").mute && node(&m, "verb").mute);
    assert!(!node(&m, "bass").mute);
}

#[test]
fn bad_songs_are_errors() {
    let mut s = song();
    s.track_mut("bass").unwrap().fx = vec!["nosuch 3dB".into()];
    assert!(map_song(&s, &mut Ids::new(), &mut Mem::new(), &MapOptions::default(), &|_| true).is_err());
    let mut s = song();
    s.automation.retain(|a| a.fx.is_none());
    let mut a = s.automation[0].clone();
    a.param = "width".into();
    s.automation.push(a);
    assert!(map_song(&s, &mut Ids::new(), &mut Mem::new(), &MapOptions::default(), &|_| true).is_err());
}

#[test]
fn muted_clips_do_not_play() {
    let mut s = song();
    s.clips[0].mute = true; // the kick's audio clip
    s.clips[2].mute = true; // the bass note clip
    let m = map(&s, &mut Ids::new(), &MapOptions::default());
    assert!(node(&m, "kick").clips.audio.is_empty());
    assert!(node(&m, "bass").clips.notes.is_empty());
    assert_eq!(node(&m, "hat").clips.audio.len(), 1);
    // the file form reads and maps the same
    let text = SONG.replacen("gain_db = -2.0\n", "gain_db = -2.0\nmute = true\n", 1);
    let m = map(&Song::loads(&text, None).unwrap(), &mut Ids::new(), &MapOptions::default());
    assert!(node(&m, "kick").clips.audio.is_empty());
}

/// The test song with a tempo change at bar 5 (120 -> 60 bpm) and 3/4 from bar 7; a note clip
/// and an audio clip after them, and automation points there.
fn tempo_song() -> Song {
    let text = SONG.replacen("bars = 8\n", "bars = 12\n\n[[tempo]]\nbar = 5\nbpm = 60.0\n\n[[signature]]\nbar = 7\nnum = 3\nden = 4\n", 1)
        + "\n[[clips]]\ntrack = \"bass\"\nbars = [9, 9]\nsample = \"k\"\nnotes = \"1 3 5 .\"\n\n[[clips]]\ntrack = \"hat\"\nbars = [9, 10]\nsample = \"k\"\nbeat = 2.0\n\n[[automation]]\ntrack = \"hat\"\nparam = \"pan\"\npoints = [[9.0, 0.0], [9.5, 1.0]]\n";
    Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn tempo_changes_and_signatures_place_clips_notes_and_automation() {
    let s = tempo_song();
    let m = map(&s, &mut Ids::new(), &MapOptions::default());
    // bars 1-4 at 120 (2 s each, 8 s), bars 5-6 at 60 in 4/4 (4 s each), bars 7-8 at 60 in 3/4
    // (3 s each): bar 9 starts at 8 + 8 + 6 = 22 s
    let bar9 = 22 * 48000;
    assert_eq!(s.bar_time(9.0), 22.0);
    // the engine's tempo map agrees (it counts bars from 0)
    assert_eq!(m.spec.tempo.frame_of_bar(8), bar9);
    assert_eq!(m.spec.tempo.sig_at_beat(m.spec.tempo.beat_of_bar(8)), (3, 4));
    // the note clip at bar 9: a beat is 1 s and the 3/4 bar 3 s, so its 4 steps are 0.75 s each
    let bass = node(&m, "bass");
    let nc = bass.clips.notes.iter().find(|n| n.start == bar9).expect("the bar 9 note clip");
    assert_eq!(nc.length, 3 * 48000);
    let starts: Vec<u64> = nc.notes.iter().map(|n| n.start).collect();
    assert_eq!(starts, vec![0, 36000, 72000]);
    // the audio clip from bar 9 beat 2 to the end of bar 10: 23 s to 28 s
    let h = node(&m, "hat").clips.audio.iter().find(|a| a.start == 23 * 48000).expect("the bar 9 hat clip");
    assert_eq!(h.length, 5 * 48000);
    // automation: bar 9.5 is half way through a 3 s bar
    let lane = &node(&m, "hat").automation[0];
    assert_eq!(lane.curve.points().iter().map(|p| p.frame).collect::<Vec<_>>(), vec![bar9, bar9 + 72000]);
}

/// Records the song tempo each sample is asked for with.
struct Tempos(Mem, Vec<(String, f64)>);

impl SampleSource for Tempos {
    fn get(&mut self, song: &Song, name: &str) -> Result<Arc<Built>, String> {
        self.1.push((name.to_string(), song.tempo()));
        self.0.get(song, name)
    }
    fn root(&mut self, song: &Song, name: &str) -> Result<Option<f64>, String> {
        self.0.root(song, name)
    }
}

#[test]
fn samples_build_at_the_tempo_where_their_clip_starts() {
    let s = tempo_song();
    let mut src = Tempos(Mem::new(), vec![]);
    map_song(&s, &mut Ids::new(), &mut src, &MapOptions::default(), &|_| true).unwrap();
    // the clips in bars 1-4 at the song's 120, the ones at bar 9 at 60 (as a stretch edit builds it)
    let hat: Vec<f64> = src.1.iter().filter(|(n, _)| n == "k").map(|x| x.1).collect();
    assert!(hat.contains(&120.0) && hat.contains(&60.0), "{hat:?}");
    assert!(src.1.iter().all(|(_, b)| *b == 120.0 || *b == 60.0));
}

#[test]
fn a_tempo_ramp_places_notes_clips_and_automation_by_the_exact_integral() {
    // 120 -> 180 BPM over bars 1-8 (32 beats), then 180; a note clip and an audio clip inside the
    // ramp at bar 5, automation across it
    let text = SONG.replacen("bars = 8\n", "bars = 12\n\n[[tempo]]\nbar = 9\nbpm = 180.0\nramp = true\n", 1)
        + "\n[[clips]]\ntrack = \"bass\"\nbars = [5, 5]\nsample = \"k\"\nnotes = \"1 3 5 .\"\n\n[[clips]]\ntrack = \"hat\"\nbars = [5, 6]\nsample = \"k\"\nbeat = 2.0\n\n[[automation]]\ntrack = \"hat\"\nparam = \"pan\"\npoints = [[5.0, 0.0], [9.5, 1.0]]\n";
    let s = Song::loads(&text, None).unwrap_or_else(|e| panic!("{e}"));
    assert!(s.timing().has_ramps());
    let m = map(&s, &mut Ids::new(), &MapOptions::default());
    let sr = 48000.0;
    // seconds to beat b: 60 / k ln(1 + k b / 120), k = 60 / 32 BPM a beat; 180 after beat 32
    let k: f64 = 60.0 / 32.0;
    let secs = |b: f64| if b <= 32.0 { 60.0 / k * (k * b / 120.0).ln_1p() } else { 60.0 / k * 1.5f64.ln() + (b - 32.0) / 3.0 };
    let fr = |b: f64| (secs(b) * sr).round() as i64;
    assert_eq!(m.spec.tempo.frame_of_bar(8), fr(32.0));
    assert!((s.bar_time(9.0) - secs(32.0)).abs() < 1e-12);
    // the note clip at bar 5 (beat 16): notes on beats 0, 1, 2 of it
    let nc = node(&m, "bass").clips.notes.iter().find(|n| n.start == fr(16.0)).expect("the bar 5 note clip");
    let want: Vec<u64> = [0.0, 1.0, 2.0].iter().map(|&b| ((secs(16.0 + b) - secs(16.0)) * sr).round() as u64).collect();
    assert_eq!(nc.notes.iter().map(|n| n.start).collect::<Vec<_>>(), want);
    // the audio clip: bar 5 beat 2 to the end of bar 6
    let h = node(&m, "hat").clips.audio.iter().find(|a| a.start == fr(17.0)).expect("the bar 5 hat clip");
    assert_eq!(h.length as i64, fr(24.0) - fr(17.0));
    // automation points at bar 5 and bar 9.5 (beat 34, after the ramp)
    let lane = &node(&m, "hat").automation[0];
    assert_eq!(lane.curve.points().iter().map(|p| p.frame).collect::<Vec<_>>(), vec![fr(16.0), fr(34.0)]);
}

#[test]
fn a_ramp_builds_a_stretched_sample_at_the_tempo_where_its_clip_starts() {
    let text = SONG.replacen("bars = 8\n", "bars = 12\n\n[[tempo]]\nbar = 9\nbpm = 180.0\nramp = true\n", 1)
        + "\n[[clips]]\ntrack = \"hat\"\nbars = [5, 6]\nsample = \"k\"\n";
    let s = Song::loads(&text, None).unwrap();
    let mut src = Tempos(Mem::new(), vec![]);
    map_song(&s, &mut Ids::new(), &mut src, &MapOptions::default(), &|_| true).unwrap();
    // bar 5 is beat 16 of the 32-beat ramp: 150 BPM; the clips at bar 1 build at the song's 120
    let at: Vec<f64> = src.1.iter().filter(|(n, _)| n == "k").map(|x| x.1).collect();
    assert!(at.contains(&150.0) && at.contains(&120.0), "{at:?}");
}

#[test]
fn a_steady_song_maps_with_one_tempo() {
    let m = map(&song(), &mut Ids::new(), &MapOptions::default());
    assert_eq!(m.spec.tempo, engine::time::TempoMap::constant(48000.0, 120.0));
}
// ------------------------------------------------------------------ swing, accents and keys

fn bass(s: &Song) -> music_model::song::Clip {
    s.clips.iter().find(|c| c.track == "bass").unwrap().clone()
}

fn starts(s: &Song, c: &music_model::song::Clip, len: u64) -> Vec<u64> {
    clip_notes(s, c, len, 48000.0).unwrap().iter().map(|n| n.start).collect()
}

#[test]
fn swing_moves_every_second_step_by_the_step_size() {
    let s = song();
    let mut c = bass(&s);
    c.swing = Some(Num::f(60.0));
    // 120 bpm: an 8th is 12000 frames and swing 60 is 20% of a step late
    c.notes = Some("1 3 5 1' 1 3 5 1'".into());
    assert_eq!(starts(&s, &c, 96000), vec![0, 14400, 24000, 38400, 48000, 62400, 72000, 86400]);
    // a 16th is 6000 frames, so the same swing moves it half as far
    c.notes = Some("1 3 5 1' 1 3 5 1' 1 3 5 1' 1 3 5 1'".into());
    let got = starts(&s, &c, 96000);
    assert_eq!(&got[..4], &[0, 7200, 12000, 19200]);
    assert_eq!(got[15], 90000 + 1200);
    // each bar counts its own cells
    c.notes = Some("1 3 | 1 3 5 1'".into());
    assert_eq!(starts(&s, &c, 192000), vec![0, 57600, 96000, 124800, 144000, 172800]);
}

#[test]
fn triplet_swing_lands_on_the_third_of_the_beat() {
    let s = song();
    let mut c = bass(&s);
    c.swing = Some(Num::f(200.0 / 3.0));
    c.notes = Some("1 3 5 1' 1 3 5 1'".into());
    let got = starts(&s, &c, 96000);
    assert!((got[1] as f64 - 16000.0).abs() <= 1.0, "{got:?}");
}

#[test]
fn swing_50_plays_exactly_as_no_swing() {
    let s = song();
    let mut a = bass(&s);
    a.notes = Some("1v64 3m - ~5 ; 1' . . .".into());
    let mut b = a.clone();
    b.swing = Some(Num::i(50));
    let (x, y) = (clip_notes(&s, &a, 96000, 48000.0).unwrap(), clip_notes(&s, &b, 96000, 48000.0).unwrap());
    let cols = |v: &[songrender::mapping::ClipNote]| v.iter().map(|n| (n.start, n.len, n.key, n.vel.to_bits(), n.voice)).collect::<Vec<_>>();
    assert_eq!(cols(&x), cols(&y));
}

#[test]
fn note_ends_on_late_steps_move_with_them() {
    let s = song();
    let mut c = bass(&s);
    c.swing = Some(Num::f(60.0));
    c.notes = Some("1 3 5 1' 1 3 5 1'".into());
    let n = clip_notes(&s, &c, 96000, 48000.0).unwrap();
    // the note on the beat ends where the late note starts, and the late one where the next beat starts
    assert_eq!((n[0].start, n[0].len), (0, 14400));
    assert_eq!((n[1].start, n[1].len), (14400, 9600));
}

#[test]
fn a_track_swing_applies_until_its_clip_says_otherwise() {
    let mut s = song();
    let mut c = bass(&s);
    c.notes = Some("1 3 5 1' 1 3 5 1'".into());
    s.tracks.iter_mut().find(|t| t.name == "bass").unwrap().swing = Some(Num::f(60.0));
    assert_eq!(starts(&s, &c, 96000)[1], 14400);
    c.swing = Some(Num::i(50));
    assert_eq!(starts(&s, &c, 96000)[1], 12000);
}

#[test]
fn accents_scale_each_step_and_stay_in_range() {
    let s = song();
    let mut c = bass(&s);
    c.velocity = 127;
    let vels = |c: &music_model::song::Clip| -> Vec<i32> { clip_notes(&s, c, 192000, 48000.0).unwrap().iter().map(|n| (n.vel * 127.0).round() as i32).collect() };
    // a plain note is 127: scales 1 and .5; a typed velocity is scaled too
    c.accent = vec![Num::i(1), Num::f(0.5)];
    c.notes = Some("1 3 5v100 1'v100".into());
    assert_eq!(vels(&c)[..4], [127, 64, 100, 50]);
    // the list restarts each bar
    c.notes = Some("1 3 5 | 1 3 5".into());
    assert_eq!(vels(&c), vec![127, 64, 127, 127, 64, 127]);
    // results stay in 1..127
    c.accent = vec![Num::i(2), Num::i(0)];
    c.notes = Some("1v100 3v100".into());
    assert_eq!(vels(&c)[..2], [127, 1]);
    // the clip's own vel= still applies after the accent
    c.velocity = 64;
    c.accent = vec![Num::f(0.5)];
    c.notes = Some("1 3".into());
    let n = clip_notes(&s, &c, 96000, 48000.0).unwrap();
    assert!((n[0].vel - (64.0 / 127.0 * 64.0 / 127.0) as f32).abs() < 1e-6);
}

#[test]
fn degrees_read_the_clip_key_then_the_section_then_the_song() {
    let mut s = song();
    let mut c = bass(&s);
    c.octave = 3;
    c.notes = Some("1 3 5 7".into());
    let keys = |s: &Song, c: &music_model::song::Clip| -> Vec<i32> { clip_notes(s, c, 96000, 48000.0).unwrap().iter().map(|n| n.key as i32).collect() };
    let song_key = keys(&s, &c);
    // C minor at the clip's octave: C, Eb, G, Bb
    assert_eq!(song_key.iter().map(|k| k - song_key[0]).collect::<Vec<_>>(), vec![0, 3, 7, 10]);

    s.info.sections = vec![music_model::song::Section { name: "a".into(), bars: [c.bars[0], c.bars[0] + 1], key: "E major".into() }];
    let sec = keys(&s, &c);
    assert_eq!(sec[0] - song_key[0], 4);
    assert_eq!(sec.iter().map(|k| k - sec[0]).collect::<Vec<_>>(), vec![0, 4, 7, 11]);

    c.key = "D minor".into();
    let own = keys(&s, &c);
    assert_eq!(own[0] - song_key[0], 2);
    assert_eq!(own.iter().map(|k| k - own[0]).collect::<Vec<_>>(), vec![0, 3, 7, 10]);

    // a section the clip does not start in has no say
    c.key.clear();
    s.info.sections[0].bars = [c.bars[0] + 1, c.bars[0] + 2];
    assert_eq!(keys(&s, &c), song_key);
}

const SEND_SONG: &str = r#"
[song]
name = "t"
bpm = 120.0
key = "C minor"
bars = 4

[samples.k]
from = "kick.wav"

[[tracks]]
name = "src"
volume_db = -120.0
sends = { verb = { db = -12.0, pre = true } }

[[tracks]]
name = "verb"
kind = "return"

[[clips]]
track = "src"
bars = [1, 4]
sample = "k"
loop = true

[[automation]]
track = "src"
param = "send:verb"
points = [[1.0, -40.0], [2.9, -40.0], [3.0, 0.0]]
"#;

#[test]
fn a_send_lane_moves_the_returns_output_over_time() {
    let s = Song::loads(SEND_SONG, None).unwrap_or_else(|e| panic!("{e}"));
    // the lane is on the send, not the fader
    let m = map(&s, &mut Ids::new(), &MapOptions::default());
    assert_eq!(node(&m, "src").automation.iter().map(|l| l.target).collect::<Vec<_>>(), [Target::Send(0)]);
    let cfg = songrender::RenderConfig::new(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(".."));
    let req = songrender::RenderRequest { first: 1, last: 4, stems: true, master: false };
    let r = songrender::render_song(&s, &mut Mem::new(), &cfg, &req).unwrap_or_else(|e| panic!("{e}"));
    let verb = &r.stems["verb"];
    let bars = songrender::render::song_bar_levels(&s, [&verb[0], &verb[1]], 1);
    // bar 1 at -40 dB, bars 3 and 4 at 0 dB: 40 dB louder on the return
    let rise = bars[2].rms_db - bars[0].rms_db;
    assert!((rise - 40.0).abs() < 1.0, "{bars:?}");
    assert!((bars[3].rms_db - bars[2].rms_db).abs() < 1.0, "{bars:?}");
    // the fader is at -120: the source itself is silent, the send is pre-fader
    assert!(r.stems["src"][0].iter().all(|v| v.abs() < 1e-4));
    // the same song with no lane holds the send's own level, -12 dB, in every bar
    let mut flat = s.clone();
    flat.automation.clear();
    let f = songrender::render_song(&flat, &mut Mem::new(), &cfg, &req).unwrap_or_else(|e| panic!("{e}"));
    let fb = songrender::render::song_bar_levels(&flat, [&f.stems["verb"][0], &f.stems["verb"][1]], 1);
    assert!((fb[2].rms_db - fb[0].rms_db).abs() < 1.0, "{fb:?}");
    assert!((bars[2].rms_db - fb[2].rms_db - 12.0).abs() < 1.0, "{bars:?} {fb:?}");
}

#[test]
fn note_text_bars_follow_the_time_signature() {
    // bar 2 is 3/4: its 4 steps are 0.75 beat each (a beat is 24000 frames)
    let s = Song::loads(&format!("{SONG}\n[[signature]]\nbar = 2\nnum = 3\nden = 4\n"), None).unwrap_or_else(|e| panic!("{e}"));
    let c = s.clips.iter().find(|c| c.track == "bass").unwrap().clone();
    let notes = clip_notes(&s, &c, 7 * 24000, 48000.0).unwrap();
    let got: Vec<(u64, u64)> = notes.iter().map(|n| (n.start, n.len)).collect();
    assert_eq!(got, [(0, 48000), (48000, 48000), (96000, 72000)]);
    // 9 steps in the 3/4 bar, repeated: the second pass starts on bar 3, also 3/4
    let mut c9 = c.clone();
    c9.bars = [2, 3];
    c9.notes = Some("1 - 2 - 3 - 4 - 5".into());
    let notes = clip_notes(&s, &c9, 6 * 24000, 48000.0).unwrap();
    let starts: Vec<u64> = notes.iter().map(|n| n.start).collect();
    assert_eq!(starts, [0, 16000, 32000, 48000, 64000, 72000, 88000, 104000, 120000, 136000]);
}

#[test]
fn four_four_note_text_plays_the_same_with_signatures_in_the_song() {
    // a song whose signature marks are all 4/4 plays every note clip to the frame as one with none
    let plain = song();
    let marked = Song::loads(&format!("{SONG}\n[[signature]]\nbar = 3\nnum = 4\nden = 4\n"), None).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(marked.sigs.len(), 1);
    let base = plain.clips.iter().find(|c| c.track == "bass").unwrap().clone();
    for (bars, text) in [
        ([1, 8], "1 . 3 . | 5 . . ."),
        ([2, 7], "1v64 3m - ~5 ; 1' . . ."),
        ([1, 5], "1 2 3 | 4 - - - - - 5 . . . . . | 1 . . . . . . . 2 . . . . . . . 3 . . . . . . . 4 . . . . . . ."),
        ([3, 8], "1 . . - | 3 . 5, ."),
    ] {
        let mut c = base.clone();
        c.bars = bars;
        c.notes = Some(text.into());
        let len = ((plain.clip_span(&c).1 - plain.clip_span(&c).0) * 48000.0).round() as u64;
        let a = clip_notes(&plain, &c, len, 48000.0).unwrap();
        let b = clip_notes(&marked, &c, len, 48000.0).unwrap();
        assert_eq!(format!("{a:?}"), format!("{b:?}"), "{text}");
    }
}
