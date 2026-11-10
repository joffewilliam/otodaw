//! Test the sounds of every installed instrument now, without the editor (opt-in). It does what
//! the editor does in the background (`editor_core::sound_prep`): a sound with a kept result is
//! skipped, so a run that was stopped carries on where it stopped.
//!
//! Build the host first (`cargo build -p music-plughost`), then:
//! `cargo test -p music-editor-core --test sound_tests_all -- --ignored --nocapture`
//!
//! It reads the settings the editor reads (`MUSIC_SETTINGS`), so the results go to
//! `<tools>/cache/sound_checks.json`. Close the editor first: its background tests would test the
//! same sounds. `AGAIN=1` drops the kept results of every instrument first, so all are tested.
//! A sound that doesn't load in time is tested again with a longer wait, in up to `ROUNDS` runs
//! (3 unless set).
#![cfg(windows)]

use editor_core::sound_prep::{run, PAUSE_POLL};
use music_model::seams::{PluginDesc, PluginParamDesc, Plugins, SampledDesc, SoundFacts, SR};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

/// The installed plugins, with every sound that fails or doesn't load printed.
struct Printed(Box<dyn Plugins>);

impl Plugins for Printed {
    fn list(&mut self) -> SR<Vec<PluginDesc>> {
        self.0.list()
    }
    fn params(&mut self, id: &str) -> SR<Vec<PluginParamDesc>> {
        self.0.params(id)
    }
    fn presets(&mut self, id: &str) -> SR<Vec<String>> {
        self.0.presets(id)
    }
    fn preset_state(&mut self, id: &str, preset: &str) -> SR<Vec<u8>> {
        self.0.preset_state(id, preset)
    }
    fn sampled(&mut self) -> SR<Vec<SampledDesc>> {
        self.0.sampled()
    }
    fn sound_checked(&mut self, id: &str, preset: Option<&str>) -> bool {
        self.0.sound_checked(id, preset)
    }
    fn check_sound(&mut self, id: &str, preset: Option<&str>) -> SR<Option<SoundFacts>> {
        self.0.check_sound(id, preset)
    }
    fn check_sound_again(&mut self, id: &str, preset: Option<&str>) -> SR<Option<SoundFacts>> {
        let out = self.0.check_sound_again(id, preset);
        let name = preset.unwrap_or("its default sound");
        match &out {
            Err(e) => println!("  failed: {id} {name}: {e:?}"),
            Ok(Some(f)) if f.not_loaded => println!("  did not load in time: {id} {name}"),
            Ok(Some(f)) if !f.sounds => println!("  silent: {id} {name}"),
            _ => {}
        }
        out
    }
    fn forget_sounds(&mut self, id: &str) -> SR<usize> {
        self.0.forget_sounds(id)
    }
}

#[test]
#[ignore = "tests every installed instrument sound with the real plugins: 9 minutes for the 653 sounds of Surge XT and sfizz"]
fn test_every_sound() {
    let host = songrender::edits::surge::host_exe();
    assert!(host.is_file(), "build the host first: cargo build -p music-plughost ({})", host.display());
    music_model::seams::set_plugins(songrender::plugins::catalog);
    let mut plugins = Printed(music_model::seams::make_plugins());
    let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty() && v != "0");
    if set("AGAIN").is_some() {
        for d in plugins.list().unwrap().into_iter().filter(|d| d.kind == "instrument") {
            let n = plugins.forget_sounds(&d.id).unwrap_or(0);
            println!("{} ({}): {n} kept results dropped", d.name, d.format);
        }
    }
    let rounds: usize = set("ROUNDS").and_then(|v| v.parse().ok()).unwrap_or(3);
    let (stop, t0) = (AtomicBool::new(false), Instant::now());
    let mut done = 0;
    for round in 1..=rounds {
        let t = Instant::now();
        let out = run(&mut plugins, &|| false, &stop, PAUSE_POLL);
        let secs = t.elapsed().as_secs_f64();
        let each = match out.tested + out.waiting + out.failed {
            0 => String::new(),
            n => format!(", {:.2} s a sound", secs / n as f64),
        };
        println!("run {round}: {} tested, {} already kept, {} failed, {} did not load in time; {secs:.0} s{each}", out.tested, out.cached, out.failed, out.waiting);
        done = out.tested + out.cached;
        if out.waiting == 0 {
            break;
        }
    }
    println!("{:.0} s in all", t0.elapsed().as_secs_f64());
    assert!(done > 0, "no sound was tested: is the plugin list empty?");
}
