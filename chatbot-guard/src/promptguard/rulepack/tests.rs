use super::super::DEFAULT_RULEPACKS;
use super::compile::compile_rules;
use super::load::{RawRule, decode_dir, decode_file};
use super::{RulepackSource, load_rulepacks};

#[test]
fn embedded_rulepacks_load() {
    let compiled = load_rulepacks(&RulepackSource::Embedded(&DEFAULT_RULEPACKS), None)
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(compiled.rules.len(), 33);
}

#[test]
fn rulepack_files_are_found_recursively_in_byte_order() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rules = "version: 3\nkind: rules\nrules: []\n";
    std::fs::create_dir(dir.path().join("sub")).expect("subdir");
    for name in ["b.yaml", "a.yml", "c.txt", "sub/A.YML"] {
        std::fs::write(dir.path().join(name), rules).expect("write");
    }
    let files = decode_dir(dir.path()).unwrap_or_else(|error| panic!("{error}"));
    let names: Vec<String> = files
        .iter()
        .map(|file| file.path.rsplit('/').next().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(names, ["a.yml", "b.yaml", "A.YML"]);
}

#[test]
fn unknown_rule_types_are_rejected() {
    let rule = RawRule {
        id: "x".to_owned(),
        rule_type: "unknown".to_owned(),
        weight: 1.0,
        ..RawRule::default()
    };
    let error = compile_rules(&[rule]).expect_err("unknown type must fail");
    assert!(error.contains(r#"unknown rule type "unknown""#), "{error}");
}

#[test]
fn double_escaped_patterns_are_rejected() {
    let source = r"version: 3
kind: rules
rules:
  - id: bad
    type: regex
    action: block
    pattern: '(시스템).{0,12}(따르지\\s*마)'
    weight: 1.0
";
    assert!(decode_file("test.yml", source).is_err());
}

#[test]
fn generic_blocked_phrases_are_rejected() {
    let source = "version: 3
kind: rules
rules:
  - id: bad
    type: phrases
    action: block
    phrases:
      - roleplay
    weight: 1.0
";
    assert!(decode_file("test.yml", source).is_err());
}
