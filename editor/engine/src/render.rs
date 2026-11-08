//! Offline render: the same processor as playback, run as fast as the machine allows. A render of
//! a range gives the numbers playback gives from the same start (tests/identity.rs checks it bit
//! for bit).
//!
//! The render starts `preroll` frames before the range so tails, compressors and clips that began
//! earlier flow in, runs `tail` frames past it, and removes the graph latency so frame 0 of the
//! result is the range start. Stems are each node's post-fader output, aligned the same way.

use crate::graph::{build_fresh, Graph, GraphError, GraphSpec, NodeId};
use crate::process::{Bin, Processor};
use crate::time::TempoMap;
use std::path::Path;
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct RenderOptions {
    /// Timeline frames [start, end) to render.
    pub start: i64,
    pub end: i64,
    pub preroll: u64,
    pub tail: u64,
    /// Nodes whose post-fader output to keep.
    pub stems: Vec<NodeId>,
    /// Worker threads besides the rendering thread.
    pub threads: usize,
}

impl RenderOptions {
    pub fn frames(start: i64, end: i64) -> RenderOptions {
        RenderOptions { start, end, preroll: 0, tail: 0, stems: vec![], threads: 0 }
    }

    /// Bars first..=last (1-based, as the song file counts them), with `preroll_bars` before and
    /// `tail_s` seconds after.
    pub fn bars(tempo: &TempoMap, first: i64, last: i64, preroll_bars: i64, tail_s: f64) -> RenderOptions {
        let start = tempo.frame_of_bar(first - 1);
        let end = tempo.frame_of_bar(last);
        let pre = (start - tempo.frame_of_bar((first - 1 - preroll_bars).max(0))).max(0) as u64;
        RenderOptions { start, end, preroll: pre, tail: (tail_s * tempo.sample_rate()).round() as u64, stems: vec![], threads: 0 }
    }
}

pub struct Stem {
    pub node: NodeId,
    pub name: String,
    pub audio: [Vec<f32>; 2],
}

pub struct RenderResult {
    pub sample_rate: f64,
    /// The master output, planar stereo, frame 0 = the range start.
    pub audio: [Vec<f32>; 2],
    pub stems: Vec<Stem>,
    /// Graph latency that was removed.
    pub latency: u32,
    pub seconds: f64,
    /// Integrated loudness (BS.1770) and true peak (4x) of `audio`.
    pub lufs: f64,
    pub true_peak_db: f64,
}

impl RenderResult {
    /// Audio seconds rendered per second of wall time.
    pub fn speed(&self) -> f64 {
        self.audio[0].len() as f64 / self.sample_rate / self.seconds.max(1e-9)
    }

    pub fn interleaved(audio: &[Vec<f32>; 2]) -> Vec<f32> {
        audio[0].iter().zip(&audio[1]).flat_map(|(l, r)| [*l, *r]).collect()
    }

    /// Write 32-bit float WAV.
    pub fn write_wav(path: &Path, audio: &[Vec<f32>; 2], sample_rate: f64) -> Result<(), String> {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))?;
        }
        let spec = hound::WavSpec { channels: 2, sample_rate: sample_rate.round() as u32, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
        let mut w = hound::WavWriter::create(path, spec).map_err(|e| format!("{}: {e}", path.display()))?;
        for (l, r) in audio[0].iter().zip(&audio[1]) {
            w.write_sample(*l).map_err(|e| e.to_string())?;
            w.write_sample(*r).map_err(|e| e.to_string())?;
        }
        w.finalize().map_err(|e| e.to_string())
    }
}

/// Build the spec and render it.
pub fn render(spec: GraphSpec, opts: &RenderOptions) -> Result<RenderResult, GraphError> {
    let g = build_fresh(spec)?;
    render_graph(g, opts)
}

/// Render a built graph (all its devices new).
pub fn render_graph(g: Graph, opts: &RenderOptions) -> Result<RenderResult, GraphError> {
    render_graph_with(g, opts, &mut |_, _| true)
}

/// The error `render_graph_with` returns when its `go_on` hook said stop.
pub const CANCELLED: &str = "cancelled";

/// `render_graph` with a hook called after every block with (frames done, frames in all). When
/// it returns false the render stops with `GraphError(CANCELLED)`.
pub fn render_graph_with(g: Graph, opts: &RenderOptions, go_on: &mut dyn FnMut(usize, usize) -> bool) -> Result<RenderResult, GraphError> {
    if opts.end <= opts.start {
        return Err(GraphError("the render range is empty".into()));
    }
    let t0 = Instant::now();
    let sr = g.sample_rate;
    let block = g.max_block;
    let lat = g.latency as usize;
    let stem_idx: Vec<(NodeId, usize, usize)> = opts
        .stems
        .iter()
        .map(|id| match g.index_of(*id) {
            Some(i) => Ok((*id, i, g.node_latency(*id).unwrap() as usize)),
            None => Err(GraphError(format!("stem node {} is not in the graph", id.0))),
        })
        .collect::<Result<_, _>>()?;
    let names: Vec<String> = stem_idx.iter().map(|(id, _, _)| g.node_name(*id).unwrap()).collect();
    let mut p = Processor::new(Bin::Drop, opts.threads, false);
    p.set_graph(Box::new(g));
    let start = opts.start - opts.preroll as i64;
    p.seek(start);
    p.play();
    let want = (opts.end - opts.start) as usize + opts.tail as usize;
    let pre = opts.preroll as usize;
    let total = pre + want + lat;
    let mut out = [Vec::with_capacity(total), Vec::with_capacity(total)];
    let mut stems: Vec<[Vec<f32>; 2]> = stem_idx.iter().map(|_| [Vec::with_capacity(total), Vec::with_capacity(total)]).collect();
    let mut bl = vec![0f32; block];
    let mut br = vec![0f32; block];
    let mut done = 0;
    while done < total {
        let n = (total - done).min(block);
        p.process(&mut bl[..n], &mut br[..n]);
        out[0].extend_from_slice(&bl[..n]);
        out[1].extend_from_slice(&br[..n]);
        for (k, (_, i, _)) in stem_idx.iter().enumerate() {
            let s = p.node_post(*i);
            stems[k][0].extend_from_slice(&s[0][..n]);
            stems[k][1].extend_from_slice(&s[1][..n]);
        }
        done += n;
        if !go_on(done, total) {
            return Err(GraphError(CANCELLED.into()));
        }
    }
    let cut = |v: &[Vec<f32>; 2], skip: usize| -> [Vec<f32>; 2] { [v[0][skip..skip + want].to_vec(), v[1][skip..skip + want].to_vec()] };
    let audio = cut(&out, pre + lat);
    let stems = stem_idx
        .iter()
        .zip(stems.iter())
        .zip(names)
        .map(|(((id, _, l), s), name)| Stem { node: *id, name, audio: cut(s, pre + *l) })
        .collect();
    let seconds = t0.elapsed().as_secs_f64();
    let lr = RenderResult::interleaved(&audio);
    let lufs = crate::loudness::integrated_lufs(&lr, sr.round() as u32);
    let tp = crate::limiter::true_peak(&lr, 4, 12);
    Ok(RenderResult { sample_rate: sr, audio, stems, latency: lat as u32, seconds, lufs, true_peak_db: 20.0 * (tp.max(1e-12) as f64).log10() })
}

/// The master gain that brings the limited mix to `target_lufs`: core's `master::estimate`
/// method (start at target - loudness, step until within 0.2 LU), on planar audio.
pub fn master_gain_for(audio: &[Vec<f32>; 2], sample_rate: f64, target_lufs: f64, ceiling_dbtp: f32) -> (f32, f64) {
    use crate::limiter::{db2a, Limiter};
    use crate::loudness::{integrated_lufs, limit_master_gain};
    let sr = sample_rate.round() as u32;
    let lr = RenderResult::interleaved(audio);
    let before = integrated_lufs(&lr, sr);
    if !before.is_finite() {
        return (0.0, before);
    }
    let mut g = limit_master_gain(((target_lufs - before) as f32) as f64) as f32;
    let mut after = before;
    for _ in 0..8 {
        let y = Limiter::with_detector(sr, ceiling_dbtp, 4, 12).run_all(&lr, db2a(g));
        after = integrated_lufs(&y, sr);
        if (after - target_lufs).abs() <= 0.2 {
            break;
        }
        let next = limit_master_gain((g + (target_lufs - after) as f32) as f64) as f32;
        if next == g {
            break; // at the limit and short of the target
        }
        g = next;
    }
    (g, after)
}
