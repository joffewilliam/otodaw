//! Compares `analysis::measure_file` with `sample_analysis.measure_file` on quiet synthetic files.
//! Tolerances are written in docs/library.md ("Measurement tolerances") and are not widened here.
use music_library::analysis::measure_file;
use serde_json::Value;
use std::path::Path;

fn tolerance(key: &str, how: &str) -> Option<f64> {
    Some(match key {
        "peak_db" | "rms_db" | "loudness" => 0.02,
        "width" => 0.002,
        "attack_s" | "tail_s" => 0.005,
        "centroid_hz" => 0.5,
        "low_frac" | "hi_frac" | "flatness" => 0.002,
        "f0_midi" => 0.05,
        "f0_conf" | "bpm_conf" => 0.02,
        "chroma_conf" => 0.01,
        "bpm" => if how == "bars+onset" { 0.01 } else { 0.25 },
        "rise" => return None, // relative, handled below
        _ => 0.0,
    })
}

#[test]
fn measurements_match_python_within_declared_tolerances() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let expected: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("analysis_expected.json")).unwrap()).unwrap();
    let mut failures = vec![];
    for (name, want) in expected.as_object().unwrap() {
        let got = measure_file(&dir.join("analysis_fixtures").join(format!("{name}.wav")));
        let (want, got) = (want.as_object().unwrap(), got.as_object().expect("object"));
        let wk: Vec<_> = want.keys().collect();
        let gk: Vec<_> = got.keys().collect();
        if wk != gk { failures.push(format!("{name}: keys differ\n  want {wk:?}\n  got  {gk:?}")); continue; }
        let how = want.get("bpm_how").and_then(Value::as_str).unwrap_or("");
        for (k, w) in want {
            let g = &got[k];
            let ok = match (w, g) {
                (Value::Number(a), Value::Number(b)) => {
                    let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
                    if k == "rise" { (a - b).abs() <= 0.001f64.max(0.01 * a.abs()) }
                    else { (a - b).abs() <= tolerance(k, how).unwrap() + 1e-9 }
                }
                _ => w == g,
            };
            if !ok { failures.push(format!("{name}.{k}: python {w} rust {g}")); }
        }
    }
    assert!(failures.is_empty(), "{} differences:\n{}", failures.len(), failures.join("\n"));
}
