//! The installed BBC Symphony Orchestra (Spitfire Audio, VST3, Discover edition) through the
//! host, with no window (opt-in): the sounds the plugin list shows are the vendor's own, each
//! plays its own instrument across its own keys, articulations differ, and a state made by the
//! first version of the patch chooser (silent outside keys 55-97) is rebuilt when a song loads it.
//!
//! Build the host first (`cargo build -p music-plughost`), then:
//! `cargo test -p music-songrender --test real_bbc bbc_ -- --ignored --nocapture`
//!
//! `sweep_every_patch_name` plays every patch file of the library the way a song saved by the
//! first version now loads it, and writes what it measured to `BBC_SWEEP_OUT` (a JSON file;
//! default: a file in cargo's test scratch folder). It takes about 10 minutes:
//! `cargo test -p music-songrender --test real_bbc sweep_ -- --ignored --nocapture`
//!
//! The plugin list, settings and caches are in cargo's test scratch folder; the user's files are
//! not written. The library is read where the vendor's settings file says it is.
#![cfg(windows)]

use plughost::{Deadline, Event, Format, HostOptions, Plugin, PluginRef, ProcessSetup, Status, Transport};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

const BLOCK: usize = 256;
const RATE: f64 = 48000.0;
const PLUGIN: &str = "BBC Symphony Orchestra";
/// A note this loud or louder sounds; one this quiet or quieter is silent (peak, dB).
const SOUNDS: f64 = -50.0;
const SILENT: f64 = -70.0;

struct Bbc {
    host: PathBuf,
    vst: String,
    id: String,
    /// The plugin's own default state (Violins 1, four slots, keys 55-97).
    default: Vec<u8>,
}

fn bbc() -> &'static Bbc {
    static B: OnceLock<Bbc> = OnceLock::new();
    B.get_or_init(|| {
        let vst = std::env::var("BBC_VST3").unwrap_or_else(|_| r"C:\Program Files\Common Files\VST3\BBC Symphony Orchestra (64 Bit).vst3".into());
        let host = songrender::edits::surge::host_exe();
        assert!(host.is_file(), "build the host first: cargo build -p music-plughost ({})", host.display());
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("real_bbc");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        // scratch settings, caches and plugin list
        let settings = dir.join("settings.toml");
        std::fs::write(&settings, format!("tools = \"{}\"\n", dir.join("tools").to_string_lossy().replace('\\', "/"))).unwrap();
        std::env::set_var("MUSIC_SETTINGS", &settings);
        std::env::set_var("LOCALAPPDATA", dir.join("local"));
        let scan_file = dir.join("scan.json");
        std::env::set_var("MUSIC_PLUGIN_SCAN", &scan_file);
        let opts = plughost::scan::ScanOptions { exe: host.clone(), ..Default::default() };
        let scan = plughost::scan::scan_one(&vst, Format::Vst3, 0, 0, &opts);
        assert_eq!(scan.status, plughost::scan::ScanStatus::Ok, "scan: {:?}", scan.error);
        let entry = plugdev::PluginRegistry::from_scan(&[scan.clone()]).entries.into_iter().find(|e| e.name == PLUGIN).expect("the BBC Symphony Orchestra class");
        let mut cache = plughost::scan::ScanCache::load(&scan_file);
        cache.entries.push(scan);
        cache.save(&scan_file).unwrap();
        music_model::seams::set_plugins(songrender::plugins::catalog);
        // the first sound asked for loads the plugin once and keeps its default state
        music_model::seams::make_plugins().preset_state(&entry.id, "Discover Strings/Violins 1 - Long").unwrap();
        let kept = std::fs::read_dir(dir.join("tools").join("cache")).unwrap().flatten().map(|f| f.path()).find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("default_state_"))).expect("the kept default state");
        Bbc { host, vst, id: entry.id, default: std::fs::read(kept).unwrap() }
    })
}

fn state_of(preset: &str) -> Vec<u8> {
    let id = &bbc().id; // first: it sets the plugin list up
    music_model::seams::make_plugins().preset_state(id, preset).unwrap_or_else(|e| panic!("{preset}: {e:?}"))
}

fn launch(state: &[u8]) -> Plugin {
    let b = bbc();
    let mut p = Plugin::launch(HostOptions { exe: b.host.clone(), ..Default::default() }, PluginRef::vst3(&b.vst)).unwrap();
    p.prepare(ProcessSetup { sample_rate: RATE, max_block: BLOCK as u32, offline: true, sidechain: false, multi_out: false }).unwrap();
    p.load_state(state).unwrap();
    p
}

/// Run `blocks` blocks with `events` on the first; the channels mixed to one.
fn play(p: &mut Plugin, events: &[Event], blocks: usize) -> Vec<f32> {
    let (_, outs) = p.channels().unwrap();
    let mut bufs = vec![vec![0f32; BLOCK]; outs as usize];
    let transport = Transport { playing: 1, tempo: 120.0, ..Transport::default() };
    let mut mixed = Vec::with_capacity(blocks * BLOCK);
    for i in 0..blocks {
        let mut s: Vec<&mut [f32]> = bufs.iter_mut().map(|b| &mut b[..]).collect();
        let e: &[Event] = if i == 0 { events } else { &[] };
        assert_eq!(p.process(&[], &mut s, e, &transport, Deadline::Offline), Status::Ok);
        for f in 0..BLOCK {
            mixed.push(bufs.iter().map(|b| b[f]).sum::<f32>() / outs.max(1) as f32);
        }
    }
    mixed
}

fn peak_db(a: &[f32]) -> f64 {
    let top = a.iter().fold(0f32, |m, x| m.max(x.abs()));
    (20.0 * (top.max(1e-12) as f64).log10() * 10.0).round() / 10.0
}

/// The plugin loads its samples in the background, in real time: wait that long, running blocks.
fn wait(p: &mut Plugin, ms: u64) {
    let t0 = std::time::Instant::now();
    while (t0.elapsed().as_millis() as u64) < ms {
        play(p, &[], 4);
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Run blocks until the last note has died away (3 s at most).
fn quiet(p: &mut Plugin) {
    for _ in 0..70 {
        if peak_db(&play(p, &[], 8)) < -90.0 {
            return;
        }
    }
}

/// A plugin with `state` loaded and its samples in: `probe` (a key the sound has) sounds.
fn loaded(state: &[u8], probe: u8) -> Plugin {
    let mut p = launch(state);
    let t0 = std::time::Instant::now();
    loop {
        let a = play(&mut p, &[Event::note_on(0, probe, 0.8)], 30);
        play(&mut p, &[Event::note_off(0, probe)], 10);
        if peak_db(&a) > SOUNDS {
            break;
        }
        assert!(t0.elapsed().as_secs() < 40, "key {probe} never sounded");
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    wait(&mut p, 3000);
    quiet(&mut p);
    p
}

/// A quarter second of `key`, played after the note before it has died away.
fn note(p: &mut Plugin, key: u8) -> Vec<f32> {
    let a = play(p, &[Event::note_on(0, key, 0.8)], 47);
    play(p, &[Event::note_off(0, key)], 1);
    quiet(p);
    a
}

fn levels(p: &mut Plugin, keys: impl IntoIterator<Item = u8>) -> Vec<(u8, f64)> {
    keys.into_iter().map(|k| (k, peak_db(&note(p, k)))).collect()
}

fn text(levels: &[(u8, f64)]) -> String {
    levels.iter().map(|(k, d)| format!("{k}:{d:.1}")).collect::<Vec<_>>().join(" ")
}

/// How far apart two notes are: the level of their difference under the louder one, in dB
/// (0 or more: nothing in common; -240: the same samples).
fn apart_db(a: &[f32], b: &[f32]) -> f64 {
    let rms = |x: &mut dyn Iterator<Item = f32>| {
        let (mut sum, mut n) = (0f64, 0usize);
        for v in x {
            sum += (v as f64) * (v as f64);
            n += 1;
        }
        (sum / n.max(1) as f64).sqrt()
    };
    let diff = rms(&mut a.iter().zip(b).map(|(x, y)| x - y));
    let level = rms(&mut a.iter().copied()).max(rms(&mut b.iter().copied()));
    (20.0 * (diff.max(1e-12) / level.max(1e-12)).log10() * 10.0).round() / 10.0
}

// ---- what the first version of the patch chooser made (copied from it, for the old states) ----

fn replace_values(xml: &str, before: &str, value: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find(before) {
        let start = i + before.len();
        let Some(len) = rest[start..].find('"') else { break };
        out.push_str(&rest[..start]);
        out.push_str(value);
        rest = &rest[start + len..];
    }
    out.push_str(rest);
    out
}

fn add_u32(bytes: &mut [u8], at: usize, delta: i64, big_endian: bool) {
    let raw: [u8; 4] = bytes[at..at + 4].try_into().unwrap();
    let old = if big_endian { u32::from_be_bytes(raw) } else { u32::from_le_bytes(raw) };
    let new = (old as i64 + delta) as u32;
    bytes[at..at + 4].copy_from_slice(&if big_endian { new.to_be_bytes() } else { new.to_le_bytes() });
}

fn find(hay: &[u8], what: &[u8]) -> usize {
    hay.windows(what.len()).position(|w| w == what).unwrap()
}

/// The plugin's default state with every slot named `a_name` and the preset renamed: the state
/// songs saved before the fix hold.
fn first_version(a_name: &str, family: &str) -> Vec<u8> {
    let state = &bbc().default;
    let i = find(state, b"VC2!");
    let size = u32::from_le_bytes(state[i + 4..i + 8].try_into().unwrap()) as usize;
    let xml = std::str::from_utf8(&state[i + 8..i + 8 + size]).unwrap();
    let name = a_name.split_once(" - ").unwrap().1;
    let new = replace_values(&replace_values(&replace_values(xml, "id=\"a_name\" value=\"", a_name), "<META family=\"", family), "\" name=\"", name);
    let delta = new.len() as i64 - xml.len() as i64;
    let mut out = state[..i].to_vec();
    add_u32(&mut out, 4, delta, false);
    let ccnk = find(&out, b"CcnK");
    add_u32(&mut out, ccnk + 4, delta, true);
    add_u32(&mut out, i - 4, delta, true);
    out.extend_from_slice(b"VC2!");
    out.extend_from_slice(&(new.len() as u32).to_le_bytes());
    out.extend_from_slice(new.as_bytes());
    out.extend_from_slice(&state[i + 8 + size..]);
    out
}

// ---- the checks ----

#[test]
#[ignore = "requires the installed BBC Symphony Orchestra and music-plughost (cargo build -p music-plughost)"]
fn bbc_lists_the_sounds_of_the_vendors_presets() {
    let id = &bbc().id;
    let names = music_model::seams::make_plugins().presets(id).unwrap();
    println!("{} sounds:\n{}", names.len(), names.join("\n"));
    for want in [
        "Discover Strings/Basses - Long",
        "Discover Strings/Basses - Short Pizzicato",
        "Discover Strings/Violins 1 - Tremolo",
        "Discover Brass/Horns a4 - Long",
        "Discover Brass/Horns a4 - Short Staccatissimo",
        "Discover Brass/Tuba - Long",
        "Discover Woodwinds/Bassoons a3 - Long",
        "Discover Percussion/Timpani - Short Hits Discover",
        "Discover Percussion/Untuned Percussion - Hits",
        "Discover Piano/Piano",
    ] {
        assert!(names.iter().any(|n| n == want), "{want} is listed");
    }
    // patch files of the larger editions: the Discover edition plays another sound's audio for
    // them, or nothing
    for gone in ["Discover Brass/Horn - Long (Muted)", "Discover Brass/Horns a4 - Long (Muted)", "Discover Strings/Violins 1 - Long Marcato Attack", "Discover Percussion/Timpani - Long Rolls", "Discover Percussion/Untuned Percussion - Anvil"] {
        assert!(!names.iter().any(|n| n == gone), "{gone} is not listed");
        let e = format!("{:?}", music_model::seams::make_plugins().preset_state(&bbc().id, gone).unwrap_err());
        assert!(e.contains("has no sound"), "{e}");
    }
    let mut seen = std::collections::HashSet::new();
    assert!(names.iter().all(|n| seen.insert(n)), "no name twice");
}

#[test]
#[ignore = "requires the installed BBC Symphony Orchestra and music-plughost (cargo build -p music-plughost)"]
fn bbc_sounds_play_across_their_own_keys() {
    // (sound, its lowest and highest key): the ranges of the instruments
    let ranges: [(&str, u8, u8); 8] = [
        ("Discover Strings/Basses - Long", 24, 54),
        ("Discover Strings/Violins 1 - Long", 55, 97),
        ("Discover Brass/Tuba - Long", 26, 64),
        ("Discover Brass/Horns a4 - Long", 33, 77),
        ("Discover Woodwinds/Bassoons a3 - Long", 34, 74),
        ("Discover Woodwinds/Piccolo - Long", 74, 108),
        ("Discover Percussion/Timpani - Short Hits Discover", 48, 74),
        ("Discover Piano/Piano", 21, 108),
    ];
    let failed = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for (preset, low, high) in ranges {
            let failed = &failed;
            s.spawn(move || {
                let mut p = loaded(&state_of(preset), low + (high - low) / 2);
                let inside = levels(&mut p, low..=high);
                let outside = levels(&mut p, [low.saturating_sub(12), low.saturating_sub(3), low - 1, high + 1, high + 3, (high + 12).min(127)]);
                println!("{preset}, keys {low}-{high} (key:peak dB)\n  inside  {}\n  outside {}", text(&inside), text(&outside));
                let quiet: Vec<u8> = inside.iter().filter(|x| x.1 < SOUNDS).map(|x| x.0).collect();
                // the piano's keys end where the keyboard does; the others are silent past their range
                let loud: Vec<u8> = if preset.ends_with("Piano") { vec![] } else { outside.iter().filter(|x| x.1 > SILENT).map(|x| x.0).collect() };
                if !quiet.is_empty() || !loud.is_empty() {
                    failed.lock().unwrap().push(format!("{preset}: silent inside its range on {quiet:?}, sounding outside it on {loud:?}"));
                }
            });
        }
        // percussion with no pitch: one instrument or hit per key, not every key has one
        let failed = &failed;
        s.spawn(move || {
            let preset = "Discover Percussion/Untuned Percussion - Hits";
            let mut p = loaded(&state_of(preset), 48);
            let all = levels(&mut p, 36..=84);
            let on: Vec<u8> = all.iter().filter(|x| x.1 > SOUNDS).map(|x| x.0).collect();
            println!("{preset} (key:peak dB)\n  {}\n  sounding keys {on:?}", text(&all));
            if on.len() < 15 || on.iter().any(|k| !(48..=74).contains(k)) {
                failed.lock().unwrap().push(format!("{preset}: sounding keys {on:?}"));
            }
        });
    });
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
#[ignore = "requires the installed BBC Symphony Orchestra and music-plughost (cargo build -p music-plughost)"]
fn bbc_articulations_and_instruments_differ() {
    // (one sound, another, a key both have)
    let pairs: [(&str, &str, u8); 7] = [
        ("Discover Brass/Horns a4 - Long", "Discover Brass/Horns a4 - Short Staccatissimo", 55),
        ("Discover Strings/Basses - Long", "Discover Strings/Basses - Short Pizzicato", 36),
        ("Discover Strings/Basses - Short Spiccato", "Discover Strings/Basses - Short Pizzicato", 36),
        ("Discover Strings/Violins 1 - Long", "Discover Strings/Violins 1 - Tremolo", 67),
        ("Discover Woodwinds/Bassoons a3 - Long", "Discover Woodwinds/Bassoons a3 - Short Staccatissimo", 48),
        ("Discover Brass/Tuba - Long", "Discover Brass/Bass Trombones a2 - Long", 43),
        ("Discover Strings/Violins 1 - Long", "Discover Strings/Violins 2 - Long", 67),
    ];
    let failed = Mutex::new(vec![]);
    std::thread::scope(|s| {
        for (one, other, key) in pairs {
            let failed = &failed;
            s.spawn(move || {
                let a = note(&mut loaded(&state_of(one), key), key);
                let b = note(&mut loaded(&state_of(other), key), key);
                let apart = apart_db(&a, &b);
                println!("key {key}: {one} ({:.1} dB) and {other} ({:.1} dB) are {apart:.1} dB apart", peak_db(&a), peak_db(&b));
                if peak_db(&a) < SOUNDS || peak_db(&b) < SOUNDS || apart < -12.0 {
                    failed.lock().unwrap().push(format!("{one} and {other}: {apart} dB apart"));
                }
            });
        }
    });
    let failed = failed.into_inner().unwrap();
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

#[test]
#[ignore = "requires the installed BBC Symphony Orchestra and music-plughost (cargo build -p music-plughost)"]
fn bbc_first_version_states_are_rebuilt() {
    // the cause: the plugin's default key window (55-97) on a patch whose keys are lower
    let old = first_version("j - Basses - Long", "Strings");
    assert!(songrender::spitfire::is_first_version(&old));
    let mut p = launch(&old);
    wait(&mut p, 8000);
    let before = levels(&mut p, (24..=96).step_by(3).map(|k| k as u8));
    println!("Basses - Long, the state songs saved before the fix hold (key:peak dB)\n  {}", text(&before));
    assert!(before.iter().all(|x| x.1 < SILENT), "it was silent on every key");
    assert_eq!(p.save_state().unwrap(), old, "and the plugin gives the state back as it got it");
    drop(p);

    // a song that holds it now gets the sound's own state
    let new = songrender::plugins::state_as_loaded(PLUGIN, old.clone());
    assert_eq!(new, state_of("Discover Strings/Basses - Long"));
    assert!(!songrender::spitfire::is_first_version(&new));
    assert_eq!(songrender::plugins::state_as_loaded(PLUGIN, new.clone()), new);
    let after = levels(&mut loaded(&new, 36), 24..=54);
    println!("Basses - Long, rebuilt\n  {}", text(&after));
    assert!(after.iter().all(|x| x.1 > SOUNDS));

    // a patch of a larger edition keeps its name and plays what the Discover edition has for it
    let contra = songrender::plugins::state_as_loaded(PLUGIN, first_version("k - Contrabassoon - Long", "Woodwinds"));
    let low = levels(&mut loaded(&contra, 36), 22..=58);
    println!("Contrabassoon - Long, rebuilt\n  {}", text(&low));
    assert!(low.iter().filter(|x| x.0 >= 24 && x.0 <= 48).all(|x| x.1 > SOUNDS), "it sounds in its low range");

    // which for most of them is the audio of one of the listed sounds
    let muted = songrender::plugins::state_as_loaded(PLUGIN, first_version("a - Horn - Long (Muted)", "Brass"));
    let (a, b) = (note(&mut loaded(&muted, 55), 55), note(&mut loaded(&state_of("Discover Brass/Horns a4 - Long"), 55), 55));
    println!("Horn - Long (Muted), rebuilt, and Horns a4 - Long at key 55: {:.1} dB and {:.1} dB, {:.1} dB apart", peak_db(&a), peak_db(&b), apart_db(&a, &b));
    assert!(peak_db(&a) > SOUNDS && apart_db(&a, &b) < -100.0, "the plugin plays the same samples for both");

    // a state the plugin or a vendor preset made is loaded as it is
    assert!(!songrender::spitfire::is_first_version(&bbc().default));
    assert_eq!(songrender::plugins::state_as_loaded(PLUGIN, bbc().default.clone()), bbc().default);
}

/// Every patch file of the library, loaded the way a song saved by the first version of the patch
/// chooser now loads it, on every key: which sound, and which play the same audio.
#[test]
#[ignore = "about 10 minutes; requires the installed BBC Symphony Orchestra and music-plughost"]
fn sweep_every_patch_name() {
    let b = bbc();
    let listed = music_model::seams::make_plugins().presets(&b.id).unwrap();
    let appdata = std::env::var("APPDATA").unwrap();
    let properties = PathBuf::from(appdata).join("Spitfire Audio").join("Settings").join("Spitfire.properties");
    let files: Vec<String> = songrender::spitfire::patch_roots(&properties, PLUGIN).iter().flat_map(|r| songrender::plugins::preset_files(r, "zmulti")).map(|f| f.0).collect();
    let patches = songrender::spitfire::patches(&files);
    println!("{} patch files named the BBC way, {} listed sounds", patches.len(), listed.len());

    // (name, state, listed, every key or the 88 of a piano)
    let mut jobs: Vec<(String, Vec<u8>, bool, bool)> = patches.iter().map(|p| (p.preset.clone(), songrender::plugins::state_as_loaded(PLUGIN, first_version(&p.a_name, &p.family)), listed.contains(&p.preset), p.family == "Percussion")).collect();
    for name in listed.iter().filter(|n| patches.iter().all(|p| &p.preset != *n)) {
        jobs.push((name.clone(), state_of(name), true, false));
    }
    // a listed sound's old state is rebuilt to exactly the state choosing it now gives
    for (name, state, is_listed, _) in &jobs {
        if *is_listed {
            assert_eq!(*state, state_of(name), "{name}");
        }
    }
    let total = jobs.len();
    let queue = Mutex::new(jobs);
    let results = Mutex::new(vec![]);
    let workers: usize = std::env::var("BBC_WORKERS").ok().and_then(|s| s.parse().ok()).unwrap_or(8);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let Some((name, state, is_listed, every_key)) = queue.lock().unwrap().pop() else { break };
                let mut p = launch(&state);
                wait(&mut p, 8000);
                let (mut audio, mut keys) = (vec![], vec![]);
                for key in if every_key { 0..=127u8 } else { 21..=108u8 } {
                    let a = play(&mut p, &[Event::note_on(0, key, 0.8)], 47);
                    audio.extend_from_slice(&a);
                    audio.extend_from_slice(&play(&mut p, &[Event::note_off(0, key)], 94));
                    if peak_db(&a) > SOUNDS {
                        keys.push(key);
                    }
                }
                let bytes: Vec<u8> = audio.iter().flat_map(|x| x.to_le_bytes()).collect();
                let hash: String = Sha256::digest(&bytes).iter().take(8).map(|b| format!("{b:02x}")).collect();
                let mut r = results.lock().unwrap();
                r.push((name, is_listed, keys, hash));
                if r.len() % 25 == 0 {
                    println!("{} of {total}", r.len());
                }
            });
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort();
    let out = std::env::var_os("BBC_SWEEP_OUT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("real_bbc_sweep.json"));
    let json: Vec<serde_json::Value> = results.iter().map(|(name, is_listed, keys, hash)| serde_json::json!({ "name": name, "listed": is_listed, "keys": keys, "audio": hash })).collect();
    std::fs::write(&out, serde_json::to_string_pretty(&json).unwrap()).unwrap();

    let named: Vec<_> = results.iter().filter(|r| patches.iter().any(|p| p.preset == r.0)).collect();
    let silent: Vec<&str> = named.iter().filter(|r| r.2.is_empty()).map(|r| r.0.as_str()).collect();
    let distinct: std::collections::HashSet<&str> = named.iter().filter(|r| !r.2.is_empty()).map(|r| r.3.as_str()).collect();
    println!("{} of the {} patch names sound, with {} different sounds between them; {} are silent:\n  {}", named.len() - silent.len(), named.len(), distinct.len(), silent.len(), silent.join("\n  "));
    let of_listed: Vec<_> = results.iter().filter(|r| r.1).collect();
    let listed_distinct: std::collections::HashSet<&str> = of_listed.iter().map(|r| r.3.as_str()).collect();
    let listed_silent: Vec<&str> = of_listed.iter().filter(|r| r.2.is_empty()).map(|r| r.0.as_str()).collect();
    println!("{} listed sounds, {} different, {} silent\nresults: {}", of_listed.len(), listed_distinct.len(), listed_silent.len(), out.display());
    assert!(listed_silent.is_empty(), "listed sounds that are silent: {listed_silent:?}");
    assert_eq!(listed_distinct.len(), of_listed.len(), "every listed sound is its own sound");
}
