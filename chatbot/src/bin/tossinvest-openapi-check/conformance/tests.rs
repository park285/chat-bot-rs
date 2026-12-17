use std::path::PathBuf;

use chatbot_market::integrations::tossinvest::pinned_routes;
use chatbot_platform::digest::sha256_hex;
use serde_json::{Map, Value, json};

use super::{MAX_SPEC_BYTES, Provenance, REVIEWED_PROVENANCE, check_spec, decode_provenance};

fn reviewed() -> Map<String, Value> {
    serde_json::from_str(REVIEWED_PROVENANCE).expect("reviewed provenance")
}

#[test]
fn reviewed_provenance_decodes() {
    let provenance =
        decode_provenance(REVIEWED_PROVENANCE.as_bytes()).expect("reviewed provenance");
    assert_eq!(provenance.openapi_version, "3.1.0");
    assert_eq!(provenance.full_spec_bytes, 417_769);
}

type Mutation = fn(&mut Map<String, Value>);

#[test]
fn provenance_rejects_malformed_metadata() {
    let mutations: [(&str, Mutation); 7] = [
        ("unknown", |manifest| {
            manifest.insert("unknown".to_owned(), json!(true));
        }),
        ("typo", |manifest| {
            let source = manifest.remove("sourceURL").expect("sourceURL");
            manifest.insert("sourceUrl".to_owned(), source);
        }),
        ("source", |manifest| {
            manifest.insert(
                "sourceURL".to_owned(),
                json!("http://example.invalid/openapi.json"),
            );
        }),
        ("timestamp", |manifest| {
            manifest.insert("retrievedAt".to_owned(), json!("not-rfc3339"));
        }),
        ("uppercase full hash", |manifest| {
            let upper = manifest["fullSpecSHA256"]
                .as_str()
                .expect("hash")
                .to_uppercase();
            manifest.insert("fullSpecSHA256".to_owned(), json!(upper));
        }),
        ("zero size", |manifest| {
            manifest.insert("fullSpecBytes".to_owned(), json!(0));
        }),
        ("oversize", |manifest| {
            manifest.insert("fullSpecBytes".to_owned(), json!(MAX_SPEC_BYTES + 1));
        }),
    ];
    for (name, mutate) in mutations {
        let mut manifest = reviewed();
        mutate(&mut manifest);
        let raw = serde_json::to_vec(&manifest).expect("encode mutation");
        assert!(decode_provenance(&raw).is_err(), "{name} was accepted");
    }
}

#[test]
fn provenance_rejects_duplicate_member() {
    let duplicate = REVIEWED_PROVENANCE.replacen(
        "\"schemaVersion\": 1,",
        "\"schemaVersion\": 1, \"schemaVersion\": 1,",
        1,
    );
    assert_ne!(duplicate, REVIEWED_PROVENANCE);
    assert!(decode_provenance(duplicate.as_bytes()).is_err());
}

fn synthetic(provenance: &Provenance) -> Map<String, Value> {
    let mut paths = Map::new();
    for (method, path) in pinned_routes() {
        let item = paths.entry(path).or_insert_with(|| json!({}));
        item[method.as_str().to_ascii_lowercase()] = json!({"responses": {}});
    }
    let mut spec = Map::new();
    spec.insert("openapi".to_owned(), json!(provenance.openapi_version));
    spec.insert(
        "info".to_owned(),
        json!({"version": provenance.api_version}),
    );
    spec.insert("paths".to_owned(), Value::Object(paths));
    spec
}

struct Drift {
    spec: Option<Vec<u8>>,
    bad_digest: bool,
}

fn run(drift: Drift) -> Result<(), String> {
    let mut provenance =
        decode_provenance(REVIEWED_PROVENANCE.as_bytes()).expect("reviewed provenance");
    let bytes = drift
        .spec
        .unwrap_or_else(|| serde_json::to_vec(&synthetic(&provenance)).expect("encode spec"));
    provenance.full_spec_bytes = i64::try_from(bytes.len()).expect("spec length");
    provenance.full_spec_sha256 = if drift.bad_digest {
        "0".repeat(64)
    } else {
        sha256_hex(&bytes)
    };
    let dir = tempfile::tempdir().expect("temp dir");
    let path: PathBuf = dir.path().join("openapi.json");
    std::fs::write(&path, &bytes).expect("write spec");
    check_spec(&path, &provenance)
}

fn mutated(mutate: impl FnOnce(&mut Map<String, Value>)) -> Drift {
    let provenance =
        decode_provenance(REVIEWED_PROVENANCE.as_bytes()).expect("reviewed provenance");
    let mut spec = synthetic(&provenance);
    mutate(&mut spec);
    Drift {
        spec: Some(serde_json::to_vec(&spec).expect("encode spec")),
        bad_digest: false,
    }
}

#[test]
fn spec_matching_provenance_passes() {
    assert_eq!(
        run(Drift {
            spec: None,
            bad_digest: false
        }),
        Ok(())
    );
}

#[test]
fn spec_rejects_drift() {
    let prices = pinned_routes()
        .find(|(_, path)| *path == "/api/v1/prices")
        .expect("pinned prices route");
    let cases = [
        (
            Drift {
                spec: Some(b"{".to_vec()),
                bad_digest: false,
            },
            "decode Toss OpenAPI spec".to_owned(),
        ),
        (
            Drift {
                spec: None,
                bad_digest: true,
            },
            "SHA-256".to_owned(),
        ),
        (
            mutated(|spec| {
                spec.insert("openapi".to_owned(), json!("3.0.0"));
            }),
            "OpenAPI version".to_owned(),
        ),
        (
            mutated(|spec| {
                spec.insert("info".to_owned(), json!({"version": "1.2.13"}));
            }),
            "API version".to_owned(),
        ),
        (
            mutated(|spec| {
                spec["paths"]
                    .as_object_mut()
                    .expect("paths")
                    .remove("/api/v1/prices");
            }),
            format!("operation is missing: {} {}", prices.0, prices.1),
        ),
        (
            mutated(|spec| {
                spec["paths"]["/api/v1/prices"] = json!({"post": {}});
            }),
            format!("method is missing: {} {}", prices.0, prices.1),
        ),
    ];
    for (drift, want) in cases {
        let error = run(drift).expect_err("drift accepted");
        assert!(error.contains(&want), "{error} does not contain {want}");
    }
}

#[test]
fn oversized_spec_is_rejected_before_reading_everything() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("openapi.json");
    let file = std::fs::File::create(&path).expect("create spec");
    file.set_len(MAX_SPEC_BYTES * 4).expect("sparse spec");
    let provenance =
        decode_provenance(REVIEWED_PROVENANCE.as_bytes()).expect("reviewed provenance");
    let error = check_spec(&path, &provenance).expect_err("oversized spec accepted");
    assert_eq!(
        error,
        format!("read Toss OpenAPI spec: file exceeds {MAX_SPEC_BYTES} bytes")
    );
}

#[test]
fn symlinked_spec_is_rejected() {
    let dir = tempfile::tempdir().expect("temp dir");
    let target = dir.path().join("real.json");
    std::fs::write(&target, b"{}").expect("write target");
    let link = dir.path().join("openapi.json");
    std::os::unix::fs::symlink(&target, &link).expect("symlink");
    let provenance =
        decode_provenance(REVIEWED_PROVENANCE.as_bytes()).expect("reviewed provenance");
    let error = check_spec(&link, &provenance).expect_err("symlink accepted");
    assert_eq!(
        error,
        "read Toss OpenAPI spec: open file: not a regular file"
    );
}
