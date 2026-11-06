//! The note-clip instrument against a line-by-line port of edit.play_notes (offline, it knows
//! the whole clip), through the engine with odd block sizes.

use engine::clip::{AudioData, ClipSet, Note, NoteClip};
use engine::graph::{GraphSpec, MasterStage, NodeSpec};
use engine::render::{render, RenderOptions};
use engine::time::TempoMap;
use songrender::notes::{NotePlayer, Program};
use std::sync::Arc;

const SR: f64 = 48000.0;

/// edit.play_notes, events (start frame, end frame, midi, gain), sorted by start.
fn play_notes(src: &AudioData, root: f64, events: &[(i64, i64, f64, f32)], glide_ms: f64, release_ms: f64, n: usize) -> [Vec<f32>; 2] {
    let mut out = [vec![0f32; n], vec![0f32; n]];
    if events.is_empty() {
        return out;
    }
    let mut chains: Vec<Vec<(i64, i64, f64, f32)>> = vec![];
    let mut cur = vec![events[0]];
    for e in &events[1..] {
        let p = cur.last().unwrap();
        if glide_ms > 0.0 && e.0 <= p.1 {
            cur.push(*e);
        } else {
            chains.push(cur);
            cur = vec![*e];
        }
    }
    chains.push(cur);
    let rel = (release_ms / 1000.0 * SR) as i64;
    let choke = (0.003 * SR) as i64;
    let gl = ((glide_ms / 1000.0 * SR) as i64).max(1);
    let m_src = src.frames();
    for (ci, ch) in chains.iter().enumerate() {
        let a = ch[0].0;
        let off = ch.last().unwrap().1;
        let mut b = off + rel;
        if ci + 1 < chains.len() {
            b = b.min(chains[ci + 1][0].0 + choke);
        }
        b = b.min(n as i64);
        if b <= a {
            continue;
        }
        let l = (b - a) as usize;
        let mut pitch = vec![ch[0].2; l];
        for w in ch.windows(2) {
            let (prev, e) = (w[0], w[1]);
            let k0 = (e.0 - a) as usize;
            if k0 >= l {
                break;
            }
            let k1 = l.min(k0 + gl as usize);
            for (j, k) in (k0..k1).enumerate() {
                pitch[k] = prev.2 + (e.2 - prev.2) * (j as f64 + 1.0) / gl as f64;
            }
            for p in pitch.iter_mut().skip(k1) {
                *p = e.2;
            }
        }
        let mut env = vec![1f32; l];
        let r0 = (off - a) as usize;
        if r0 < l {
            let m = l - r0;
            for (j, v) in env[r0..].iter_mut().enumerate() {
                *v = if rel > 0 { if m <= 1 { 1.0 } else { (1.0 - j as f64 / (m - 1) as f64) as f32 } } else { 0.0 };
            }
        }
        if ci + 1 < chains.len() {
            let c0 = chains[ci + 1][0].0 - a;
            if c0 >= 0 && (c0 as usize) < l {
                let mm = l - c0 as usize;
                for (j, v) in env[c0 as usize..].iter_mut().enumerate() {
                    *v *= if mm <= 1 { 1.0 } else { (1.0 - j as f64 / (mm - 1) as f64) as f32 };
                }
            }
        }
        let att = l.min((0.0005 * SR) as usize);
        for (j, v) in env[..att].iter_mut().enumerate() {
            *v *= (j as f64 / att as f64) as f32;
        }
        let mut pos = 0f64;
        for k in 0..l {
            let ok = pos < (m_src - 1) as f64;
            let (yl, yr) = if ok {
                let i = pos.floor() as usize;
                let f = (pos - i as f64) as f32;
                let j = (i + 1).min(m_src - 1);
                (src.left()[i] * (1.0 - f) + src.left()[j] * f, src.right()[i] * (1.0 - f) + src.right()[j] * f)
            } else {
                (0.0, 0.0)
            };
            let g = env[k] * ch[0].3;
            out[0][a as usize + k] += yl * g;
            out[1][a as usize + k] += yr * g;
            pos += 2f64.powf((pitch[k] - root) / 12.0);
        }
    }
    out
}

fn source() -> Arc<AudioData> {
    // a decaying stereo tone with some noise: pitch shifts show
    let n = 30000;
    let mut s = 12345u32;
    let mut l = vec![];
    let mut r = vec![];
    for i in 0..n {
        s = s.wrapping_mul(1664525).wrapping_add(1013904223);
        let nz = (s >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
        let t = i as f64 / SR;
        let e = (-t * 3.0).exp() as f32;
        l.push(e * ((2.0 * std::f64::consts::PI * 220.0 * t).sin() as f32 * 0.5 + nz * 0.1));
        r.push(e * ((2.0 * std::f64::consts::PI * 330.0 * t).sin() as f32 * 0.4 + nz * 0.1));
    }
    Arc::new(AudioData::stereo(l, r))
}

fn run(notes: &[(u64, u64, u8)], glide_ms: f64, release_ms: f64, n: usize, block: usize) -> ([Vec<f32>; 2], [Vec<f32>; 2]) {
    let src = source();
    let root = 57.3;
    let gain = 0.7f32;
    let vel = 100.0 / 127.0;
    let prog = Program { data: src.clone(), root, glide_ms, release_ms, gain: 1.0 };
    let np = NotePlayer::new(vec![prog], &[0]);
    let mut spec = GraphSpec::new(SR, block, TempoMap::constant(SR, 140.0));
    spec.master = MasterStage { gain_db: 0.0, ceiling_dbtp: None };
    let mut node = NodeSpec::new(1, "t");
    node.instrument = Some(engine::graph::DeviceSlot::new(1, np));
    let start = 1000i64;
    node.clips = Arc::new(ClipSet {
        audio: vec![],
        notes: vec![NoteClip::new(start, n as u64, notes.iter().map(|(s, l, k)| Note { start: *s, length: *l, key: *k, velocity: vel, channel: 0 }).collect())],
    });
    node.volume_db = 20.0 * (gain as f64).log10() as f32;
    spec.nodes.push(node);
    spec.nodes.push(NodeSpec::master());
    let total = n + 4000;
    let r = render(spec, &RenderOptions::frames(start, start + total as i64)).unwrap();
    let evs: Vec<(i64, i64, f64, f32)> = notes.iter().map(|(s, l, k)| (*s as i64, (*s + *l).min(n as u64) as i64, *k as f64, vel * gain)).collect();
    let want = play_notes(&src, root, &evs, glide_ms, release_ms, total);
    (r.audio, want)
}

fn worst(a: &[Vec<f32>; 2], b: &[Vec<f32>; 2]) -> (f32, usize) {
    let mut w = (0f32, 0);
    for c in 0..2 {
        for i in 0..a[c].len().min(b[c].len()) {
            let d = (a[c][i] - b[c][i]).abs();
            if d > w.0 {
                w = (d, i);
            }
        }
    }
    w
}

#[test]
fn restarts_chokes_and_releases_match_play_notes() {
    // touching notes, a gap longer than the release, overlapping notes, a note cut at the end
    let notes = [(0, 4000, 60), (4000, 3000, 64), (9000, 2000, 55), (10500, 3000, 67), (15000, 6000, 62)];
    for block in [512, 37, 16] {
        let (got, want) = run(&notes, 0.0, 30.0, 18000, block);
        let (d, at) = worst(&got, &want);
        assert!(d < 1e-6, "block {block}: off by {d} at frame {at}");
    }
}

#[test]
fn glides_match_play_notes() {
    let notes = [(0, 4000, 60), (4000, 3000, 64), (7000, 2000, 55), (8000, 3000, 67), (14000, 4000, 62), (18000, 3000, 62)];
    for block in [512, 129] {
        let (got, want) = run(&notes, 40.0, 30.0, 22000, block);
        let (d, at) = worst(&got, &want);
        assert!(d < 1e-6, "block {block}: off by {d} at frame {at}");
    }
}

#[test]
fn a_short_gap_differs_only_inside_the_release() {
    // the one case play_notes sees ahead: a restart 500 frames into a 1440-frame release
    let notes = [(0, 4000, 60), (4500, 3000, 64)];
    let (got, want) = run(&notes, 0.0, 30.0, 9000, 512);
    let (d, at) = worst(&got, &want);
    assert!((4000..4500 + 144).contains(&at) || d < 1e-6, "worst at {at}");
    // the same outside [note off, restart + choke)
    for c in 0..2 {
        for i in (0..4000).chain(4644..9000) {
            assert!((got[c][i] - want[c][i]).abs() < 1e-6, "frame {i}");
        }
    }
}
