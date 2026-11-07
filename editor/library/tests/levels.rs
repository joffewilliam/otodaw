use music_library::analysis::measure_levels;
use serde_json::Value;
#[test]
fn levels_match_python_reference_with_declared_tolerances() {
    let cases:Value=serde_json::from_str(include_str!("levels_expected.json")).unwrap();
    for c in cases.as_array().unwrap() {
        let sr=c["sr"].as_u64().unwrap() as u32; let frames=c["frames"].as_u64().unwrap() as usize; let channels=c["channels"].as_u64().unwrap() as usize;
        let mut samples=Vec::with_capacity(frames*channels);
        for i in 0..frames { let t=2.0*std::f64::consts::PI*440.0*i as f64/sr as f64; samples.push((0.3*t.sin()) as f32); if channels==2 { samples.push((0.2*(t+0.7).sin()) as f32); } }
        let m=measure_levels(&samples,channels,sr).unwrap();
        for (name,actual) in [("peak_db",m.peak_db),("rms_db",m.rms_db),("loudness",m.loudness.unwrap())] { assert!((actual-c[name].as_f64().unwrap()).abs()<=0.02,"{name}: {actual} vs {}",c[name]); }
        assert!((m.width.unwrap()-c["width"].as_f64().unwrap()).abs()<=0.002);
        assert_eq!(m.stereo.unwrap(),c["stereo"].as_str().unwrap());
    }
    let silent=measure_levels(&vec![0.0;480],1,48000).unwrap(); assert_eq!(silent.peak_db,-200.0); assert!(silent.loudness.is_none());
    assert!(measure_levels(&[],1,48000).is_err());
}
