//! MIDI export (editor/model/src/midifile.rs) read back by MIDI import (`midi::read_mid`): the
//! notes of note clips and pattern hits come back at the same beats, lengths, keys and
//! velocities; the first track carries the tempo steps (a ramp too), the time signatures and the
//! markers; the file has one track per song track.
//!
//! Run: cargo test -p music-editor-core --test midi_export

use editor_core::midi::read_mid;
use music_model::midifile;
use music_model::song::Song;

const SONG: &str = r#"[song]
name = "rt"
bpm = 120.0
key = "C minor"
bars = 8

[samples.k]
from = "a.wav"
edits = []

[[tracks]]
name = "lead"

[[tracks]]
name = "bass"

[[tracks]]
name = "drums"

[[tracks]]
name = "verb"
kind = "return"

[[clips]]
track = "lead"
bars = [1, 2]
sample = "k"
notes = "1 3 5 3 | 1 . 5 ."

[[clips]]
track = "bass"
bars = [7, 7]
sample = "k"
beats = 3.0
notes = "5 5 5, 5,"
velocity = 64

[[clips]]
track = "bass"
bars = [8, 8]
sample = "k"
notes = "1 1 1 1"
mute = true

[[patterns]]
name = "beat"
bars = 1
step = "1/8"
placed = [3]
rows = [
  { track = "drums", sample = "k", steps = "x - - - x@80 - - -" },
]

[[tempo]]
bar = 3
bpm = 90.0

[[tempo]]
bar = 5
bpm = 150.0
ramp = true

[[signature]]
bar = 6
num = 3
den = 4

[[marker]]
bar = 2
name = "verse"
"#;

/// (beat, length, key, velocity), the notes the song should give.
fn expected() -> Vec<(f64, f64, u8, u8)> {
    // C minor, base octave 1: degree 1 is MIDI 24, 3 is 27, 5 is 31; a "," is an octave down.
    // Four steps a bar, a beat each in 4/4; bar 7 starts at beat 23 (bars 1-5 are 4/4, bar 6 is 3/4).
    let mut v = vec![
        (0.0, 1.0, 24, 127), (1.0, 1.0, 27, 127), (2.0, 1.0, 31, 127), (3.0, 1.0, 27, 127),
        (4.0, 2.0, 24, 127), (6.0, 2.0, 31, 127),
        // the pattern in bar 3 (beat 8): two hits of a kick, the first until the second
        (8.0, 2.0, 36, 127), (10.0, 2.0, 36, 80),
    ];
    // the bar-7 clip is a 3/4 bar, so its four steps are 0.75 beat each; velocity 64 of 127
    for (b, k) in [(23.0, 31), (23.75, 31), (24.5, 19), (25.25, 19)] {
        v.push((b, 0.75, k, 64));
    }
    v
}

fn notes_of(bytes: &[u8]) -> Vec<(f64, f64, u8, u8)> {
    let mut n: Vec<_> = read_mid(bytes).unwrap().iter().map(|n| (n.start, n.len, n.key, n.vel)).collect();
    n.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
    n
}

/// The tracks of a file: for each, (tick, meta type or 0x90 for a note on, data) in order.
fn events(bytes: &[u8]) -> Vec<Vec<(u64, u8, Vec<u8>)>> {
    assert_eq!(&bytes[..4], b"MThd");
    let ntrk = u16::from_be_bytes([bytes[10], bytes[11]]) as usize;
    assert_eq!(u16::from_be_bytes([bytes[8], bytes[9]]), 1, "format 1");
    assert_eq!(u16::from_be_bytes([bytes[12], bytes[13]]), 480, "480 ticks to a quarter note");
    let mut at = 14;
    let mut out = vec![];
    for _ in 0..ntrk {
        assert_eq!(&bytes[at..at + 4], b"MTrk");
        let len = u32::from_be_bytes(bytes[at + 4..at + 8].try_into().unwrap()) as usize;
        let body = &bytes[at + 8..at + 8 + len];
        at += 8 + len;
        let (mut i, mut tick, mut ev) = (0, 0u64, vec![]);
        let vlq = |i: &mut usize| {
            let mut v = 0u64;
            loop {
                let b = body[*i];
                *i += 1;
                v = v << 7 | (b & 0x7f) as u64;
                if b & 0x80 == 0 {
                    return v;
                }
            }
        };
        while i < body.len() {
            tick += vlq(&mut i);
            let status = body[i];
            i += 1;
            if status == 0xff {
                let kind = body[i];
                i += 1;
                let l = vlq(&mut i) as usize;
                ev.push((tick, kind, body[i..i + l].to_vec()));
                i += l;
            } else {
                let l = if status & 0xf0 == 0xc0 || status & 0xf0 == 0xd0 { 1 } else { 2 };
                ev.push((tick, status & 0xf0, body[i..i + l].to_vec()));
                i += l;
            }
        }
        out.push(ev);
    }
    out
}

#[test]
fn notes_round_trip_through_import() {
    let song = Song::loads(SONG, None).unwrap();
    let m = midifile::export(&song, 1, 8).unwrap();
    assert_eq!((m.notes, m.tracks), (expected().len(), 3), "the return is no track; the muted clip is left out");
    let got = notes_of(&m.bytes);
    let mut want = expected();
    want.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.2.cmp(&b.2)));
    assert_eq!(got.len(), want.len(), "{got:?}");
    for (g, w) in got.iter().zip(&want) {
        assert!((g.0 - w.0).abs() < 1.0 / 480.0 && (g.1 - w.1).abs() < 1.0 / 480.0 && g.2 == w.2 && g.3 == w.3, "got {g:?}, want {w:?}");
    }
}

#[test]
fn the_first_track_has_the_tempo_steps_signatures_and_markers() {
    let song = Song::loads(SONG, None).unwrap();
    let m = midifile::export(&song, 1, 8).unwrap();
    let tr = events(&m.bytes);
    assert_eq!(tr.len(), 4, "the first track and one for each of lead, bass and drums");
    let name = |t: &Vec<(u64, u8, Vec<u8>)>| String::from_utf8(t.iter().find(|e| e.1 == 0x03).unwrap().2.clone()).unwrap();
    assert_eq!([name(&tr[0]), name(&tr[1]), name(&tr[2]), name(&tr[3])], ["rt", "lead", "bass", "drums"]);
    let tempos: Vec<(u64, f64)> = tr[0]
        .iter()
        .filter(|e| e.1 == 0x51)
        .map(|e| (e.0, 60_000_000.0 / (e.2[0] as u32 * 65536 + (e.2[1] as u32) * 256 + e.2[2] as u32) as f64))
        .collect();
    // 120 at the start; 90 from bar 3 (beat 8) but the ramp to 150 at bar 5 starts there, so
    // a step on each of the 8 beats from 93.75 up, then 150 at beat 16
    assert_eq!(tempos.len(), 10, "{tempos:?}");
    assert_eq!(tempos[0].0, 0);
    assert!((tempos[0].1 - 120.0).abs() < 1e-3);
    for (k, w) in tempos[1..9].iter().enumerate() {
        let want = 90.0 + 60.0 * (k as f64 + 0.5) / 8.0;
        assert_eq!(w.0, 480 * (8 + k as u64), "step {k}");
        assert!((w.1 - want).abs() < 0.01, "step {k}: {} for {want}", w.1);
    }
    assert_eq!(tempos[9].0, 480 * 16);
    assert!((tempos[9].1 - 150.0).abs() < 1e-3);
    let sigs: Vec<(u64, u8, u8)> = tr[0].iter().filter(|e| e.1 == 0x58).map(|e| (e.0, e.2[0], e.2[1])).collect();
    assert_eq!(sigs, vec![(0, 4, 2), (480 * 20, 3, 2)]);
    let marks: Vec<(u64, String)> = tr[0].iter().filter(|e| e.1 == 0x06).map(|e| (e.0, String::from_utf8(e.2.clone()).unwrap())).collect();
    assert_eq!(marks, vec![(480 * 4, "verse".to_string())]);
    // the drum hits are on channel 10 (status 0x99)
    assert!(m.bytes.contains(&0x99));
    assert!(tr[3].iter().filter(|e| e.1 == 0x90).count() == 2);
}

#[test]
fn a_range_starts_at_tick_zero_and_keeps_its_tempo_and_signature() {
    let song = Song::loads(SONG, None).unwrap();
    // bars 6-8: 3/4 from the start; the tempo is the ramp's end, 150; the lead has no notes there
    let m = midifile::export(&song, 6, 8).unwrap();
    let tr = events(&m.bytes);
    let tempos: Vec<_> = tr[0].iter().filter(|e| e.1 == 0x51).collect();
    assert_eq!(tempos.len(), 1);
    assert_eq!((tempos[0].0, 60_000_000 / (tempos[0].2[0] as u32 * 65536 + tempos[0].2[1] as u32 * 256 + tempos[0].2[2] as u32)), (0, 150));
    let sigs: Vec<_> = tr[0].iter().filter(|e| e.1 == 0x58).map(|e| (e.0, e.2[0], e.2[1])).collect();
    assert_eq!(sigs, vec![(0, 3, 2)]);
    // bar 7 starts 3 beats in
    let n = notes_of(&m.bytes);
    assert_eq!(n.len(), 4);
    assert!((n[0].0 - 3.0).abs() < 1e-9, "{n:?}");
    // a range outside the song is refused
    assert!(midifile::export(&song, 5, 9).unwrap_err().contains("not in the song"));
}

#[test]
fn notes_are_cut_at_the_range() {
    let song = Song::loads(SONG, None).unwrap();
    // bar 1 only: the lead's first four notes
    let n = notes_of(&midifile::export(&song, 1, 1).unwrap().bytes);
    assert_eq!(n.iter().map(|x| x.2).collect::<Vec<_>>(), vec![24, 27, 31, 27]);
    // bar 3 only: the first drum hit, which starts at tick 0
    let n = notes_of(&midifile::export(&song, 3, 3).unwrap().bytes);
    assert_eq!(n.len(), 2);
    assert_eq!(n[0].0, 0.0);
}
