use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::prompt::{SchemaError, SchemaStore};

fn schema_dir(files: &[(&str, &str)]) -> TempDir {
    let directory = tempfile::tempdir().expect("temporary directory");
    for (name, content) in files {
        fs::write(directory.path().join(name), content).expect("write schema");
    }
    directory
}

fn load(files: &[(&str, &str)], name: &str) -> Result<Value, SchemaError> {
    let directory = schema_dir(files);
    SchemaStore::from_dir(directory.path())?
        .load(name)
        .map(Value::Object)
}

#[test]
fn loads_object_schemas() {
    let schema = load(
        &[(
            "bot.json",
            r#"{"type":"object","properties":{"answer_body":{"type":"string"}}}"#,
        )],
        " bot ",
    )
    .expect("schema");
    assert_eq!(schema["type"], "object");
    assert_eq!(
        schema["properties"]["answer_body"],
        json!({"type": "string"})
    );
}

#[test]
fn rejects_names_that_leave_the_directory() {
    for name in ["../bot", "a/b", "a\\b", ".", ".."] {
        assert!(
            matches!(load(&[], name), Err(SchemaError::PathSeparator(_))),
            "{name:?}"
        );
    }
    for name in ["", "  "] {
        assert!(matches!(load(&[], name), Err(SchemaError::MissingName)));
    }
}

#[test]
fn rejects_duplicate_empty_and_non_object_documents() {
    for content in [
        r#"{"a":1,"a":2}"#,
        r#"{"a":{"b":1,"b":2}}"#,
        "[1,2]",
        r#"{"a":"#,
    ] {
        assert!(
            matches!(
                load(&[("s.json", content)], "s"),
                Err(SchemaError::Json { .. })
            ),
            "{content:?}"
        );
    }
    assert!(matches!(
        load(&[("s.json", "{}")], "s"),
        Err(SchemaError::Empty(_))
    ));
    assert!(matches!(load(&[], "s"), Err(SchemaError::Read { .. })));
}

#[test]
fn bounds_schema_nesting_depth() {
    let nested = |depth: usize| format!("{}1{}", r#"{"a":"#.repeat(depth), "}".repeat(depth));
    assert!(load(&[("s.json", &nested(127))], "s").is_ok());
    assert!(matches!(
        load(&[("s.json", &nested(128))], "s"),
        Err(SchemaError::Json { .. })
    ));
}

#[test]
fn caps_schema_reads_at_one_mebibyte() {
    let limit = 1 << 20;
    let fitting = format!(r#"{{"k":"{}"}}"#, "x".repeat(limit - 8));
    assert_eq!(fitting.len(), limit);
    assert!(load(&[("s.json", &fitting)], "s").is_ok());
    let oversized = format!(r#"{{"k":"{}"}}"#, "x".repeat(limit - 7));
    assert!(matches!(
        load(&[("s.json", &oversized)], "s"),
        Err(SchemaError::TooLarge(_))
    ));
}

#[test]
fn requires_a_directory_path() {
    for dir in ["", "."] {
        assert!(matches!(
            SchemaStore::from_dir(Path::new(dir)),
            Err(SchemaError::MissingDir)
        ));
    }
}

#[test]
fn requires_an_existing_directory() {
    let directory = schema_dir(&[("s.json", "{}")]);
    assert!(matches!(
        SchemaStore::from_dir(&directory.path().join("missing")),
        Err(SchemaError::Dir { .. })
    ));
    assert!(matches!(
        SchemaStore::from_dir(&directory.path().join("s.json")),
        Err(SchemaError::NotDir(_))
    ));
}

#[test]
fn repository_schemas_load() {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../configs/schemas");
    let store = SchemaStore::from_dir(&directory).expect("schema store");
    let mut names: Vec<String> = fs::read_dir(&directory)
        .expect("schema directory")
        .map(|entry| entry.expect("schema entry").file_name())
        .filter_map(|name| name.to_str()?.strip_suffix(".json").map(str::to_owned))
        .collect();
    names.sort_unstable();
    assert!(names.iter().any(|name| name == "bot"));
    for name in &names {
        assert!(store.load(name).is_ok(), "{name}");
    }
    let bot = store.load("bot").expect("bot schema");
    assert_eq!(bot["type"], "object");
    assert_eq!(bot["required"][0], "response_mode");
    assert_eq!(bot["required"][1], "active_stance");
    assert_eq!(bot["required"][2], "answer_body");
}
