//! The scanner: separate processes, time limit, crash and failure lists, cache reuse.
//! Covers src/scan.rs and src/host/scan.rs.

mod common;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use common::*;
use plughost::scan::*;
use plughost::Format;

fn temp_dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(plughost::win::unique_name(name));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn entry<'a>(r: &'a ScanReport, path: &str) -> &'a ScanEntry {
    r.entries.iter().find(|e| e.path == path).unwrap_or_else(|| panic!("no entry for {path}"))
}

#[test]
fn scans_in_separate_processes_and_caches() {
    let dir = temp_dir("scan-test");
    let plugins = dir.join("plugins");
    std::fs::create_dir_all(plugins.join("Vendor").join("Good.vst3").join("Contents").join("x86_64-win")).unwrap();
    // a bundle whose binary is not a DLL, and a stray single-file plugin
    let bundle_bin = plugins.join("Vendor").join("Good.vst3").join("Contents").join("x86_64-win").join("Good.vst3");
    std::fs::write(&bundle_bin, b"not a dll").unwrap();
    std::fs::write(plugins.join("single.vst3"), b"also not a dll").unwrap();
    std::fs::write(plugins.join("readme.txt"), b"ignored").unwrap();
    let cache = dir.join("cache").join("plugins.json");
    let folders = vec![(plugins.clone(), Format::Vst3)];
    let extra = vec![
        ("internal:sine".to_string(), Format::Internal),
        ("internal:crash".to_string(), Format::Internal),
        ("internal:hang".to_string(), Format::Internal),
    ];
    let mut opts = scan_opts();
    opts.timeout = Duration::from_secs(2);

    let t = Instant::now();
    let r = scan(&cache, &folders, &extra, &opts).unwrap();
    let took = t.elapsed();
    println!("first scan {took:?}");
    for e in &r.entries {
        println!("  {:?} {} {:?} {} ms", e.status, e.path, e.error, e.scan_ms);
    }
    assert_eq!(r.entries.len(), 5);
    assert_eq!(r.scanned.len(), 5);
    assert_eq!(r.reused, 0);
    let good = entry(&r, &plugins.join("Vendor").join("Good.vst3").to_string_lossy());
    assert_eq!(good.status, ScanStatus::Failed);
    assert!(good.error.as_deref().unwrap().contains("can't load"), "{:?}", good.error);
    assert_eq!(entry(&r, &plugins.join("single.vst3").to_string_lossy()).status, ScanStatus::Failed);
    let sine = entry(&r, "internal:sine");
    assert_eq!(sine.status, ScanStatus::Ok);
    assert_eq!(sine.classes[0].name, "Test Sine");
    assert_eq!(sine.classes[0].kind, plughost::Kind::Instrument);
    assert_eq!(sine.classes[0].channels(), (0, 2));
    let crash = entry(&r, "internal:crash");
    assert_eq!(crash.status, ScanStatus::Crashed);
    assert!(crash.error.as_deref().unwrap().contains("c0000005"), "{:?}", crash.error);
    let hang = entry(&r, "internal:hang");
    assert_eq!(hang.status, ScanStatus::TimedOut);
    assert!(hang.scan_ms >= 2000 && hang.scan_ms < 4000);
    // parallel: the 2 s hang didn't hold up the rest
    assert!(took < Duration::from_secs(4), "{took:?}");
    assert_eq!(r.failed().count(), 4);
    assert!(cache.is_file());

    // nothing changed: everything from the cache, failures not retried
    let r2 = scan(&cache, &folders, &extra, &opts).unwrap();
    assert_eq!(r2.scanned.len(), 0);
    assert_eq!(r2.reused, 5);
    assert_eq!(r2.entries, r.entries);

    // a changed file is scanned again, a removed one leaves the cache
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&bundle_bin, b"a different not-a-dll").unwrap();
    std::fs::remove_file(plugins.join("single.vst3")).unwrap();
    let r3 = scan(&cache, &folders, &extra, &opts).unwrap();
    assert_eq!(r3.scanned, vec![plugins.join("Vendor").join("Good.vst3").to_string_lossy().into_owned()]);
    assert_eq!(r3.removed, 1);
    assert_eq!(r3.entries.len(), 4);

    // retry_failed scans the failed ones again
    opts.retry_failed = true;
    let r4 = scan(&cache, &folders, &extra, &opts).unwrap();
    assert_eq!(r4.scanned.len(), 3);
    assert_eq!(r4.reused, 1);

    // the cache file survives a reload
    let c = ScanCache::load(&cache);
    assert_eq!(c.entries.len(), 4);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn corrupt_cache_starts_fresh() {
    let dir = temp_dir("scan-corrupt");
    let cache = dir.join("plugins.json");
    std::fs::write(&cache, b"{ not json").unwrap();
    let r = scan(&cache, &[], &[("internal:sine".into(), Format::Internal)], &scan_opts()).unwrap();
    assert_eq!(r.scanned.len(), 1);
    assert_eq!(ScanCache::load(&cache).entries.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn finds_bundles_and_files_but_not_inside_bundles() {
    let dir = temp_dir("scan-find");
    let b = dir.join("A.vst3").join("Contents").join("x86_64-win");
    std::fs::create_dir_all(&b).unwrap();
    std::fs::write(b.join("A.vst3"), b"x").unwrap();
    std::fs::create_dir_all(dir.join("sub").join("deeper")).unwrap();
    std::fs::write(dir.join("sub").join("deeper").join("B.vst3"), b"x").unwrap();
    std::fs::write(dir.join("sub").join("C.clap"), b"x").unwrap();
    let v = find_files(&[(dir.clone(), Format::Vst3)]);
    let names: Vec<String> = v.iter().map(|(p, _)| p.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["A.vst3", "B.vst3"]);
    let c = find_files(&[(dir.clone(), Format::Clap)]);
    assert_eq!(c.len(), 1);
    assert_eq!(vst3_binary(&dir.join("A.vst3")).unwrap(), b.join("A.vst3"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "scans this PC's plugin folders"]
fn scan_this_pc() {
    let mut folders = default_folders();
    folders.push((PathBuf::from(r"D:\New folder\tools\music\surge-xt"), Format::Vst3));
    folders.push((PathBuf::from(r"D:\New folder\tools\music\surge-xt"), Format::Clap));
    folders.push((PathBuf::from(r"D:\New folder\tools\music\sfizz_x"), Format::Vst3));
    folders.push((PathBuf::from(r"D:\New folder\tools\music\sfizz_x"), Format::Clap));
    let cache = reports().join("scan_cache.json");
    let _ = std::fs::remove_file(&cache);
    let mut opts = scan_opts();
    opts.timeout = Duration::from_secs(120);
    let t = Instant::now();
    let r = scan(&cache, &folders, &[], &opts).unwrap();
    let mut out = format!("scanned {} files in {:.1} s\n", r.entries.len(), t.elapsed().as_secs_f64());
    for e in &r.entries {
        out.push_str(&format!("{:?} {:?} {} ({} ms){}\n", e.status, e.format, e.path, e.scan_ms, e.error.as_ref().map(|x| format!(": {x}")).unwrap_or_default()));
        for c in &e.classes {
            let (i, o) = c.channels();
            out.push_str(&format!("    {} | {} | {} | {:?} | in {i} out {o} | {}{}\n", c.name, c.vendor, c.version, c.kind, c.category, c.error.as_ref().map(|x| format!(" | error: {x}")).unwrap_or_default()));
        }
    }
    let t = Instant::now();
    let again = scan(&cache, &folders, &[], &opts).unwrap();
    out.push_str(&format!("rescan: {} reused, {} scanned, {:.0} ms\n", again.reused, again.scanned.len(), t.elapsed().as_secs_f64() * 1000.0));
    print!("{out}");
    std::fs::write(reports().join("scan.txt"), &out).unwrap();
    assert!(r.ok().any(|e| e.classes.iter().any(|c| c.name == "Surge XT")));
    assert_eq!(again.scanned.len(), 0);
}

/// The progress callback names each file as it finishes, and a plugin that crashes or hangs in
/// the scan doesn't stop the files after it.
#[test]
fn progress_names_every_file_and_a_crash_does_not_stop_the_scan() {
    use std::sync::Mutex;
    let dir = temp_dir("scan-progress");
    let cache = dir.join("plugins.json");
    let extra = vec![
        ("internal:crash".to_string(), Format::Internal),
        ("internal:sine".to_string(), Format::Internal),
        ("internal:hang".to_string(), Format::Internal),
        ("internal:delay".to_string(), Format::Internal),
    ];
    let mut opts = scan_opts();
    opts.timeout = Duration::from_secs(2);
    // one at a time, so the files after the crash run after it
    opts.parallel = 1;
    let seen: Mutex<Vec<ScanProgress>> = Mutex::new(vec![]);
    let r = scan_with_progress(&cache, &[], &extra, &opts, &|p| seen.lock().unwrap().push(p.clone())).unwrap();
    let seen = seen.into_inner().unwrap();

    // a first call before any file, then one per file, counting up to the total
    assert_eq!(seen.len(), 5, "{seen:?}");
    assert_eq!((seen[0].done, seen[0].total, seen[0].path.as_deref()), (0, 4, None));
    assert_eq!(seen.iter().skip(1).map(|p| p.done).collect::<Vec<_>>(), [1, 2, 3, 4]);
    assert!(seen.iter().all(|p| p.total == 4));
    let status_of = |path: &str| seen.iter().find(|p| p.path.as_deref() == Some(path)).unwrap_or_else(|| panic!("no progress for {path}")).clone();
    let crash = status_of("internal:crash");
    assert_eq!(crash.status, Some(ScanStatus::Crashed));
    assert!(crash.error.as_deref().unwrap().contains("c0000005"), "{:?}", crash.error);
    assert_eq!(status_of("internal:hang").status, Some(ScanStatus::TimedOut));
    assert_eq!(status_of("internal:sine").status, Some(ScanStatus::Ok));
    assert_eq!(status_of("internal:sine").error, None);

    // the plugins that scanned fine are in the result, with the crashed and hung ones listed apart
    assert_eq!(r.ok().count(), 2);
    assert_eq!(r.failed().count(), 2);
    assert!(r.ok().any(|e| e.classes.iter().any(|c| c.name == "Test Sine")));
    assert_eq!(ScanCache::load(&cache).entries.len(), 4, "the cache holds all four");

    // a second scan has nothing to do: the callback is called once, with nothing to scan
    let again: Mutex<Vec<ScanProgress>> = Mutex::new(vec![]);
    let r2 = scan_with_progress(&cache, &[], &extra, &opts, &|p| again.lock().unwrap().push(p.clone())).unwrap();
    assert_eq!(r2.scanned.len(), 0);
    assert_eq!(again.into_inner().unwrap().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}
