use llm::sse::named::Event;
use serde::Deserialize;
use std::assert_matches;

use super::{Bounded, MAX_TEXT_BYTES, refusal_from_code};
use crate::error::Error;
use llm::openai::failure_code;
use llm::openai::stream::{EnvelopeView, Handler, Order, delta_text};
use serde_json::Value;

#[derive(Default)]
struct Recorder {
    handled: Vec<String>,
    failures: usize,
}

impl Handler for Recorder {
    type Packet = Envelope;
    type Error = Error;
    const EVENTS: &'static [&'static str] = &["response.output_text.delta", "response.completed"];

    fn view(packet: &Self::Packet) -> EnvelopeView<'_> {
        packet.view()
    }

    fn handle(&mut self, kind: &str, _: Self::Packet) -> Result<bool, Error> {
        self.handled.push(kind.to_owned());
        Ok(kind == "response.completed")
    }

    fn failure(&mut self, _: &[u8], _: Option<&str>) {
        self.failures += 1;
    }
}

fn event(kind: &str, data: &str) -> Event {
    Event {
        event_type: kind.as_bytes().to_vec(),
        data: data.as_bytes().to_vec(),
    }
}

fn run(events: &[(&str, &str)]) -> (Result<bool, Error>, Recorder) {
    let mut order = Order::default();
    let mut recorder = Recorder::default();
    for (kind, data) in events {
        if let Err(error) = order.dispatch(&event(kind, data), &mut recorder) {
            return (Err(error), recorder);
        }
    }
    (Ok(order.terminal()), recorder)
}

const COMPLETED: (&str, &str) = ("response.completed", r#"{"type":"response.completed"}"#);
const DELTA: (&str, &str) = (
    "response.output_text.delta",
    r#"{"type":"response.output_text.delta","delta":"a"}"#,
);
const DONE: (&str, &str) = ("", "[DONE]");

type Events<'a> = &'a [(&'a str, &'a str)];

fn outcome(events: Events<'_>) -> String {
    let (result, recorder) = run(events);
    let failures = recorder.failures;
    match result {
        Ok(terminal) => format!("ok {terminal}"),
        Err(Error::Malformed(kind)) => format!("malformed {kind:?}"),
        Err(Error::StreamFailed(text)) => format!("failed {text} after {failures}"),
        Err(error) => format!("other {error}"),
    }
}

fn check(cases: &[(Events<'_>, &str)]) {
    for (events, expected) in cases {
        assert_eq!(outcome(events), *expected, "{events:?}");
    }
}

#[test]
fn terminal_then_done_is_accepted() {
    let (result, recorder) = run(&[DELTA, COMPLETED, DONE]);
    assert_matches!(result, Ok(true));
    assert_eq!(
        recorder.handled,
        ["response.output_text.delta", "response.completed"]
    );
}

#[test]
fn done_order_rules() {
    check(&[
        (&[DONE], "malformed EventOrder"),
        (&[COMPLETED, DONE, DONE], "malformed EventOrder"),
        (&[COMPLETED, ("message", "[DONE]")], "malformed EventOrder"),
        (&[COMPLETED, DELTA], "malformed EventOrder"),
        (&[DELTA], "ok false"),
    ]);
}

#[test]
fn failure_events_report_sanitized_codes() {
    let long = format!(r#"{{"type":"error","code":"{}"}}"#, "c".repeat(65));
    check(&[
        (
            &[(
                "response.failed",
                r#"{"type":"response.failed","response":{"error":{"code":"server_error"}}}"#,
            )],
            "failed response.failed (server_error) after 1",
        ),
        (
            &[("error", r#"{"type":"error","code":"rate_limit_exceeded"}"#)],
            "failed error (rate_limit_exceeded) after 1",
        ),
        (
            &[(
                "response.incomplete",
                r#"{"type":"response.incomplete","response":{"incomplete_details":{"reason":"max_output_tokens"}}}"#,
            )],
            "failed response.incomplete (max_output_tokens) after 1",
        ),
        (
            &[(
                "response.error",
                r#"{"type":"response.error","error":{"code":"bad code!"}}"#,
            )],
            "failed response.error after 1",
        ),
        (
            &[("", r#"{"error":{"code":"x.y-z_1"}}"#)],
            "failed error (x.y-z_1) after 1",
        ),
        (&[("error", "not json")], "failed error after 1"),
        (&[("error", &long)], "failed error after 1"),
    ]);
}

#[test]
fn envelope_rules() {
    check(&[
        (&[("", r#"{"delta":"x"}"#)], "malformed Event"),
        (
            &[("response.created", r#"{"type":"response.completed"}"#)],
            "malformed Event",
        ),
        (&[("x", "{")], "malformed Event"),
        (
            &[(
                "response.created",
                r#"{"type":"response.created","type":"response.created"}"#,
            )],
            "malformed Event",
        ),
        (&[("response.other", "[1]")], "malformed Event"),
        (
            &[("response.other", r#"{"type":"response.other"}"#)],
            "ok false",
        ),
        (&[("", r#"{"type":"response.completed"}"#)], "ok true"),
    ]);
}

#[test]
fn refusal_codes_are_recognized() {
    assert_eq!(
        refusal_code(br#"{"error":{"code":"moderation_blocked"}}"#).as_deref(),
        Some("moderation_blocked")
    );
    assert_eq!(
        refusal_code(br#"{"response":{"error":{"code":"image_content_policy_violation"}}}"#)
            .as_deref(),
        Some("image_content_policy_violation")
    );
    assert_eq!(refusal_code(br#"{"code":"server_error"}"#), None);
}

#[test]
fn array_payloads_are_malformed() {
    check(&[
        (
            &[(
                "response.output_text.delta",
                r#"["response.output_text.delta","a"]"#,
            )],
            "malformed Event",
        ),
        (
            &[("", r#"["response.output_text.delta","a"]"#)],
            "malformed Event",
        ),
        (
            &[("response.completed", r#"["response.completed"]"#)],
            "malformed Event",
        ),
    ]);
}

#[test]
fn failure_codes_ignore_array_containers() {
    assert_eq!(
        refusal_code(br#"{"type":"error","error":["moderation_blocked"]}"#),
        None
    );
    assert_eq!(refusal_code(br#"["moderation_blocked"]"#), None);
    assert_eq!(
        refusal_code(br#"{"response":[{"code":"moderation_blocked"}]}"#),
        None
    );
    check(&[(
        &[(
            "error",
            r#"{"type":"error","error":["rate_limit_exceeded"]}"#,
        )],
        "failed error after 1",
    )]);
}

#[test]
fn bounded_text_rejects_overflow() {
    let mut text = Bounded::default();
    text.push(&"a".repeat(MAX_TEXT_BYTES)).expect("fits");
    assert_matches!(text.push("b"), Err(Error::OutputTooLarge));
    text.clear();
    text.push("b").expect("cleared");
    assert_eq!(text.as_str(), "b");
}

#[test]
fn delta_must_be_string() {
    let envelope = |data: &str| serde_json::from_str::<Envelope>(data).expect("envelope");
    assert_eq!(
        delta_text(&envelope(r#"{"type":"response.output_text.delta","delta":"x"}"#).view())
            .expect("delta"),
        "x"
    );
    assert_eq!(
        delta_text(&envelope(r#"{"type":"response.output_text.delta"}"#).view()).expect("absent"),
        ""
    );
    assert!(
        delta_text(&envelope(r#"{"type":"response.output_text.delta","delta":3}"#).view()).is_err()
    );
}

#[test]
fn failure_envelope_ignores_non_string_fields_without_losing_object_code() {
    assert_eq!(
        refusal_code(br#"{"type":"error","code":429,"error":{"code":"moderation_blocked"}}"#)
            .as_deref(),
        Some("moderation_blocked")
    );
    check(&[(
        &[(
            "",
            r#"{"type":"response.failed","response":{"model":123,"error":{"code":"server_error"}}}"#,
        )],
        "failed response.failed (server_error) after 1",
    )]);
}

#[derive(Default, Deserialize)]
pub struct Envelope {
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub delta: Option<Value>,
    #[serde(default)]
    pub error: Option<Value>,
}

impl Envelope {
    pub fn view(&self) -> EnvelopeView<'_> {
        EnvelopeView {
            kind: self.kind.as_deref(),
            delta: self.delta.as_ref(),
            error: self.error.as_ref(),
        }
    }
}

pub fn refusal_code(payload: &[u8]) -> Option<String> {
    refusal_from_code(failure_code(payload).as_deref())
}
