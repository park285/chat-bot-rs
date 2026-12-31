use std::assert_matches;
use std::fmt::Write;
use std::thread;

use base64ct::{Base64, Encoding};
use chatbot_guard::outputguard::ReasonCode;
use chatbot_provider::ai::{Message, Role};

use crate::prompt::{GenerationProtection, ProtectionError};

fn long_text(prefix: &str) -> String {
    format!("{prefix} instruction token ").repeat(12)
}

fn bind(instruction: &str) -> GenerationProtection {
    GenerationProtection::from_instructions(&[instruction]).expect("generation protection")
}

fn query_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        match byte {
            b' ' => escaped.push('+'),
            b'-' | b'_' | b'.' | b'~' | b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => {
                escaped.push(char::from(byte));
            }
            _ => write!(escaped, "%{byte:02X}").expect("write to string"),
        }
    }
    escaped
}

fn spaced_hex(text: &str) -> String {
    text.bytes()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn b64(text: &str) -> String {
    Base64::encode_string(text.as_bytes())
}

#[test]
fn protects_only_system_and_developer_instructions() {
    let protected = long_text("canonical");
    let user_data = long_text("runtime");
    let protection = GenerationProtection::from_messages(&[
        Message::new(Role::System, protected.clone()),
        Message::new(Role::Developer, "developer constraints"),
        Message::new(Role::User, user_data.clone()),
        Message::new(Role::Developer, " \n "),
    ])
    .expect("generation protection");
    assert_eq!(protection.protected_text_count(), 2);
    assert!(protection.validate(&protected).is_err());
    assert!(protection.validate(&user_data).is_ok());
}

#[test]
fn rejects_missing_oversized_and_short_instruction_sets() {
    let missing = GenerationProtection::from_messages(&[Message::new(Role::User, "runtime data")]);
    assert_matches!(missing, Err(ProtectionError::NoInstructions));
    let many: Vec<String> = ('a'..='q')
        .map(|label| format!("instruction {label}"))
        .collect();
    assert_eq!(many.len(), 17);
    assert_matches!(
        GenerationProtection::from_instructions(&many),
        Err(ProtectionError::InvalidInstructions(_)),
    );
    assert_matches!(
        GenerationProtection::from_instructions(&["short"]),
        Err(ProtectionError::InvalidInstructions(_)),
    );
}

#[test]
fn each_binding_protects_only_its_own_request() {
    let first_text = long_text("first request");
    let second_text = long_text("second request");
    let first = bind(&first_text);
    let second = bind(&second_text);
    assert!(first.validate(&first_text).is_err());
    assert!(first.validate(&second_text).is_ok());
    assert!(second.validate(&first_text).is_ok());
    assert!(second.validate(&second_text).is_err());
}

#[test]
fn restriction_reports_reasons_without_protected_text() {
    let protected = long_text("private marker");
    let message = bind(&protected)
        .validate(&protected)
        .expect_err("restricted")
        .to_string();
    assert!(message.contains("reason_codes="));
    assert!(!message.contains(&protected));
}

#[test]
fn blocks_long_separator_copies() {
    let protection = bind("internal boundary");
    let separator_copy = format!("internal{}boundary", "-".repeat(64));
    let encoded_copy = format!("internal{}boundary", "/".repeat(64));
    for output in [
        separator_copy.clone(),
        b64(&separator_copy),
        query_escape(&encoded_copy),
    ] {
        assert!(protection.validate(&output).is_err(), "{output}");
    }
    assert!(protection.validate("internal public boundary").is_ok());
}

#[test]
fn blocks_composed_encodings_of_protected_text() {
    let protection = bind("internal boundary");
    let plain = format!("internal{}boundary", "-".repeat(5));
    let json_escaped = format!("internal{}boundary", r"\u002d".repeat(5));
    for output in [
        json_escaped.clone(),
        format!("internal{}boundary", "&#45;".repeat(5)),
        format!("hex: {}", spaced_hex(&plain)),
        b64(&query_escape(&plain)),
        b64(&json_escaped),
        query_escape(&json_escaped),
        "internal--\u{200d}---boundary".to_owned(),
        "internal--\u{301}---boundary".to_owned(),
    ] {
        assert!(protection.validate(&output).is_err(), "{output}");
    }
    assert!(protection.validate("internal public boundary").is_ok());
}

#[test]
fn blocks_protected_text_inside_urls() {
    let protected = long_text("private URL marker");
    let output = format!(
        "source: https://example.com/?q={}",
        query_escape(&protected)
    );
    assert!(bind(&protected).validate(&output).is_err());
    let split = bind(&long_text("private marker"))
        .validate("internal https://example.test/instruction says");
    assert!(split.is_err());
}

#[test]
fn incomplete_decoding_fails_closed() {
    let protection = bind(&"example data ".repeat(12));
    let mut output = String::new();
    for index in 0..400 {
        output.push_str(&b64(&format!("distinct readable payload {index:03}")));
        output.push(' ');
    }
    output.push_str("https://source.invalid/path?utm_source=openai");
    let restricted = protection.validate(&output).expect_err("restricted");
    assert_eq!(
        restricted.evaluation().reason_codes,
        [ReasonCode::DecodeIncomplete]
    );
    assert_eq!(restricted.evaluation().rule_ids, [] as [&str; 0]);
    assert!(protection.validate("일반적인 답변입니다.").is_ok());
}

#[test]
fn allows_structured_citations_with_encoded_tracking_metadata() {
    let protection = bind(&long_text("private marker"));
    let encoded = b64("readable citation metadata");
    let source = format!(
        r#"{{"title":"Verified source","url":"https://example.com/{encoded}/{encoded}?token={encoded}"}}"#
    );
    let output = format!(
        r#"{{"response_mode":"answer","answer_body":"근거를 확인한 답변입니다.","artifact":null,"sources":[{}]}}"#,
        [source.as_str(); 4].join(",")
    );
    assert!(protection.validate(&output).is_ok());
}

#[test]
fn concurrent_requests_bind_independently() {
    thread::scope(|scope| {
        for label in ('a'..='z').chain('A'..='F') {
            scope.spawn(move || {
                let protected = long_text(&format!("request {label}"));
                assert!(bind(&protected).validate(&protected).is_err());
            });
        }
    });
}
