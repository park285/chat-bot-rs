use super::{billing, completed_search_calls, looks_like_tool_call_envelope, select_completion};
use crate::meter::Receipt;
use llm::openai::wire::{OutputItem, ResponseUsage};

fn items(json: &str) -> Vec<OutputItem> {
    serde_json::from_str(json).expect("items")
}

fn select(json: &str) -> (String, bool) {
    let items = items(json);
    let refs: Vec<&OutputItem> = items.iter().collect();
    let selection = select_completion(&refs);
    (selection.text, selection.provided)
}

#[test]
fn final_answer_phase_wins_over_commentary() {
    let (text, provided) = select(
        r#"[
        {"type":"message","status":"completed","phase":"commentary","content":[{"type":"output_text","text":"thinking"}]},
        {"type":"message","status":"completed","phase":"final_answer","content":[{"type":"output_text","text":" answer "}]}
    ]"#,
    );
    assert_eq!((text.as_str(), provided), ("answer", true));
}

#[test]
fn first_usable_final_keeps_its_message_and_skips_non_text_parts() {
    let output = items(
        r#"[
        {"type":"message","status":"completed","content":[{"type":"output_text","text":"commentary"}]},
        {"type":"message","status":"completed","phase":"final_answer","content":[{"type":"output_text","text":"{\"tool_call\":1}"}]},
        {"type":"message","status":"completed","phase":"final_answer","content":[{"type":"output_text","text":" 첫 "},{"type":"other","text":"skip"},{"type":"output_text","text":"답변 "}]},
        {"type":"message","status":"completed","phase":"final_answer","content":[{"type":"output_text","text":"다음 답변"}]}
        ]"#,
    );
    let refs: Vec<_> = output.iter().collect();
    let selection = select_completion(&refs);
    assert_eq!(selection.text, "첫 답변");
    assert!(std::ptr::eq(selection.message.unwrap(), refs[2]));
}

#[test]
fn last_completed_message_is_fallback() {
    let (text, _) = select(
        r#"[
        {"type":"message","status":"completed","content":[{"type":"output_text","text":"one"}]},
        {"type":"message","status":"completed","content":[{"type":"output_text","text":"two"}]}
    ]"#,
    );
    assert_eq!(text, "two");
}

#[test]
fn unsettled_messages_are_joined_and_envelopes_dropped() {
    let (text, provided) = select(
        r#"[
        {"type":"message","content":[{"type":"output_text","text":"a"},{"type":"output_text","text":"b"}]},
        {"type":"message","content":[{"type":"output_text","text":"{\"tool_calls\":[]}"}]},
        {"type":"message","status":"in_progress","content":[{"type":"output_text","text":"skip"}]}
    ]"#,
    );
    assert_eq!((text.as_str(), provided), ("ab", true));
    let (empty, provided) = select(
        r#"[{"type":"message","status":"completed","content":[{"type":"output_text","text":"  "}]}]"#,
    );
    assert_eq!((empty.as_str(), provided), ("", true));
    assert_eq!(select(r#"[{"type":"reasoning"}]"#), (String::new(), false));
}

#[test]
fn completion_trims_only_the_selected_message_or_joined_drafts() {
    let (selected, provided) = select(
        r#"[
        {"type":"message","status":"completed","content":[{"type":"output_text","text":" 첫 "},{"type":"output_text","text":"답변　"}]},
        {"type":"message","status":"completed","phase":"final_answer","content":[{"type":"output_text","text":" {\"tool_"},{"type":"output_text","text":"calls\":[]} "}]}
        ]"#,
    );
    assert_eq!((selected.as_str(), provided), ("첫 답변", true));
    let (joined, provided) = select(
        r#"[
        {"type":"message","content":[{"type":"output_text","text":" 첫 "}]},
        {"type":"message","content":[{"type":"output_text","text":" 답변　"}]}
        ]"#,
    );
    assert_eq!((joined.as_str(), provided), ("첫  답변", true));
}

#[test]
fn envelope_scan_stops_at_tool_key() {
    let payload = format!(r#"{{"tool_calls":[{}"#, "[".repeat(1 << 20));
    assert!(looks_like_tool_call_envelope(&payload));
}

#[test]
fn tool_call_envelopes_are_detected() {
    for (text, expected) in [
        (r#"{"tool_calls":[{"id":"1"}]}"#, true),
        (r#"{"tool_calls":[{"id":"#, true),
        (r#"{"function_call":{}}"#, true),
        (r#" {"a":1,"tool_call":{}} "#, true),
        (r#"{"name":"f","arguments":{}}"#, false),
        (r#"{"answer":1}"#, false),
        ("plain text", false),
        (r#"{"a":1,"a":2,"tool_calls":1}"#, false),
    ] {
        assert_eq!(looks_like_tool_call_envelope(text), expected, "{text}");
    }
}

#[test]
fn usage_coerces_numeric_fields() {
    let usage: ResponseUsage = serde_json::from_str(
        r#"{"input_tokens":"10","output_tokens":5,"total_tokens":15,"input_tokens_details":{"cached_tokens":2,"cache_write_tokens":1},"output_tokens_details":{"reasoning_tokens":3}}"#,
    )
    .expect("usage");
    let mut receipt = Receipt::default();
    receipt.capture_usage(Some(&usage));
    let tokens = receipt.usage;
    assert_eq!(
        (
            tokens.input,
            tokens.output,
            tokens.cached_input,
            tokens.cache_write,
            tokens.reasoning_output
        ),
        (10, 5, 2, 1, 3)
    );
    assert!(receipt.usage_reported);
    let partial: ResponseUsage =
        serde_json::from_str(r#"{"input_tokens":"x","output_tokens":5}"#).expect("usage");
    receipt.capture_usage(Some(&partial));
    assert!(!receipt.usage_reported);
}

#[test]
fn billing_counts_completed_searches() {
    let output = items(
        r#"[
        {"type":"web_search_call","status":"completed","action":{"type":"search"}},
        {"type":"web_search_call","status":"completed","action":{"type":"open_page"}},
        {"type":"message","status":"completed","content":[]}
    ]"#,
    );
    let refs: Vec<&OutputItem> = output.iter().collect();
    assert_eq!(completed_search_calls(&refs), 2);
    let (priced, unknown) = billing("priority", &refs);
    assert_eq!(priced.service_tier, "priority");
    assert_eq!(priced.billable_search_requests, Some(1));
    assert!(!unknown);
    let failed =
        items(r#"[{"type":"web_search_call","status":"failed"},{"type":"code_interpreter_call"}]"#);
    let refs: Vec<&OutputItem> = failed.iter().collect();
    let (unpriced, unknown) = billing("", &refs);
    assert_eq!(unpriced.billable_search_requests, None);
    assert!(unknown);
}
