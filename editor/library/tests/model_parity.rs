use music_library::ModelLibrary;
use music_model::{py::PyVal, seams::Library};
use serde_json::Value;
use std::path::Path;

#[test]
fn model_seam_matches_python_records_queries_rows_and_tables() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let index: Value = serde_json::from_slice(&std::fs::read(dir.join("../core/tests/browser/small_index.json")).unwrap()).unwrap();
    let expected: Value = serde_json::from_slice(&std::fs::read(dir.join("tests/seam_expected.json")).unwrap()).unwrap();
    let mut lib = ModelLibrary::load(&dir.join("../core/tests/browser/small_index.json")).unwrap();
    let records = index["samples"].as_object().unwrap();
    assert_eq!(lib.ids().unwrap(), records.keys().cloned().collect::<Vec<_>>());
    for (id, raw) in records { assert_eq!(lib.get(id).unwrap().unwrap().to_json(), *raw, "record {id}"); }
    assert!(lib.get("not/a/sample").unwrap().is_none());
    for case in expected["queries"].as_array().unwrap() {
        let args: Vec<String> = case["args"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
        let query = lib.parse_query(&args).unwrap();
        assert_eq!(PyVal::Dict(query.clone()).to_json(), case["query"], "query {args:?}");
        let found = lib.search(&query).unwrap();
        let rows = found.rows;
        assert_eq!(PyVal::List(rows.clone()).to_json(), case["rows"], "rows {args:?}");
        assert_eq!(found.total as u64, case["total"].as_u64().unwrap(), "how many fit {args:?}");
        assert_eq!(serde_json::json!(found.unused), case["unused"], "words left out {args:?}");
        assert_eq!(lib.table(&rows, query.get("key").is_some()).unwrap(), case["table"].as_str().unwrap(), "table {args:?}");
    }
}
