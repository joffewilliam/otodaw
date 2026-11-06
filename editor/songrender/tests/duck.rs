//! The sidechain duck against a port of render._duck, through the engine (latency compensated),
//! with the block grid starting off the render start.

use engine::clip::{AudioClip, AudioData, ClipSet};
use engine::graph::{DeviceSlot, GraphSpec, MasterStage, NodeId, NodeSpec, Output, Tap};
use engine::render::{render, RenderOptions};
use engine::time::TempoMap;
use songrender::duck::Duck;
use std::sync::Arc;

const SR: f64 = 48000.0;

/// render._duck: per-sample gain for a key signal (both channels), blocks from frame 0.
fn duck_gain(key: &[Vec<f32>; 2], depth: f64, att: f64, rel: f64) -> Vec<f32> {
    let n = key[0].len();
    let blk = 32;
    let nb = n.div_ceil(blk);
    let mut lv = vec![0f32; nb];
    for i in 0..n {
        lv[i / blk] = lv[i / blk].max(key[0][i].abs().max(key[1][i].abs()));
    }
    let aa = (-(blk as f64) / (SR * att.max(0.01) / 1000.0)).exp();
    let ar = (-(blk as f64) / (SR * rel.max(0.1) / 1000.0)).exp();
    let mut g = lv[0] as f64;
    let mut out = vec![0f32; n];
    for (b, &t) in lv.iter().enumerate() {
        let t = t as f64;
        g = if t > g { aa * g + (1.0 - aa) * t } else { ar * g + (1.0 - ar) * t };
        let amt = ((20.0 * g.max(1e-12).log10() + 40.0) / 34.0).clamp(0.0, 1.0);
        let db = (-depth * amt) as f32;
        let a = 10f64.powf(db as f64 / 20.0) as f32;
        for v in out.iter_mut().skip(b * blk).take(blk) {
            *v = a;
        }
    }
    out
}

fn key_signal(n: usize) -> [Vec<f32>; 2] {
    // kick-like bursts every 6000 frames, decaying, louder on the left
    let mut l = vec![0f32; n];
    let mut r = vec![0f32; n];
    for i in 0..n {
        let k = i % 6000;
        let e = (-(k as f64) / 900.0).exp() as f32;
        let s = (2.0 * std::f64::consts::PI * 55.0 * k as f64 / SR).sin() as f32;
        l[i] = 0.9 * e * s;
        r[i] = 0.6 * e * s;
    }
    [l, r]
}

#[test]
fn duck_matches_render_py() {
    let n = 40000;
    let start = 700i64; // the duck's window (and block grid) starts here, not at 0
    let key = key_signal(n);
    for (block, depth, att, rel) in [(512, 6.0, 1.0, 120.0), (100, 12.0, 5.0, 60.0), (16, 3.0, 0.0, 300.0)] {
        let mut spec = GraphSpec::new(SR, block, TempoMap::constant(SR, 140.0));
        spec.master = MasterStage { gain_db: 0.0, ceiling_dbtp: None };
        let mut k = NodeSpec::new(1, "key");
        k.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(start, Arc::new(AudioData::stereo(key[0].clone(), key[1].clone())))], notes: vec![] });
        k.output = Output::None;
        let mut x = NodeSpec::new(2, "x");
        let dc = vec![0.5f32; n];
        x.clips = Arc::new(ClipSet { audio: vec![AudioClip::new(start, Arc::new(AudioData::stereo(dc.clone(), dc)))], notes: vec![] });
        x.inserts.push(DeviceSlot::new(10, Duck::new(depth, att, rel, start)).sidechain(NodeId(1), Tap::PreFader));
        spec.nodes.push(k);
        spec.nodes.push(x);
        spec.nodes.push(NodeSpec::master());
        let r = render(spec, &RenderOptions::frames(start, start + n as i64)).unwrap();
        let want = duck_gain(&key, depth, att, rel);
        for i in 0..n {
            for c in 0..2 {
                let d = (r.audio[c][i] - 0.5 * want[i]).abs();
                assert!(d < 1e-6, "block {block} depth {depth}: frame {i} got {} want {}", r.audio[c][i], 0.5 * want[i]);
            }
        }
    }
}
