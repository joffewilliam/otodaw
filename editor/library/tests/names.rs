//! Compares `music_library::names` with the output of `tools/music/daw/library.py`
//! (`names_expected.json`, written by `make_names_fixture.py`).

use indexmap::IndexMap;
use music_library::names;
use serde_json::Value;
use std::path::Path;

fn expected() -> Value {
    serde_json::from_str(include_str!("names_expected.json")).expect("fixture parses")
}

/// Exact equality, except floats may differ by 1e-9. An integer never equals a float, and object key order must match.
fn same(path: &str, got: &Value, want: &Value, errs: &mut Vec<String>) {
    match (got, want) {
        (Value::Number(a), Value::Number(b)) => {
            if a.is_f64() != b.is_f64() {
                errs.push(format!("{path}: number kind differs: got {a}, want {b}"));
            } else if a.is_f64() {
                let (x, y) = (a.as_f64().unwrap(), b.as_f64().unwrap());
                if (x - y).abs() > 1e-9 {
                    errs.push(format!("{path}: got {x}, want {y}"));
                }
            } else if a != b {
                errs.push(format!("{path}: got {a}, want {b}"));
            }
        }
        (Value::Object(a), Value::Object(b)) => {
            let ka: Vec<&String> = a.keys().collect();
            let kb: Vec<&String> = b.keys().collect();
            if ka != kb {
                errs.push(format!("{path}: keys differ: got {ka:?}, want {kb:?}"));
                return;
            }
            for (k, v) in b {
                same(&format!("{path}.{k}"), &a[k], v, errs);
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            if a.len() != b.len() {
                errs.push(format!("{path}: length got {}, want {}: {a:?} vs {b:?}", a.len(), b.len()));
                return;
            }
            for (i, (x, y)) in a.iter().zip(b).enumerate() {
                same(&format!("{path}[{i}]"), x, y, errs);
            }
        }
        _ => {
            if got != want {
                errs.push(format!("{path}: got {got}, want {want}"));
            }
        }
    }
}

fn report(what: &str, total: usize, errs: Vec<String>) {
    println!("{what}: {} checked, {} differences", total, errs.len());
    assert!(errs.is_empty(), "{what}: {} differences, first {}:\n{}", errs.len(), errs.len().min(25), errs[..errs.len().min(25)].join("\n"));
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect()
}

fn sorted(items: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = items.iter().map(|s| s.to_string()).collect();
    v.sort();
    v
}

#[test]
fn constants_match_python() {
    let e = expected();
    let c = &e["constants"];
    assert_eq!(strs(&c["TYPES"]), names::TYPES.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    let pairs = |v: &Value| -> Vec<(String, String)> {
        match v {
            Value::Array(a) => a.iter().map(|p| (p[0].as_str().unwrap().into(), p[1].as_str().unwrap().into())).collect(),
            Value::Object(o) => o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().into())).collect(),
            _ => panic!("pairs"),
        }
    };
    let own = |p: &[(&str, &str)]| -> Vec<(String, String)> { p.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect() };
    assert_eq!(pairs(&c["EXCLUDED_LIBS"]), own(names::EXCLUDED_LIBS));
    assert_eq!(pairs(&c["PACK_HINT"]), own(names::PACK_HINT));
    assert_eq!(pairs(&c["TYPE_RULES"]), own(names::TYPE_RULES));
    assert_eq!(pairs(&c["SHORT_NAME_RULES"]), own(names::SHORT_NAME_RULES));
    assert_eq!(c["SHORT_NAME_WORDS"].as_u64().unwrap() as usize, names::SHORT_NAME_WORDS);
    assert_eq!(strs(&c["NO_KEY_LOOPS"]), sorted(names::NO_KEY_LOOPS));
    assert_eq!(pairs(&c["FOLDER_RULES"]), own(names::FOLDER_RULES));
    // ONLY_DIRS
    for (lib, dirs) in c["ONLY_DIRS"].as_object().unwrap() {
        let mut got: Vec<String> = names::only_dirs(lib).expect("library has only_dirs").iter().map(|s| s.to_string()).collect();
        got.sort();
        assert_eq!(strs(dirs), got);
    }
    assert!(names::only_dirs("edmprod_analog").is_none());
    assert_eq!(c["ONLY_DIRS"].as_object().unwrap().len(), 1);
    // PACK_FORCE
    let pf = c["PACK_FORCE"].as_object().unwrap();
    assert_eq!(pf.len(), names::PACK_FORCE.len());
    for (pack, ty, may) in names::PACK_FORCE {
        assert_eq!(pf[*pack][0].as_str().unwrap(), *ty);
        assert_eq!(strs(&pf[*pack][1]), sorted(may), "{pack}");
    }
    assert_eq!(strs(&c["FOLDER_FIRST"]), sorted(names::FOLDER_FIRST));
    let note_pc = c["NOTE_PC"].as_object().unwrap();
    assert_eq!(note_pc.len(), names::NOTE_PC.len());
    for (l, p) in names::NOTE_PC {
        assert_eq!(note_pc[*l].as_i64().unwrap(), *p);
    }
    assert_eq!(strs(&c["PC_NAMES"]), names::PC_NAMES.iter().map(|s| s.to_string()).collect::<Vec<_>>());
    assert_eq!(strs(&c["GENERIC_DIRS"]), sorted(names::GENERIC_DIRS));
    assert_eq!(strs(&c["LOOP_AS_DRUM"]), sorted(names::LOOP_AS_DRUM));
    assert_eq!(strs(&c["LOOP_AS_TOP"]), sorted(names::LOOP_AS_TOP));
    assert_eq!(strs(&c["NO_LOOP_TYPES"]), sorted(names::NO_LOOP_TYPES));
    assert_eq!(strs(&c["LOOP_GUESS_TYPES"]), sorted(names::LOOP_GUESS_TYPES));
    assert_eq!(c["LOOP_GUESS_HAS_NONE"], Value::Bool(true));
    assert_eq!(strs(&c["KEY_TYPES"]), sorted(names::KEY_TYPES));
    assert_eq!(strs(&c["STOP_TAGS"]), sorted(names::STOP_TAGS));
    assert_eq!(strs(&c["DESCRIPTORS"]), sorted(names::DESCRIPTORS));
}

#[test]
fn make_record_matches_python() {
    let e = expected();
    let cases = e["cases"].as_array().unwrap();
    assert!(cases.len() >= 400);
    let mut errs = Vec::new();
    for (i, c) in cases.iter().enumerate() {
        let root = Path::new(c["root"].as_str().unwrap());
        let path = root.join(c["rel"].as_str().unwrap());
        let rec = names::make_record(c["pack"].as_str().unwrap(), root, &path, &c["m"]);
        let label = format!("case {i} {}", c["rel"].as_str().unwrap());
        same(&label, &Value::Object(rec), &c["rec"], &mut errs);
    }
    report("make_record cases", cases.len(), errs);
}

#[test]
fn id_collision_matches_python() {
    let e = expected();
    let list = e["collisions"].as_array().unwrap();
    for c in list {
        assert_eq!(names::id_with_collision(c["id"].as_str().unwrap(), c["path"].as_str().unwrap()), c["final"].as_str().unwrap());
    }
    // every stored case whose index id carries a suffix must be reproduced from the readable id
    for c in e["cases"].as_array().unwrap() {
        if let Some(fin) = c.get("final_id") {
            let id = c["rec"]["id"].as_str().unwrap();
            assert!(fin.as_str().unwrap().starts_with(id));
        }
    }
    println!("id collisions: {} checked", list.len());
}

fn key_json(k: Option<names::NameKey>) -> Value {
    match k {
        None => Value::Null,
        Some(k) => serde_json::json!({
            "pc": k.pc,
            "mode": k.mode,
            "octave": k.octave,
            "at": k.at,
            "weak": k.weak,
        }),
    }
}

#[test]
fn sd_and_bd_are_a_snare_and_a_kick_only_in_a_short_name() {
    // drum machine names
    assert_eq!(names::type_from_text("011_909_AttackSD_1"), Some("snare"));
    assert_eq!(names::type_from_text("012_909_AttackBD_1"), Some("kick"));
    assert_eq!(names::type_from_text("SD"), Some("snare"));
    // sound design recordings: SD is not a snare here
    assert_eq!(names::type_from_text("EFX SD Wind Soft Whistling Gusts 04"), None);
    assert_eq!(names::type_from_text("EFX SD Fire in Metal Stove 03"), None);
    assert_eq!(names::type_from_text("Mini Countryman F60 SD 03 - EXT DRY - start drive away"), None);
    assert_eq!(names::type_from_text("EFX SD Flash 24 Ride Rivets 02"), Some("ride"));
    // the folder of a long name is read the same way
    assert_eq!(names::type_from_dirs(&["Sonniss", "Mini Countryman F60 SD"], false), None);
    assert_eq!(names::type_from_dirs(&["TR8", "SD"], false), Some("snare"));
    // a whole word says it in a name of any length
    assert_eq!(names::type_from_text("Big Room Layered Snare Hit Wet 03"), Some("snare"));
}

#[test]
fn a_lone_last_letter_is_a_key_only_for_a_sound_with_a_pitch() {
    let m = serde_json::json!({"length_s": 0.4, "peak_db": -1.0});
    let key_of = |rel: &str| {
        let root = Path::new("/lib/x");
        let rec = names::make_record("x", root, &root.join(rel), &m);
        (rec["type"].as_str().map(String::from), rec["key"].as_str().map(String::from), rec["key_source"].as_str().map(String::from))
    };
    let some = |t: &str, k: &str, s: &str| (Some(t.to_string()), Some(k.to_string()), Some(s.to_string()));
    assert_eq!(key_of("808s/Clean 808 F.wav"), some("808", "F", "name"));
    // take A of a snare, and of a sound design recording that used to be read as a snare in A
    assert_eq!(key_of("Drums/Snare A.wav"), (Some("snare".into()), None, None));
    assert_eq!(key_of("Cymbal Flash/EFX SD Lfe Pulsing Ring Out 02 A.wav").1, None);
    assert_ne!(key_of("Cymbal Flash/EFX SD Lfe Pulsing Ring Out 02 A.wav").0, Some("snare".to_string()));
    // a key that is written as one still counts for any sound
    assert_eq!(key_of("Drums/Snare (A).wav"), some("snare", "A", "name"));
    assert_eq!(key_of("Drums/Snare F#.wav"), some("snare", "F#", "name"));
    assert_eq!(key_of("Kit Gm/Clap 2.wav"), some("clap", "Gm", "folder"));
    assert_eq!(key_of("Kit G/Clap 2.wav"), (Some("clap".into()), None, None));
    // the key that is sure counts before the last letter
    assert_eq!(key_of("F# Bass 01 A.wav"), some("bass", "F#", "name"));
    assert!(names::parse_key("Ring Out 02 A").unwrap().weak);
    assert!(!names::parse_key("Ring Out (A)").unwrap().weak);
}

fn num_opt(v: &Value) -> Option<f64> {
    v.as_f64()
}

#[test]
fn text_functions_match_python() {
    let e = expected();
    let texts = e["texts"].as_array().unwrap();
    assert!(texts.len() >= 300);
    let mut errs = Vec::new();
    for t in texts {
        let s = t["t"].as_str().unwrap();
        let tag = format!("{s:?}");
        same(&format!("slug {tag}"), &Value::String(names::slug(s)), &t["slug"], &mut errs);
        same(&format!("norm {tag}"), &Value::String(names::norm(s)), &t["norm"], &mut errs);
        same(&format!("key {tag}"), &key_json(names::parse_key(s)), &t["key"], &mut errs);
        for (loose, field) in [(false, "bpm"), (true, "bpm_loose")] {
            let got = names::parse_bpm(s, loose);
            let want = num_opt(&t[field]);
            if got != want {
                errs.push(format!("{field} {tag}: got {got:?}, want {want:?}"));
            }
        }
        let ty = names::type_from_text(s).map_or(Value::Null, |x| Value::String(x.into()));
        same(&format!("type {tag}"), &ty, &t["type"], &mut errs);
        if names::is_demo(s) != t["demo"].as_bool().unwrap() {
            errs.push(format!("is_demo {tag}"));
        }
    }
    report("slug/norm/parse_key/parse_bpm/type_from_text/is_demo", texts.len(), errs);
}

#[test]
fn type_from_dirs_matches_python() {
    let e = expected();
    let list = e["dirs"].as_array().unwrap();
    for c in list {
        let dirs = strs(&c["dirs"]);
        let got = names::type_from_dirs(&dirs, c["foley"].as_bool().unwrap());
        assert_eq!(got.map(str::to_string), c["type"].as_str().map(str::to_string), "{dirs:?}");
    }
    println!("type_from_dirs: {} checked", list.len());
}

#[test]
fn guess_type_matches_python() {
    let e = expected();
    let list = e["guess"].as_array().unwrap();
    assert!(list.len() > 100);
    for c in list {
        assert_eq!(names::guess_type(&c["m"], c["kind"].as_str().unwrap()), c["type"].as_str().unwrap(), "{c}");
    }
    println!("guess_type: {} checked", list.len());
}

#[test]
fn finish_tags_matches_python() {
    let e = expected();
    let ft = &e["finish_tags"];
    let mut records: IndexMap<String, Value> =
        ft["input"].as_array().unwrap().iter().map(|p| (p[0].as_str().unwrap().to_string(), p[1].clone())).collect();
    assert!(records.len() >= 40);
    names::finish_tags(&mut records);
    let got = Value::Array(records.iter().map(|(k, v)| Value::Array(vec![Value::String(k.clone()), v.clone()])).collect());
    let mut errs = Vec::new();
    same("finish_tags", &got, &ft["output"], &mut errs);
    let with_pct = records.values().filter(|r| r.get("bright_pct").is_some()).count();
    assert!(with_pct >= 40, "only {with_pct} records got bright_pct");
    report("finish_tags records", records.len(), errs);
}
