use music_library::index::{scan, write_index, Pack};
use serde_json::{json, Value};
use std::{path::{Path,PathBuf}, sync::atomic::{AtomicBool,Ordering}};
fn dir() -> PathBuf { let p=std::env::temp_dir().join(format!("music-library-scan-{}",std::process::id())); let _=std::fs::remove_dir_all(&p); std::fs::create_dir_all(&p).unwrap(); p }
fn analyse(pack:&Pack,path:&Path)->Result<(Value,Value),String> {
    if path.file_stem().unwrap()=="broken" { return Err("unreadable".into()); }
    let name=path.file_stem().unwrap().to_string_lossy();
    Ok((json!({"id":format!("{}/{name}",pack.name),"name":name,"pack":pack.name,"kind":"one_shot","type":"kick","tags":[],"ai_ok":true,"unknown":"preserved"}),json!({"length_s":1.0})))
}
#[test]
fn cold_incremental_changed_removed_errors_and_atomic_cancel() {
    let d=dir(); let root=d.join("pack"); std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("kick.wav"), b"one").unwrap(); std::fs::write(root.join("broken.flac"), b"bad").unwrap();
    let packs=[Pack{name:"pack".into(),root:root.clone()}]; let cancel=AtomicBool::new(false);
    let first=scan(None,&packs,&cancel,analyse).unwrap();
    assert_eq!((first.stats.analysed,first.stats.errors),(1,1));
    let index=d.join("index.json"); write_index(&index,&first,&cancel).unwrap();
    let original=std::fs::read(&index).unwrap();
    let mut old=first.document.clone(); old["custom"] = json!({"kept":true});
    let second=scan(Some(&old),&packs,&cancel,analyse).unwrap();
    assert_eq!((second.stats.reused,second.stats.errors),(1,1)); assert_eq!(second.document["custom"]["kept"],true);
    assert_eq!(second.document["samples"]["pack/kick"]["unknown"],"preserved");
    std::fs::write(root.join("kick.wav"), b"changed length").unwrap();
    let mut previous=second.document.clone(); previous["samples"]["pack/kick"]["external_field"]=json!({"keep":true});
    let third=scan(Some(&previous),&packs,&cancel,analyse).unwrap(); assert_eq!(third.stats.analysed,1);
    assert_eq!(third.document["samples"]["pack/kick"]["external_field"]["keep"],true);
    std::fs::remove_file(root.join("kick.wav")).unwrap();
    let fourth=scan(Some(&third.document),&packs,&cancel,analyse).unwrap(); assert_eq!(fourth.stats.removed,1); assert!(fourth.document["samples"].get("pack/kick").is_none());
    cancel.store(true,Ordering::Relaxed); assert!(write_index(&index,&fourth,&cancel).is_err()); assert_eq!(std::fs::read(&index).unwrap(),original);
    assert!(scan(Some(&third.document),&packs,&cancel,analyse).is_err());
    cancel.store(false,Ordering::Relaxed); std::fs::remove_dir_all(&root).unwrap(); assert!(scan(Some(&third.document),&packs,&cancel,analyse).is_err()); assert_eq!(std::fs::read(&index).unwrap(),original);
    let _=std::fs::remove_dir_all(d);
}
