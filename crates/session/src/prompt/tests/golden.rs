use std::fs;

use chatbot_provider::ai::Role;

use crate::prompt::{
    ContextTitle, SchemaStore, Template, sanitize_context, untrusted_context_message,
};

#[test]
fn templates_enforce_identifier_rules_doubled_braces_unused_values_and_size_caps() {
    let static_tpl = Template::parse("}}{{").expect("parse doubled braces");
    assert_eq!(static_tpl.render_static().expect("render static"), "}{");

    let parsed = Template::parse("hello {name}!").expect("parse");
    assert_eq!(parsed.variables(), vec!["name"]);
    assert_eq!(
        parsed.render(&[("name", "world")]).expect("render"),
        "hello world!"
    );
    assert!(parsed.render(&[("name", "world"), ("extra", "1")]).is_err());
    assert!(Template::parse("{한글}").is_err());

    let huge = "a".repeat((4 << 20) + 1);
    assert!(parsed.render(&[("name", &huge)]).is_err());
}

#[test]
fn context_sanitization_and_untrusted_wrapping_hold() {
    assert_eq!(sanitize_context("a\u{0001}b\u{0007}c", 100), "abc");
    let many_newlines = "\n".repeat(100_000);
    assert!(sanitize_context(&many_newlines, 32).len() <= 32);

    let title = ContextTitle::new("SUMMARY");
    let message = untrusted_context_message(title, "user content").expect("untrusted");
    assert_eq!(message.role, Role::User);
    assert!(message.content.contains("SUMMARY"));
    assert!(message.content.contains("user content"));
    assert!(untrusted_context_message(title, "   ").is_none());
}

#[test]
fn schema_store_rejects_deep_nesting_and_oversized_files() {
    let dir = tempfile::tempdir().expect("tempdir");
    let deep = format!("{{\"a\":{}}}", "[".repeat(140) + &"]".repeat(140));
    fs::write(dir.path().join("deep.json"), deep).expect("write deep");
    let store = SchemaStore::from_dir(dir.path()).expect("open deep dir");
    assert!(store.load("deep").is_err());

    let big_dir = tempfile::tempdir().expect("tempdir");
    let big = format!("{{\"a\":\"{}\"}}", "x".repeat((1 << 20) + 16));
    fs::write(big_dir.path().join("big.json"), big).expect("write big");
    let big_store = SchemaStore::from_dir(big_dir.path()).expect("open big dir");
    assert!(big_store.load("big").is_err());
}
