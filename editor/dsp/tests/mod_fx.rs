//! Tremolo, auto-pan, mid/side, step gate and tape: what each one does, measured.
//!
//! The gain of an effect is read from a constant input of 1.0, so the output is the gain.
//! Run: cargo test -p music-dsp --test mod_fx

use dsp::spec;
use dsp::testutil::*;
use engine::device::{Device, Event, ProcessCtx};
use engine::time::{SigChange, TempoChange, TempoMap, Transport};

const SR: f64 = 48000.0;

fn dev(spec_text: &str) -> Box<dyn Device> {
    let mut d = spec::parse(spec_text).unwrap_or_else(|e| panic!("{spec_text}: {e}"));
    d.prepare(SR, 4096);
    d
}

fn dc(n: usize) -> [Vec<f32>; 2] {
    [vec![1.0; n], vec![1.0; n]]
}

/// Run in blocks, setting the transport for each block with `at(first frame, transport)`.
fn run_t(d: &mut dyn Device, x: &[Vec<f32>; 2], block: usize, at: &dyn Fn(usize, &mut Transport)) -> [Vec<f32>; 2] {
    let n = x[0].len();
    let mut out = [vec![0f32; n], vec![0f32; n]];
    let mut t = transport(SR, 120.0);
    let mut pos = 0;
    while pos < n {
        let m = block.min(n - pos);
        at(pos, &mut t);
        let (ol, or) = out.split_at_mut(1);
        d.process(ProcessCtx {
            frames: m,
            input: [&x[0][pos..pos + m], &x[1][pos..pos + m]],
            output: [&mut ol[0][pos..pos + m], &mut or[0][pos..pos + m]],
            sidechain: None,
            events: &[],
            automation: &[],
            transport: &t,
        });
        pos += m;
    }
    out
}

/// The transport of a tempo map at a frame.
fn map_at(map: &TempoMap) -> impl Fn(usize, &mut Transport) + '_ {
    move |pos, t| map.transport_at(pos as i64, true, t)
}

fn steady_map(bpm: f64) -> TempoMap {
    TempoMap::constant(SR, bpm)
}

fn ramp_map() -> TempoMap {
    TempoMap::new(SR, &[TempoChange::step(0.0, 100.0), TempoChange { beat: 16.0, bpm: 200.0, ramp: true }], &[SigChange { bar: 0, num: 4, den: 4 }]).unwrap()
}

/// Rising crossings of `level`, as fractional frames.
fn rising(g: &[f32], level: f32) -> Vec<f64> {
    let mut z = vec![];
    for i in 1..g.len() {
        if g[i - 1] < level && g[i] >= level {
            z.push(i as f64 - 1.0 + ((level - g[i - 1]) / (g[i] - g[i - 1])) as f64);
        }
    }
    z
}

fn mean(x: &[f32]) -> f64 {
    x.iter().map(|&v| v as f64).sum::<f64>() / x.len() as f64
}

fn minmax(x: &[f32]) -> (f32, f32) {
    x.iter().fold((f32::MAX, f32::MIN), |m, &v| (m.0.min(v), m.1.max(v)))
}

fn max_step(x: &[f32]) -> f32 {
    x.windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()))
}

/// The rate in Hz of a periodic gain: rising crossings of its mean, first to last.
fn rate_of(g: &[f32]) -> f64 {
    let m = mean(g) as f32;
    let z = rising(g, m);
    (z.len() - 1) as f64 * SR / (z[z.len() - 1] - z[0])
}

// ===================================================================================== tremolo

#[test]
fn tremolo_depth_and_rate_are_what_was_set() {
    for depth in [0.25, 0.5, 1.0] {
        for rate in [1.0, 4.0, 9.0] {
            let mut d = dev(&format!("tremolo rate={rate}Hz depth={}", depth * 100.0 / 100.0));
            let y = run(d.as_mut(), &dc(SR as usize * 4), SR);
            let g = &y[0][SR as usize..];
            let (lo, hi) = minmax(g);
            assert!(((hi - lo) as f64 - depth).abs() < 0.01, "depth {depth} rate {rate}: swing {}", hi - lo);
            assert!(hi <= 1.0 + 1e-6, "the gain never goes above 1: {hi}");
            assert!((mean(g) - (1.0 - depth / 2.0)).abs() < 0.01, "mean {}", mean(g));
            let r = rate_of(g);
            assert!((r - rate).abs() < rate * 0.01, "rate {rate}: measured {r}");
        }
    }
}

#[test]
fn tremolo_shapes_have_their_own_spread() {
    // the RMS of the swing around the mean, as a share of the depth: sine 0.3536, triangle 0.2887, square 0.5
    for (shape, want) in [("sine", 0.35355), ("triangle", 0.28868), ("square", 0.5)] {
        let mut d = dev(&format!("tremolo rate=2Hz depth=100% shape={shape}"));
        let y = run(d.as_mut(), &dc(SR as usize * 4), SR);
        let g = &y[0][SR as usize..];
        let m = mean(g);
        let rms = (g.iter().map(|&v| (v as f64 - m).powi(2)).sum::<f64>() / g.len() as f64).sqrt();
        assert!((rms - want).abs() < 0.015, "{shape}: spread {rms}, expected {want}");
    }
}

#[test]
fn tremolo_square_has_soft_edges() {
    let mut d = dev("tremolo rate=5Hz depth=100% shape=square");
    let y = run(d.as_mut(), &dc(SR as usize * 2), SR);
    let s = max_step(&y[0]);
    assert!(s < 0.06, "a square edge jumps by {s} in one frame");
    let (lo, hi) = minmax(&y[0][4800..]);
    assert!(lo < 0.01 && hi > 0.99, "the square still reaches both ends: {lo} {hi}");
}

#[test]
fn tremolo_stereo_phase_offsets_the_right_channel() {
    let mut d = dev("tremolo rate=3Hz depth=80% phase=180");
    let y = run(d.as_mut(), &dc(SR as usize * 2), SR);
    // opposite phase: the two gains add to a steady 2 - depth
    for i in 9600..y[0].len() {
        let s = y[0][i] + y[1][i];
        assert!((s as f64 - 1.2).abs() < 0.01, "frame {i}: {s}");
    }
    // 90 degrees: the right channel is a quarter cycle behind the left
    let mut d = dev("tremolo rate=2Hz depth=100% phase=90");
    let y = run(d.as_mut(), &dc(SR as usize * 3), SR);
    let a = rising(&y[0][48000..], 0.5);
    let b = rising(&y[1][48000..], 0.5);
    let ahead = (a[0] - b[0]).rem_euclid(SR / 2.0);
    let want = SR / 2.0 / 4.0;
    assert!((ahead - want).abs() < 40.0, "the right channel is {ahead} frames ahead of the left, expected {want}");
    // 0 degrees: the channels are the same
    let mut d = dev("tremolo rate=2Hz depth=100%");
    let y = run(d.as_mut(), &dc(SR as usize), SR);
    assert!(y[0] == y[1]);
}

#[test]
fn tremolo_synced_follows_the_note_and_the_tempo() {
    // an eighth note at 120 BPM is 4 Hz; a quarter note at 90 BPM is 1.5 Hz
    let mut d = dev("tremolo sync=on note=1/8 depth=100%");
    let y = run_t(d.as_mut(), &dc(SR as usize * 4), 256, &map_at(&steady_map(120.0)));
    assert!((rate_of(&y[0][4800..]) - 4.0).abs() < 0.02, "{}", rate_of(&y[0][4800..]));
    let mut d = dev("tremolo sync=on note=1/4 depth=100%");
    let y = run_t(d.as_mut(), &dc(SR as usize * 6), 256, &map_at(&steady_map(90.0)));
    assert!((rate_of(&y[0][4800..]) - 1.5).abs() < 0.01, "{}", rate_of(&y[0][4800..]));
}

#[test]
fn tremolo_synced_follows_a_tempo_ramp() {
    // the cycle starts on every eighth note of the song, also while the tempo climbs from 100 to 200 BPM
    let map = ramp_map();
    let mut d = dev("tremolo sync=on note=1/8 depth=100%");
    let n = map.frame_of_beat(16.0) as usize;
    let y = run_t(d.as_mut(), &dc(n), 64, &map_at(&map));
    let z = rising(&y[0], 0.5);
    let mut checked = 0;
    for (k, f) in z.iter().enumerate().skip(2) {
        // the sine crosses 0.5 (gain) going up at its zero, which is the cycle start
        let want = map.frame_of_beat(k as f64 * 0.5 + 0.0) + 0.0;
        let _ = want;
        // find the nearest cycle start of the song
        let beat = map.beat_of_frame(*f);
        let nearest = (beat / 0.5).round() * 0.5;
        let at = map.frame_of_beat(nearest);
        // the 0.7 ms smoother of the gain delays the crossing by about 33 frames
        assert!((f - at - 33.0).abs() < 6.0, "crossing at frame {f} (beat {beat}), the note starts at frame {at}");
        checked += 1;
    }
    assert!(checked > 20, "{checked}");
}

#[test]
fn tremolo_does_not_click_on_a_seek_or_a_change() {
    let mut d = dev("tremolo sync=on note=1/4 depth=100% shape=square");
    let x = dc(SR as usize);
    // the transport jumps by a fractional cycle every 4800 frames
    let y = run_t(d.as_mut(), &x, 4800, &|pos, t| {
        t.beat = (pos / 4800) as f64 * 7.37;
        t.bpm = 120.0;
    });
    assert!(max_step(&y[0]) < 0.06, "step {}", max_step(&y[0]));
    // shape and rate changes while running
    let mut d = dev("tremolo rate=3Hz depth=100%");
    let sets = [(10000usize, 4u32, 2.0), (20000, 0, 18.0), (30000, 4, 1.0), (40000, 3, 1.0)];
    let y = run_with(d.as_mut(), &dc(60000), SR, &Run { sets: &sets, ..Run::default() });
    assert!(max_step(&y[0]) < 0.06, "step {}", max_step(&y[0]));
}

#[test]
fn tremolo_depth_automation_follows_the_lane() {
    let n = SR as usize * 2;
    let lane: Vec<f32> = (0..n).map(|i| i as f32 / n as f32).collect();
    let mut d = dev("tremolo rate=5Hz");
    let y = run_with(d.as_mut(), &dc(n), SR, &Run { lanes: &[(3, lane.clone())], ..Run::default() });
    // in each window the swing equals the depth at its middle
    for w in 2..8 {
        let a = w * n / 10;
        let (lo, hi) = minmax(&y[0][a..a + n / 10]);
        let depth = lane[a + n / 20] as f64;
        assert!(((hi - lo) as f64 - depth).abs() < 0.12, "window {w}: swing {} depth {depth}", hi - lo);
    }
}

#[test]
fn tremolo_and_autopan_refuse_bad_values() {
    for bad in [
        "tremolo depth=1.5",
        "tremolo rate=0Hz",
        "tremolo rate=40Hz",
        "tremolo shape=saw",
        "tremolo sync=maybe",
        "tremolo phase=181",
        "tremolo note=1/128",
        "tremolo rate=abc",
        "autopan depth=-1",
        "autopan shape=ramp",
        "autopan rate=21",
        "autopan colour=3",
    ] {
        assert!(spec::parse(bad).is_err(), "{bad} was accepted");
    }
    // a value that is not a number never reaches a parameter
    let mut d = dev("tremolo depth=50%");
    d.set_param(3, f64::NAN);
    assert_eq!(d.param(3), 0.5);
    d.set_param(3, f64::INFINITY);
    assert_eq!(d.param(3), 0.5);
}

#[test]
fn tremolo_and_autopan_report_no_latency() {
    assert_eq!(dev("tremolo").latency(), 0);
    assert_eq!(dev("autopan").latency(), 0);
}

// ===================================================================================== autopan

#[test]
fn autopan_keeps_the_power_steady() {
    // a centred sound (the same in both channels): left power + right power is 2x the input power at every frame
    for shape in ["sine", "triangle", "square"] {
        for depth in [0.3, 1.0] {
            let mut d = dev(&format!("autopan rate=3Hz depth={}% shape={shape}", depth * 100.0));
            let x = noise(0.3, 21, SR as usize * 2);
            let x = [x[0].clone(), x[0].clone()];
            let y = run(d.as_mut(), &x, SR);
            let mut worst = 0f64;
            for i in 0..x[0].len() {
                if x[0][i].abs() > 0.05 {
                    let p = (y[0][i] as f64).powi(2) + (y[1][i] as f64).powi(2);
                    worst = worst.max((p / (2.0 * (x[0][i] as f64).powi(2)) - 1.0).abs());
                }
            }
            assert!(worst < 1e-4, "{shape} depth {depth}: power off by {worst}");
        }
    }
}

#[test]
fn autopan_depth_and_rate_are_what_was_set() {
    for depth in [0.25, 0.6, 1.0] {
        let mut d = dev(&format!("autopan rate=2Hz depth={}%", depth * 100.0));
        let y = run(d.as_mut(), &dc(SR as usize * 4), SR);
        // the position in -1..1 from the two gains: atan2(r, l) runs from 0 (left) to pi/2 (right)
        let pos: Vec<f32> = (SR as usize..y[0].len()).map(|i| (y[1][i].atan2(y[0][i]) * 4.0 / std::f32::consts::PI) - 1.0).collect();
        let (lo, hi) = minmax(&pos);
        assert!((hi as f64 - depth).abs() < 0.01 && (lo as f64 + depth).abs() < 0.01, "depth {depth}: {lo} .. {hi}");
        assert!((rate_of(&pos) - 2.0).abs() < 0.02, "{}", rate_of(&pos));
    }
    // at the centre both channels pass at gain 1
    let mut d = dev("autopan depth=0%");
    let y = run(d.as_mut(), &dc(4800), SR);
    assert!(y[0].iter().chain(&y[1]).all(|&v| (v - 1.0).abs() < 1e-6));
}

#[test]
fn autopan_synced_follows_the_tempo_ramp() {
    let map = ramp_map();
    let mut d = dev("autopan sync=on note=1/4 depth=100%");
    let n = map.frame_of_beat(16.0) as usize;
    let y = run_t(d.as_mut(), &dc(n), 64, &map_at(&map));
    // the right gain rises through 1.0 once a note, at the start of the note
    let z = rising(&y[1], 1.0);
    assert!(z.len() >= 14, "{}", z.len());
    for f in z.iter().skip(1) {
        let beat = map.beat_of_frame(*f);
        let nearest = beat.round();
        let at = map.frame_of_beat(nearest);
        assert!((f - at - 33.0).abs() < 8.0, "crossing at frame {f} (beat {beat}), the note starts at frame {at}");
    }
}

#[test]
fn autopan_moves_without_clicks() {
    let mut d = dev("autopan sync=on note=1/4 depth=100% shape=square");
    let y = run_t(d.as_mut(), &dc(SR as usize), 4800, &|pos, t| {
        t.beat = (pos / 4800) as f64 * 5.31;
        t.bpm = 120.0;
    });
    assert!(max_step(&y[0]) < 0.08 && max_step(&y[1]) < 0.08, "{} {}", max_step(&y[0]), max_step(&y[1]));
}

// ===================================================================================== midside

#[test]
fn midside_at_unity_is_the_input_exactly() {
    let x = noise(0.7, 3, 30000);
    let mut d = dev("midside");
    let y = run(d.as_mut(), &x, SR);
    assert!(y[0] == x[0] && y[1] == x[1], "default settings changed the signal");
    // unity set by hand and with the lanes sitting at unity
    let mut d = dev("midside mid=0dB side=0dB width=1");
    let lanes = [(0u32, vec![0.0; 30000]), (1, vec![0.0; 30000]), (2, vec![1.0; 30000])];
    let y = run_with(d.as_mut(), &x, SR, &Run { lanes: &lanes, block: 77, ..Run::default() });
    assert!(y[0] == x[0] && y[1] == x[1]);
    // a side gain of 2 and a width of 0.5 cancel
    let mut d = dev("midside side=6.0206dB width=0.5");
    let y = run(d.as_mut(), &x, SR);
    let worst = (0..x[0].len()).fold(0f32, |m, i| m.max((y[0][i] - x[0][i]).abs()).max((y[1][i] - x[1][i]).abs()));
    assert!(worst < 1e-6, "{worst}");
}

#[test]
fn midside_gains_act_on_the_mid_and_the_side() {
    let n = 9600;
    let x = noise(0.4, 8, n);
    let mid: Vec<f32> = (0..n).map(|i| 0.5 * (x[0][i] + x[1][i])).collect();
    let side: Vec<f32> = (0..n).map(|i| 0.5 * (x[0][i] - x[1][i])).collect();
    // mid -6 dB, side +6 dB
    let mut d = dev("midside mid=-6dB side=6dB");
    let y = run(d.as_mut(), &x, SR);
    let (gm, gs) = (10f32.powf(-6.0 / 20.0), 10f32.powf(6.0 / 20.0));
    for i in 0..n {
        assert!((y[0][i] - (gm * mid[i] + gs * side[i])).abs() < 1e-6);
        assert!((y[1][i] - (gm * mid[i] - gs * side[i])).abs() < 1e-6);
    }
    // width 0 is mono, width 2 doubles the side
    let mut d = dev("midside width=0");
    let y = run(d.as_mut(), &x, SR);
    for i in 0..n {
        assert!((y[0][i] - mid[i]).abs() < 1e-6 && (y[1][i] - mid[i]).abs() < 1e-6);
    }
    let mut d = dev("midside width=2");
    let y = run(d.as_mut(), &x, SR);
    for i in 0..n {
        assert!(((y[0][i] - y[1][i]) - 4.0 * side[i]).abs() < 1e-6);
    }
    // a mono signal has no side: the side gain does nothing, the mid gain is the gain
    let m = noise(0.4, 9, n);
    let m = [m[0].clone(), m[0].clone()];
    let mut d = dev("midside mid=-12dB side=12dB");
    let y = run(d.as_mut(), &m, SR);
    let g = 10f32.powf(-12.0 / 20.0);
    for i in 0..n {
        assert!((y[0][i] - g * m[0][i]).abs() < 1e-6 && y[0][i] == y[1][i]);
    }
    // -60 dB is silence for that part
    let mut d = dev("midside mid=-60dB");
    let y = run(d.as_mut(), &m, SR);
    assert!(peak(&y[0]) == 0.0 && peak(&y[1]) == 0.0);
}

#[test]
fn midside_moves_its_gains_smoothly() {
    let mut d = dev("midside");
    let sets = [(5000usize, 0u32, -30.0), (15000, 0, 6.0), (20000, 2, 0.0)];
    let y = run_with(d.as_mut(), &dc(30000), SR, &Run { sets: &sets, ..Run::default() });
    assert!(max_step(&y[0]) < 0.02, "step {}", max_step(&y[0]));
    // and it settles on the new values
    assert!((y[0][14000] - 10f32.powf(-30.0 / 20.0)).abs() < 1e-3);
}

#[test]
fn midside_refuses_bad_values_and_has_no_latency() {
    for bad in ["midside mid=13dB", "midside side=-61dB", "midside width=2.5", "midside width=-1", "midside mid=loud", "midside mid=3Hz"] {
        assert!(spec::parse(bad).is_err(), "{bad} was accepted");
    }
    assert_eq!(dev("midside").latency(), 0);
}

// ===================================================================================== stepgate

/// A step gate that switches as fast as it can (0.5 ms, 24 frames), 1/4 beat steps.
fn gate(pattern: &str, extra: &str) -> Box<dyn Device> {
    dev(&format!("stepgate pattern={pattern} note=1/16 attack=0.5ms release=0.5ms {extra}"))
}

/// The 0.5 ms ramp starts on the step boundary and crosses 0.5 this many frames later.
const EDGE: f64 = 11.0;

#[test]
fn stepgate_steps_land_on_the_song_position() {
    // 120 BPM: a 1/16 step is 0.25 beat = 6000 frames
    let mut d = gate("x--x", "");
    let n = 6000 * 12;
    let y = run_t(d.as_mut(), &dc(n), 256, &map_at(&steady_map(120.0)));
    let want = [1.0, 0.0, 0.0, 1.0];
    for s in 0..12 {
        let mid = s * 6000 + 3000;
        assert!((y[0][mid] - want[s % 4]).abs() < 1e-6, "step {s}: {}", y[0][mid]);
    }
    // the edges are on the step boundaries
    for (k, f) in rising(&y[0], 0.5).iter().enumerate() {
        let want = EDGE + if k == 0 { 3.0 * 6000.0 } else { (3 + 4 * k) as f64 * 6000.0 };
        assert!((f - want).abs() < 3.0, "edge {k} at {f}, expected {want}");
    }
}

#[test]
fn stepgate_takes_1_to_32_steps() {
    for len in [1usize, 2, 7, 16, 31, 32] {
        // one step on, the rest off
        let p: String = (0..len).map(|k| if k == len - 1 { 'x' } else { '-' }).collect();
        let mut d = gate(&p, "");
        let steps = len * 2;
        let y = run_t(d.as_mut(), &dc(6000 * steps), 512, &map_at(&steady_map(120.0)));
        for s in 0..steps {
            let want = if s % len == len - 1 { 1.0 } else { 0.0 };
            assert!((y[0][s * 6000 + 3000] - want).abs() < 1e-6, "{len} steps, step {s}");
        }
    }
    for bad in ["", "x_x", "X-", "xx--y", &"x".repeat(33), "x -"] {
        assert!(spec::parse(&format!("stepgate pattern={bad}")).is_err(), "pattern '{bad}' was accepted");
    }
    // without a pattern the effect has its default
    assert!(spec::parse("stepgate").is_ok());
}

#[test]
fn stepgate_off_steps_play_at_the_level() {
    let mut d = gate("x-", "level=-12dB");
    let y = run_t(d.as_mut(), &dc(6000 * 6), 256, &map_at(&steady_map(120.0)));
    let off = 10f32.powf(-12.0 / 20.0);
    assert!((y[0][3000] - 1.0).abs() < 1e-6);
    assert!((y[0][9000] - off).abs() < 1e-4, "{}", y[0][9000]);
    // -80 dB is silence
    let mut d = gate("x-", "");
    let y = run_t(d.as_mut(), &dc(6000 * 6), 256, &map_at(&steady_map(120.0)));
    assert_eq!(y[0][9000], 0.0);
}

#[test]
fn stepgate_attack_and_release_are_the_set_times() {
    let mut d = dev("stepgate pattern=-x note=1/4 attack=5ms release=20ms");
    // 120 BPM, 1/4 = 1 beat = 24000 frames
    let y = run_t(d.as_mut(), &dc(24000 * 4), 256, &map_at(&steady_map(120.0)));
    let g = &y[0];
    // up: from 24000, a full 0..1 move in 5 ms = 240 frames
    let up_start = (24000..28000).find(|&i| g[i] > 0.0).unwrap();
    let up_end = (24000..28000).find(|&i| g[i] >= 1.0).unwrap();
    assert!(((up_end - up_start) as i64 - 240).abs() <= 2, "attack took {} frames", up_end - up_start);
    // down: from 48000, 20 ms = 960 frames
    let dn_start = (48000..52000).find(|&i| g[i] < 1.0).unwrap();
    let dn_end = (48000..52000).find(|&i| g[i] <= 0.0).unwrap();
    assert!(((dn_end - dn_start) as i64 - 960).abs() <= 2, "release took {} frames", dn_end - dn_start);
    // and no sample steps by more than the slope
    assert!(max_step(g) <= 1.0 / 240.0 + 1e-6);
}

#[test]
fn stepgate_stays_in_time_after_a_seek() {
    let pattern = "x-x--x-x";
    let mk = || gate(pattern, "");
    // the song plays from the start, then the transport jumps to beat 10.3; edges at 10.5, 10.75, ... (0.25 beat steps)
    let x = dc(48000);
    let seek_to = 10.3;
    let at = move |pos: usize, t: &mut Transport| {
        t.bpm = 120.0;
        t.beat = if pos < 9600 { pos as f64 * 2.0 / SR } else { seek_to + (pos - 9600) as f64 * 2.0 / SR };
    };
    let mut d = mk();
    let y = run_t(d.as_mut(), &x, 480, &at);
    // the step at beat b is floor(b / 0.25) mod 8; compare every frame after the jump with the pattern
    let mut wrong = 0;
    for pos in 9600 + 8..48000 {
        let beat = seek_to + (pos - 9600) as f64 * 2.0 / SR;
        let step = ((beat / 0.25).floor() as i64).rem_euclid(8) as usize;
        let on = pattern.as_bytes()[step] == b'x';
        // the ramp runs over the 24 frames after the boundary
        let after = ((beat / 0.25) - (beat / 0.25).round()) * 6000.0;
        let near_edge = after > -2.0 && after < 26.0;
        if !near_edge && (y[0][pos] > 0.5) != on {
            wrong += 1;
        }
    }
    assert_eq!(wrong, 0, "{wrong} frames are in the wrong step after the seek");
    // the first edge after the seek: 10.5 is (10.5 - 10.3) beats on = 4800 frames
    let first = rising(&y[0][9600..], 0.5).into_iter().chain(falling(&y[0][9600..], 0.5)).fold(f64::MAX, f64::min);
    assert!((first - 4800.0 - EDGE).abs() < 4.0, "first edge {first}");
    // a device that never saw the first part gives the same gain, from the first step
    let mut fresh = mk();
    let z = run_t(fresh.as_mut(), &dc(38400), 480, &|pos, t| {
        t.bpm = 120.0;
        t.beat = seek_to + pos as f64 * 2.0 / SR;
    });
    for i in 480..38400 {
        assert!((z[0][i] - y[0][9600 + i]).abs() < 1e-6, "frame {i} after the seek differs");
    }
}

fn falling(g: &[f32], level: f32) -> Vec<f64> {
    let neg: Vec<f32> = g.iter().map(|v| -v).collect();
    rising(&neg, -level)
}

#[test]
fn stepgate_follows_a_tempo_ramp() {
    let map = ramp_map();
    let mut d = gate("x-", "");
    let n = map.frame_of_beat(16.0) as usize;
    let y = run_t(d.as_mut(), &dc(n), 64, &map_at(&map));
    // 1/16 steps are 0.25 beat; the gate opens on every 0.5 beat
    let z = rising(&y[0], 0.5);
    assert!(z.len() > 25, "{}", z.len());
    for (k, f) in z.iter().enumerate() {
        let beat = (k + 1) as f64 * 0.5;
        let want = map.frame_of_beat(beat) + EDGE;
        assert!((f - want).abs() < 4.0, "opening {k} at frame {f}, the song reaches beat {beat} at {want}");
    }
}

#[test]
fn stepgate_changes_do_not_click() {
    let mut d = dev("stepgate pattern=x-x- note=1/16");
    let sets = [(10000usize, 0u32, 0.5), (20000, 1, -20.0), (30000, 2, 20.0), (40000, 3, 100.0)];
    let y = run_with(d.as_mut(), &dc(60000), SR, &Run { sets: &sets, ..Run::default() });
    // attack and release are 1 ms and 10 ms by default: the steepest slope is 1 / 48 per frame
    assert!(max_step(&y[0]) <= 1.0 / 48.0 + 1e-3, "step {}", max_step(&y[0]));
}

#[test]
fn stepgate_reports_no_latency_and_refuses_bad_values() {
    assert_eq!(dev("stepgate").latency(), 0);
    for bad in ["stepgate level=1dB", "stepgate level=-81dB", "stepgate attack=0ms", "stepgate release=300ms", "stepgate note=1/128", "stepgate note=5", "stepgate steps=8"] {
        assert!(spec::parse(bad).is_err(), "{bad} was accepted");
    }
}

// ===================================================================================== tape

fn plain_tape(extra: &str) -> Box<dyn Device> {
    // what the caller does not set is off: no wow, no flutter, no bump, no roll-off
    let mut s = String::from("tape");
    for (k, v) in [("wow", "0"), ("flutter", "0"), ("bump", "0"), ("rolloff", "20kHz")] {
        if !extra.split_whitespace().any(|w| w.starts_with(&format!("{k}="))) {
            s.push_str(&format!(" {k}={v}"));
        }
    }
    dev(&format!("{s} {extra}"))
}

#[test]
fn tape_harmonics_rise_with_the_drive() {
    let x = sine(1000.0, 0.25, SR, SR as usize);
    let mut last = -200.0;
    let mut h3s = vec![];
    for drive in [0.0, 6.0, 12.0, 18.0, 24.0] {
        let mut d = plain_tape(&format!("drive={drive}dB"));
        let lat = d.latency() as usize;
        let y = run(d.as_mut(), &x, SR);
        let seg = &y[0][lat + 4800..lat + 4800 + 24000];
        let thd = thd_n_db(seg, 1000.0, SR);
        let h3 = tone_amp(seg, 3000.0, SR) / tone_amp(seg, 1000.0, SR);
        let h2 = tone_amp(seg, 2000.0, SR) / tone_amp(seg, 1000.0, SR);
        println!("tape drive {drive:>4} dB: THD+N {thd:7.2} dB, 3rd {:.2} dB, 2nd {:.2} dB", db(h3), db(h2));
        assert!(thd > last + 1.0, "drive {drive}: THD {thd} is not above {last}");
        assert!(h2 < h3 * 0.05, "the even harmonics stay small: {h2} {h3}");
        last = thd;
        h3s.push(h3);
    }
    assert!(h3s.windows(2).all(|w| w[1] > w[0]), "{h3s:?}");
    // a quiet signal at no drive is left almost clean
    let mut d = plain_tape("drive=0dB");
    let q = sine(1000.0, 0.02, SR, SR as usize);
    let lat = d.latency() as usize;
    let y = run(d.as_mut(), &q, SR);
    assert!(thd_n_db(&y[0][lat + 4800..lat + 28800], 1000.0, SR) < -60.0);
}

#[test]
fn tape_wow_and_flutter_move_the_pitch_by_their_depth() {
    let x = sine(1000.0, 0.01, SR, SR as usize * 6);
    // none: the pitch is steady
    let mut d = plain_tape("");
    let y = run(d.as_mut(), &x, SR);
    let spread = |y: &[f32]| {
        // the frequency in 0.1 s windows from zero crossings
        let mut f = vec![];
        for w in (24000..y.len() - 4800).step_by(4800) {
            let seg = &y[w..w + 4800];
            let z = rising(seg, 0.0);
            f.push((z.len() - 1) as f64 * SR / (z[z.len() - 1] - z[0]));
        }
        let (lo, hi) = f.iter().fold((f64::MAX, f64::MIN), |m, &v| (m.0.min(v), m.1.max(v)));
        (hi - lo) / 1000.0
    };
    let s0 = spread(&y[0]);
    assert!(s0 < 2e-4, "no wow or flutter: the pitch spread is {s0}");
    let mut last = s0;
    for depth in [0.25, 0.5, 1.0] {
        let mut d = plain_tape(&format!("wow={depth}"));
        let s = spread(&run(d.as_mut(), &x, SR)[0]);
        println!("wow {depth}: pitch spread {:.3} %", s * 100.0);
        assert!(s > last * 1.3, "wow {depth}: {s} is not above {last}");
        assert!(s < 0.02, "the pitch moves by under 2 %: {s}");
        last = s;
    }
    assert!(last > 0.002, "wow at full depth moves the pitch by {last}");
    let mut d = plain_tape("flutter=1");
    let s = spread(&run(d.as_mut(), &x, SR)[0]);
    assert!(s > 0.001 && s < 0.02, "flutter spread {s}");
}

#[test]
fn tape_bump_and_roll_off_shape_the_ends() {
    let gain_at = |settings: &str, hz: f64| {
        let mut d = dev(&format!("tape wow=0 flutter=0 drive=0dB {settings}"));
        let lat = d.latency() as usize;
        let y = run(d.as_mut(), &sine(hz, 0.01, SR, SR as usize), SR);
        db(tone_amp(&y[0][lat + 9600..lat + 9600 + 24000], hz, SR) / 0.01)
    };
    let flat = gain_at("bump=0 rolloff=20kHz", 70.0);
    let bumped = gain_at("bump=6 rolloff=20kHz", 70.0);
    assert!((bumped - flat - 6.0).abs() < 0.3, "bump 6 dB gives {} dB at 70 Hz", bumped - flat);
    let mid = gain_at("bump=6 rolloff=20kHz", 1000.0);
    assert!(mid.abs() < 0.3, "1 kHz moves by {mid} dB");
    // roll-off: -3 dB at the corner, about -12 dB an octave above it (2nd order)
    let corner = gain_at("bump=0 rolloff=4kHz", 4000.0);
    assert!((corner + 3.0).abs() < 0.5, "{corner}");
    let above = gain_at("bump=0 rolloff=4kHz", 8000.0);
    assert!(above < -11.0 && above > -15.0, "{above}");
    assert!(gain_at("bump=0 rolloff=4kHz", 500.0).abs() < 0.3);
}

#[test]
fn tape_adds_no_noise() {
    for settings in ["", "drive=24dB wow=1 flutter=1 bump=6 rolloff=1kHz", "mix=0.5"] {
        let mut d = dev(&format!("tape {settings}"));
        let y = run(d.as_mut(), &silence(SR as usize * 2), SR);
        assert!(y[0].iter().chain(&y[1]).all(|&v| v == 0.0), "tape {settings} makes sound from silence");
    }
}

#[test]
fn tape_mix_blends_with_the_delayed_dry_signal() {
    let x = noise(0.5, 6, 20000);
    let mut d = dev("tape mix=0");
    let lat = d.latency() as usize;
    assert!(lat > 100 && lat < 400, "latency {lat}");
    let y = run(d.as_mut(), &x, SR);
    for i in lat..x[0].len() {
        assert!(y[0][i] == x[0][i - lat] && y[1][i] == x[1][i - lat], "frame {i}");
    }
    // and the wet signal lines up with it: at wow 0 the impulse of the wet path is at the same frame
    let mut d = plain_tape("drive=0dB");
    let y = run(d.as_mut(), &impulse(4800, 1000, 0.01), SR);
    let at = y[0].iter().enumerate().fold((0f32, 0), |m, (i, v)| if v.abs() > m.0 { (v.abs(), i) } else { m }).1;
    assert!((at as i64 - 1000 - lat as i64).abs() <= 1, "peak at {at}, latency {lat}");
}

#[test]
fn tape_latency_is_fixed_and_refuses_bad_values() {
    let l = dev("tape").latency();
    assert_eq!(dev("tape drive=24dB wow=1 flutter=1 rolloff=1kHz").latency(), l);
    for bad in ["tape drive=25dB", "tape drive=-1dB", "tape wow=2", "tape flutter=-0.1", "tape bump=7dB", "tape rolloff=500Hz", "tape rolloff=30kHz", "tape mix=2", "tape hiss=1"] {
        assert!(spec::parse(bad).is_err(), "{bad} was accepted");
    }
}

#[test]
fn every_new_effect_has_help_in_the_description() {
    let d = spec::describe();
    for n in ["tremolo", "autopan", "midside", "stepgate", "tape"] {
        assert!(d.lines().any(|l| l.starts_with(&format!("{n}: "))), "{n} is not described");
    }
    // the Event type is used by the other tests of this crate; keep the import honest
    let _ = Event::Param { offset: 0, id: 0, value: 0.0 };
}
