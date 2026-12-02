//! Loops (`export ... loop`): bars `first..=last` rendered so the audio plays on repeat with no
//! gap and no jump. The song holds only what those bars play (the caller cuts it). The render goes
//! on past the last bar for the tail (reverb, releases, held notes), and the tail is added onto
//! the start, where the next pass of the loop would hear it. The master stage runs on the loop
//! played three times and keeps the middle pass, so its limiter and gain are the same at both ends.

use crate::cache::RenderCache;
use crate::mapping::SR;
use crate::master::{a2db, lufs, master_stage_params, peak};
use crate::render::{genre_target_lufs, render_song_ctl, song_bar_levels, RenderConfig, RenderRequest, Rendered, Stereo, TAIL_S};
use crate::resample::true_peak_db;
use crate::samples::SampleSource;
use music_model::song::Song;

/// The longest tail a loop takes, in seconds.
pub const MAX_TAIL_S: f64 = 60.0;
/// The tail a loop takes when none is given, in seconds: long enough for a hall's reverb.
pub const DEFAULT_TAIL_S: f64 = 10.0;
/// The length of the stretch at the end of the tail whose level `LoopRender::end_db` reports.
const END_S: f64 = 0.1;

/// A rendered loop.
pub struct LoopRender {
    /// Bars `first..=last`, the tail added onto the start, mastered when asked.
    pub rendered: Rendered,
    /// Seconds of tail added onto the start.
    pub tail_s: f64,
    /// The level of the last `END_S` of the tail before the master, dBFS. Above about -60 the
    /// sound was still going on where the tail was cut.
    pub end_db: f64,
}

/// Frames in bars `first..=last`, as the render places them.
pub fn loop_frames(song: &Song, first: i64, last: i64) -> usize {
    let at = |bar: i64| (song.bar_time(bar as f64) * SR).round() as i64;
    (at(last + 1) - at(first)).max(0) as usize
}

/// `y` as `n` frames, with every frame past `n` added onto frame `i mod n`.
pub fn fold(y: &Stereo, n: usize) -> Stereo {
    let mut out: Stereo = [vec![0f32; n], vec![0f32; n]];
    if n == 0 {
        return out;
    }
    for (o, x) in out.iter_mut().zip(y) {
        for (i, v) in x.iter().enumerate() {
            o[i % n] += *v;
        }
    }
    out
}

/// The master stage of a loop: run on three passes, the middle one kept.
fn master_loop(y: &Stereo, target: f64) -> (Stereo, crate::master::MasterInfo, Option<crate::master::MasterParams>) {
    let n = y[0].len();
    let three: Stereo = [y[0].repeat(3), y[1].repeat(3)];
    let (m, info, params) = master_stage_params([&three[0], &three[1]], target);
    ([m[0][n..2 * n].to_vec(), m[1][n..2 * n].to_vec()], info, params)
}

/// RMS level of the last `END_S` of `y`, dBFS.
fn end_level(y: &Stereo) -> f64 {
    let len = y[0].len().min(y[1].len());
    let k = ((END_S * SR) as usize).min(len);
    if k == 0 {
        return f64::NEG_INFINITY;
    }
    let s: f64 = y.iter().map(|c| c[len - k..len].iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>()).sum();
    10.0 * (s / (2 * k) as f64).max(1e-24).log10()
}

/// Render bars `first..=last` of `song` as a loop with `tail_s` seconds of tail, keeping every
/// track's stem. `song` must hold only what those bars play: anything after `last` would be
/// heard in the tail. `go_on` is `render_song_ctl`'s hook.
#[allow(clippy::too_many_arguments)]
pub fn render_loop(
    song: &Song,
    samples: &mut dyn SampleSource,
    cfg: &RenderConfig,
    first: i64,
    last: i64,
    tail_s: f64,
    master: bool,
    cache: Option<&mut RenderCache>,
    go_on: &mut dyn FnMut(f64) -> bool,
) -> Result<LoopRender, String> {
    if !(tail_s.is_finite() && tail_s > 0.0 && tail_s <= MAX_TAIL_S) {
        return Err(format!("A loop's tail is more than 0 and at most {} seconds.", MAX_TAIL_S));
    }
    if !(1 <= first && first <= last && last <= song.info.bars) {
        return Err(format!("bars {first}-{last}: the song has bars 1-{}", song.info.bars));
    }
    let n = loop_frames(song, first, last);
    // empty bars after the loop hold the tail; the render adds TAIL_S after the song's last bar
    let end = song.bar_time((last + 1) as f64);
    let mut extra = 0i64;
    while song.bar_time((last + 1 + extra) as f64) - end + TAIL_S < tail_s {
        extra += 1;
    }
    let mut long = song.clone();
    long.info.bars = last + extra;
    let bars = long.info.bars;
    long.info.sections.retain(|s| s.bars[0] <= bars);
    for s in &mut long.info.sections {
        s.bars[1] = s.bars[1].min(bars);
    }
    let req = RenderRequest { first, last: last + extra, stems: true, master: false };
    let mut r = render_song_ctl(&long, samples, cfg, &req, cache, go_on)?;
    let keep = n + (tail_s * SR).round() as usize;
    let cut = |y: &mut Stereo| {
        for c in y.iter_mut() {
            c.truncate(keep);
        }
    };
    cut(&mut r.premaster);
    for y in r.stems.values_mut() {
        cut(y);
    }
    let tail_frames = r.premaster[0].len().saturating_sub(n);
    let end_db = end_level(&r.premaster);
    r.premaster = fold(&r.premaster, n);
    for y in r.stems.values_mut() {
        *y = fold(y, n);
    }
    r.first = first;
    r.last = last;
    r.premaster_lufs = lufs([&r.premaster[0], &r.premaster[1]]);
    r.premaster_peak = a2db(peak([&r.premaster[0], &r.premaster[1]]) as f64);
    if master {
        let target = genre_target_lufs(cfg, &song.info.genre)?;
        let (y, info, params) = master_loop(&r.premaster, target);
        r.audio = y;
        r.master = Some(info);
        r.master_params = params;
    } else {
        r.audio = r.premaster.clone();
        r.master = None;
        r.master_params = None;
    }
    r.lufs = lufs([&r.audio[0], &r.audio[1]]);
    r.true_peak = true_peak_db([&r.audio[0], &r.audio[1]]);
    r.bars = song_bar_levels(song, [&r.audio[0], &r.audio[1]], first);
    Ok(LoopRender { rendered: r, tail_s: tail_frames as f64 / SR, end_db })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_adds_the_tail_onto_the_start() {
        let y: Stereo = [vec![1.0, 2.0, 3.0, 4.0, 10.0, 20.0, 100.0], vec![0.0; 7]];
        let f = fold(&y, 3);
        // frames 3.. land on 0, 1, 2, 0, ...
        assert_eq!(f[0], vec![1.0 + 4.0 + 100.0, 2.0 + 10.0, 3.0 + 20.0]);
        assert_eq!(f[1], vec![0.0; 3]);
    }

    #[test]
    fn fold_of_a_short_signal_pads_with_silence() {
        let y: Stereo = [vec![1.0], vec![2.0]];
        assert_eq!(fold(&y, 3), [vec![1.0, 0.0, 0.0], vec![2.0, 0.0, 0.0]]);
    }

    #[test]
    fn a_ringing_tone_folded_joins_without_a_jump() {
        // a tone struck at the loop's start rings on past its end; on repeat, the step from the
        // loop's last frame to its first is no bigger than the steps inside it
        let n = 4800;
        let len = n + 9600;
        let tone: Vec<f32> = (0..len).map(|i| ((i as f32) * 0.05).sin() * (-(i as f32) / 6000.0).exp()).collect();
        let f = fold(&[tone.clone(), tone.clone()], n);
        let expect0: f32 = [0, n, 2 * n].iter().map(|j| tone[*j]).sum();
        assert!((f[0][0] - expect0).abs() < 1e-6);
        let step_at_join = (f[0][0] - f[0][n - 1]).abs();
        let biggest_inside = f[0].windows(2).map(|w| (w[1] - w[0]).abs()).fold(0f32, f32::max);
        assert!(step_at_join <= biggest_inside + 1e-6, "join {step_at_join}, inside at most {biggest_inside}");
    }

    #[test]
    fn the_master_of_a_loop_is_the_same_at_both_ends() {
        // a loud loop, loud at both ends: the master's gain at the join is the gain inside it
        let n = 48000;
        let wave = |k: f32| -> Vec<f32> { (0..n).map(|i| 0.9 * (std::f32::consts::TAU * k * i as f32 / n as f32).cos()).collect() };
        let y: Stereo = [wave(50.0), wave(75.0)];
        let (m, _, _) = master_loop(&y, -9.0);
        assert_eq!(m[0].len(), n);
        let g_start = m[0][0] / y[0][0];
        let g_end = m[0][n - 960] / y[0][n - 960];
        assert!((g_start - g_end).abs() < 0.01, "gain at the start {g_start}, near the end {g_end}");
    }
}
