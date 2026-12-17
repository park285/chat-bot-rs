use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use envutil::Env;

use super::Reader;

fn env(vars: &[(&str, &str)]) -> Env {
    Env::from_pairs(vars.iter().map(|(key, value)| (*key, *value)))
}

fn failures(reader: Reader<'_>) -> Vec<String> {
    reader.finish().expect_err("reader recorded no failure")
}

#[test]
fn list_splits_trims_and_deduplicates_in_order() {
    let env = env(&[("IDS", " b, a\tb\n c ,,a ")]);
    let mut reader = Reader::new(&env);
    assert_eq!(reader.list("IDS"), ["b", "a", "c"]);
    assert_eq!(reader.list("MISSING"), Vec::<String>::new());
    assert_eq!(reader.finish(), Ok(Vec::new()));
}

#[test]
fn list_reads_secret_file_with_inline_parity() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("ids");
    fs::write(&path, "x y,x\nz").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let file_env = env(&[("IDS_FILE", path.to_str().unwrap())]);
    let inline_env = env(&[("IDS", "x y,x\nz")]);
    assert_eq!(
        Reader::new(&file_env).list("IDS"),
        Reader::new(&inline_env).list("IDS")
    );
}

#[test]
fn map_follows_envutil_positions_and_redacts_entries() {
    for (raw, failure) in [
        ("a:1, ,secret-entry", "load M: invalid entry #3"),
        ("a:1,a=2", "load M: duplicate key at entry #2"),
        (":value", "load M: invalid entry #1"),
        ("key:", "load M: invalid entry #1"),
        ("key :", "load M: invalid entry #1"),
    ] {
        let env = env(&[("M", raw)]);
        let mut reader = Reader::new(&env);
        assert!(reader.map("M").is_empty());
        assert_eq!(failures(reader), [failure], "{raw}");
    }
    let env = env(&[("M", "a:1\nb=x:y")]);
    let parsed = Reader::new(&env).map("M");
    assert_eq!(parsed.get("a").map(String::as_str), Some("1"));
    assert_eq!(parsed.get("b").map(String::as_str), Some("x:y"));
}

#[test]
fn ordered_map_reports_positions_without_entry_content() {
    for (raw, cause) in [
        ("a:1,secret-entry", "entry #2: missing ':' or '=' separator"),
        ("a:1, :value", "entry #2: empty key"),
        ("a:1,b= ", "entry #2: empty value"),
        ("a:1,b:2,a=3", "entry #3: duplicate key of entry #1"),
    ] {
        let env = env(&[("M", raw)]);
        let mut reader = Reader::new(&env);
        assert_eq!(reader.ordered_map("M"), Vec::<(String, String)>::new());
        let failures = failures(reader);
        assert_eq!(failures, [format!("load M: parse M: {cause}")], "{raw}");
        assert!(!failures[0].contains("secret-entry"));
    }
    let env = env(&[("M", " b:2 , a=1 ")]);
    assert_eq!(
        Reader::new(&env).ordered_map("M"),
        [
            ("b".to_owned(), "2".to_owned()),
            ("a".to_owned(), "1".to_owned())
        ]
    );
}

#[test]
fn file_only_secret_rejects_inline_values() {
    let env = env(&[("TOKEN", "inline-secret-value")]);
    let mut reader = Reader::new(&env);
    assert!(reader.file_only_secret("TOKEN").is_empty());
    let failures = failures(reader);
    assert_eq!(
        failures,
        ["load TOKEN: TOKEN must be provided through TOKEN_FILE; inline values are not accepted"]
    );
    let empty = Env::default();
    let mut reader = Reader::new(&empty);
    assert!(reader.file_only_secret("TOKEN").is_empty());
    assert_eq!(reader.finish(), Ok(Vec::new()));
}

#[test]
fn file_only_secret_loads_secure_file_and_rejects_open_permissions() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("token");
    fs::write(&path, " file-secret \n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let env = env(&[("TOKEN_FILE", path.to_str().unwrap())]);
    assert_eq!(
        Reader::new(&env).file_only_secret("TOKEN").expose(),
        "file-secret"
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    let mut reader = Reader::new(&env);
    assert!(reader.file_only_secret("TOKEN").is_empty());
    let failures = failures(reader);
    assert!(
        failures[0].starts_with("load TOKEN: resolve TOKEN_FILE: "),
        "{failures:?}"
    );
    assert!(!failures[0].contains("file-secret"));
}

#[test]
fn durations_reject_invalid_syntax_without_echo() {
    let env = env(&[("D", "30sec"), ("N", "-1s")]);
    let mut reader = Reader::new(&env);
    assert_eq!(reader.duration("D", Duration::from_secs(1)), Duration::ZERO);
    assert_eq!(reader.duration("N", Duration::from_secs(1)), Duration::ZERO);
    assert_eq!(
        reader.signed_duration("N", Duration::ZERO),
        Some(-1_000_000_000)
    );
    assert_eq!(
        reader.duration("UNSET", Duration::from_secs(7)),
        Duration::from_secs(7)
    );
    assert_eq!(
        failures(reader),
        ["load D: invalid duration", "load N: must not be negative"]
    );
    assert_eq!(Reader::new(&env).signed_duration("D", Duration::ZERO), None);
}

#[test]
fn seconds_require_positive_bounded_integers() {
    let default = Duration::from_secs(10);
    for (raw, failure) in [
        ("0", "load S: must be > 0 seconds, got 0"),
        ("-3", "load S: must be > 0 seconds, got -3"),
        (
            "9223372037",
            "load S: must be <= 9223372036 seconds, got 9223372037",
        ),
        ("1.5", "load S: parse seconds: envutil: invalid i64 env S"),
    ] {
        let env = env(&[("S", raw)]);
        let mut reader = Reader::new(&env);
        assert_eq!(reader.seconds("S", default), default);
        assert_eq!(failures(reader), [failure], "{raw}");
    }
    let env = env(&[("S", " 11 ")]);
    assert_eq!(
        Reader::new(&env).seconds("S", default),
        Duration::from_secs(11)
    );
    assert_eq!(Reader::new(&Env::default()).seconds("S", default), default);
}

#[test]
fn uint32_rejects_out_of_range_values() {
    for raw in ["-1", "4294967296"] {
        let env = env(&[("U", raw)]);
        let mut reader = Reader::new(&env);
        reader.uint32("U", 5);
        assert_eq!(
            failures(reader),
            ["load U: must be between 0 and 4294967295"]
        );
    }
    let env = env(&[("U", "4294967295")]);
    assert_eq!(Reader::new(&env).uint32("U", 5), u32::MAX);
}

#[test]
fn negative_counts_and_durations_fail_instead_of_clamping() {
    let env = env(&[("C", "-5"), ("T", "-1s")]);
    let mut reader = Reader::new(&env);
    assert_eq!(reader.count("C", 7), 0);
    assert_eq!(reader.duration("T", Duration::from_secs(1)), Duration::ZERO);
    assert_eq!(
        failures(reader),
        [
            "load C: must not be negative, got -5",
            "load T: must not be negative"
        ]
    );
}
