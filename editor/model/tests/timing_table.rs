//! The timing table the window's copy of the timing math is checked against
//! (editor/tests/timing_table.json, read by editor/tests/timing.test.ts). This test makes the
//! table with `music_model::timing` and fails when the file differs; run it with
//! `TIMING_TABLE_WRITE=1` to write the file after a change to the timing math.

use music_model::song::Num;
use music_model::timing::{SigMark, TempoMark, Timing};
use serde_json::{json, Value};

fn cases() -> Vec<(&'static str, f64, Vec<(i64, f64, bool)>, Vec<(i64, i64, i64)>)> {
    vec![
        ("steady 140", 140.0, vec![], vec![]),
        ("steady 97.3", 97.3, vec![], vec![]),
        ("tempo change", 120.0, vec![(9, 60.0, false)], vec![]),
        ("7/8 at bar 9", 140.0, vec![], vec![(9, 7, 8)]),
        ("3/4 from bar 1, tempo at 4", 120.0, vec![(4, 60.0, false)], vec![(1, 3, 4)]),
        ("mixed", 133.0, vec![(5, 150.0, false), (17, 87.5, false), (18, 174.0, false)], vec![(3, 7, 8), (9, 5, 4), (13, 6, 8), (21, 4, 4)]),
        ("ramp from bar 1", 120.0, vec![(9, 160.0, true)], vec![]),
        ("ramps and steps", 100.0, vec![(5, 140.0, false), (13, 70.0, true), (17, 70.0, false), (21, 180.0, true)], vec![(9, 7, 8), (15, 4, 4)]),
    ]
}

fn table() -> Value {
    let bars = [1.0, 1.5, 2.0, 2.25, 3.0, 3.7, 4.0, 5.0, 8.875, 9.0, 9.5, 12.0, 13.25, 17.0, 17.99, 18.0, 21.0, 30.5];
    let beats = [0.0, 0.5, 3.999, 4.0, 7.0, 9.0, 11.5, 15.25, 32.0, 33.0, 47.125, 64.0, 80.0, 101.3];
    let secs = [0.0, 0.1, 1.0, 2.5, 7.0, 13.7, 16.0, 18.0, 31.4, 60.0];
    let whole = [1, 2, 3, 4, 5, 8, 9, 10, 13, 17, 18, 21, 25];
    let mut out = vec![];
    for (name, bpm, tempos, sigs) in cases() {
        let tm: Vec<TempoMark> = tempos.iter().map(|&(bar, b, ramp)| TempoMark { bar, bpm: Num::f(b), ramp }).collect();
        let sm: Vec<SigMark> = sigs.iter().map(|&(bar, num, den)| SigMark { bar, num, den }).collect();
        let t = Timing::new(bpm, &tm, &sm).unwrap();
        out.push(json!({
            "name": name,
            "bpm": bpm,
            "tempo": tempos.iter().map(|&(bar, b, ramp)| if ramp { json!({ "bar": bar, "bpm": b, "ramp": true }) } else { json!({ "bar": bar, "bpm": b }) }).collect::<Vec<_>>(),
            "signature": sigs.iter().map(|&(bar, num, den)| json!({ "bar": bar, "num": num, "den": den })).collect::<Vec<_>>(),
            "steady": t.steady(),
            "beat_at": bars.iter().map(|&b| json!([b, t.beat_at(b)])).collect::<Vec<_>>(),
            "bar_time": bars.iter().map(|&b| json!([b, t.bar_time(b)])).collect::<Vec<_>>(),
            "bar_at_beat": beats.iter().map(|&b| json!([b, t.bar_at_beat(b)])).collect::<Vec<_>>(),
            "beat_time": beats.iter().map(|&b| json!([b, t.beat_time(b)])).collect::<Vec<_>>(),
            "bpm_at_beat": beats.iter().map(|&b| json!([b, t.bpm_at_beat(b)])).collect::<Vec<_>>(),
            "time_beat": secs.iter().map(|&s| json!([s, t.time_beat(s)])).collect::<Vec<_>>(),
            "time_bar": secs.iter().map(|&s| json!([s, t.time_bar(s)])).collect::<Vec<_>>(),
            "bar_beats": whole.iter().map(|&b| json!([b, t.bar_beats(b)])).collect::<Vec<_>>(),
            "sig_at_bar": whole.iter().map(|&b| { let (n, d) = t.sig_at_bar(b); json!([b, n, d]) }).collect::<Vec<_>>(),
        }));
    }
    Value::Array(out)
}

#[test]
fn timing_table_matches_the_window_test_file() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../tests/timing_table.json");
    let text = serde_json::to_string_pretty(&table()).unwrap() + "\n";
    if std::env::var("TIMING_TABLE_WRITE").is_ok() {
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
    assert!(have == text, "{} is out of date: run this test with TIMING_TABLE_WRITE=1", path.display());
}
