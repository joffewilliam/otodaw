//! `--scan`: loads one plugin file, lists its classes and writes them as JSON. The scanner in
//! the client runs this in a throwaway process per file, with a time limit.

use plughost::protocol::*;
use plughost::scan::ScannedClass;

use super::{clap, internal, vst3, Backend, Shared};

pub fn run(path: &str, format: &str, out: &str) -> i32 {
    plughost::win::no_crash_dialogs();
    let result = match Format::parse(format) {
        Some(Format::Vst3) => scan_vst3(path),
        Some(Format::Clap) => scan_clap(path),
        Some(Format::Internal) => scan_internal(path),
        None => Err(format!("unknown format {format}")),
    };
    let json = match &result {
        Ok(classes) => serde_json::json!({ "ok": true, "classes": classes }),
        Err(e) => serde_json::json!({ "ok": false, "error": e }),
    };
    let tmp = format!("{out}.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(&json).unwrap()).is_err() || std::fs::rename(&tmp, out).is_err() {
        return 2;
    }
    if result.is_ok() {
        0
    } else {
        1
    }
}

fn scan_internal(path: &str) -> Result<Vec<ScannedClass>, String> {
    match path {
        // test hooks for the scanner's crash and time-limit handling
        "internal:crash" => super::crash_now(),
        "internal:hang" => loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
        },
        _ => {}
    }
    let p = internal::load(path, Shared::new(0))?;
    Ok(vec![ScannedClass::from_info(&p.info(), "")])
}

fn scan_vst3(path: &str) -> Result<Vec<ScannedClass>, String> {
    unsafe {
        windows_sys::Win32::System::Ole::OleInitialize(std::ptr::null_mut());
    }
    let module = vst3::load_module(std::path::Path::new(path))?;
    let mut out = Vec::new();
    for c in vst3::classes(&module) {
        if c.category != "Audio Module Class" {
            continue;
        }
        let id = vst3::tuid_hex(&c.cid);
        // instantiate it to read the buses
        match vst3::Vst3Plugin::load(path, Some(&id), Shared::new(0)) {
            Ok(p) => {
                let mut s = ScannedClass::from_info(&p.info(), &c.sub_categories);
                s.sdk_version = c.sdk_version.clone();
                out.push(s);
            }
            Err(e) => out.push(ScannedClass {
                class_id: id,
                name: c.name.clone(),
                vendor: c.vendor.clone(),
                version: c.version.clone(),
                kind: Kind::Other,
                category: c.sub_categories.clone(),
                inputs: Vec::new(),
                outputs: Vec::new(),
                sdk_version: c.sdk_version.clone(),
                error: Some(e),
            }),
        }
    }
    if out.is_empty() {
        return Err("no audio classes in the file".into());
    }
    Ok(out)
}

fn scan_clap(path: &str) -> Result<Vec<ScannedClass>, String> {
    unsafe {
        windows_sys::Win32::System::Ole::OleInitialize(std::ptr::null_mut());
    }
    let entry = clap::load_entry(path)?;
    let version = clap::clap_version(&entry);
    let mut out = Vec::new();
    for d in clap::descriptors(&entry) {
        let category = d.features.join("|");
        // instantiate it to read the ports
        match clap::ClapPlugin::load(path, Some(&d.id), Shared::new(0)) {
            Ok(p) => {
                let mut s = ScannedClass::from_info(&p.info(), &category);
                s.sdk_version = version.clone();
                out.push(s);
            }
            Err(e) => out.push(ScannedClass {
                class_id: d.id.clone(),
                name: d.name.clone(),
                vendor: d.vendor.clone(),
                version: d.version.clone(),
                kind: Kind::Other,
                category,
                inputs: Vec::new(),
                outputs: Vec::new(),
                sdk_version: version.clone(),
                error: Some(e),
            }),
        }
    }
    if out.is_empty() {
        return Err("no plugins in the file".into());
    }
    Ok(out)
}
