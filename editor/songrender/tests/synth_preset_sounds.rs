//! The kept description of every synth preset (`model/src/synth_sounds.txt`, what the
//! `instruments` search shows) is what the preset measures as when the sound test plays it.
//!
//! To write the file again after a preset changed, from `editor/`:
//!   WRITE_SYNTH_SOUNDS=1 cargo test -p music-songrender --test synth_preset_sounds

use instruments::synth::presets;
use music_model::synth_sounds;

#[test]
fn the_kept_description_of_every_synth_preset_is_what_it_measures_as() {
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(16);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: Vec<std::sync::Mutex<String>> = presets::NAMES.iter().map(|_| std::sync::Mutex::new(String::new())).collect();
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| loop {
                let k = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if k >= presets::NAMES.len() {
                    break;
                }
                let name = presets::NAMES[k];
                let f = songrender::builtins::synth_preset_sound(name).unwrap_or_else(|e| panic!("{name}: {e}"));
                assert!(f.sounds, "{name}: the sound test heard nothing");
                *out[k].lock().unwrap() = synth_sounds::line(name, &f);
            });
        }
    });
    let lines: Vec<String> = out.into_iter().map(|l| l.into_inner().unwrap()).collect();
    let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../model/src/synth_sounds.txt");
    if std::env::var_os("WRITE_SYNTH_SOUNDS").is_some() {
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        println!("wrote {}", file.display());
        return;
    }
    let kept: Vec<String> = synth_sounds::all().iter().map(|(name, f)| synth_sounds::line(name, f)).collect();
    let differ: Vec<String> = lines.iter().filter(|l| !kept.contains(l)).map(|l| format!("measured: {l}")).chain(kept.iter().filter(|l| !lines.contains(l)).map(|l| format!("kept:     {l}"))).collect();
    assert!(differ.is_empty(), "synth_sounds.txt is out of date (see the top of this file):\n{}", differ.join("\n"));
}
