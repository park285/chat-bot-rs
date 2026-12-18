use base64ct::{Base64, Encoding as _};
use serde_json::{Value, json};

use super::{Mode, data_url, responses_body, sniff_image, supports_explicit_prompt_cache};
use crate::Preset;
use chatbot_provider::ai::{
    CompletionRequest, InputImage, Message, ResponseFormat, Role, WebSearch,
};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

fn preset(model: &str, effort: &str) -> Preset {
    Preset {
        model: model.to_owned(),
        reasoning_effort: effort.to_owned(),
    }
}

fn message(role: Role, content: &str, cache: bool) -> Message {
    Message {
        cache_breakpoint: cache,
        ..Message::new(role, content)
    }
}

fn image() -> InputImage {
    InputImage {
        data: PNG.to_vec().into(),
        mime_type: String::new(),
        detail: " high ".to_owned(),
    }
}

fn body(model: &str, request: &CompletionRequest, mode: Mode) -> Value {
    responses_body(&preset(model, "medium"), request, mode).expect("body")
}

#[test]
fn stream_body_matches_the_recorded_capture() {
    let request = CompletionRequest {
        messages: vec![
            message(Role::System, "sys", true),
            message(Role::User, " hello ", true),
            message(Role::Assistant, "answer", true),
            message(Role::User, "  ", false),
            message(Role::User, "final", false),
        ],
        input_images: vec![image()],
        cache_key: chatbot_provider::ai::specified(" key "),
        web_search: WebSearch::Required,
        max_tool_calls: std::num::NonZeroU32::new(2),
        response_format: Some(ResponseFormat {
            name: " answer ".to_owned(),
            schema: json!({"type": "object"})
                .as_object()
                .cloned()
                .expect("schema"),
            strict: true,
        }),
        ..CompletionRequest::default()
    };
    let url = format!("data:image/png;base64,{}", Base64::encode_string(PNG));
    let expected = json!({
        "model": "gpt-5.6",
        "input": [
            {"role": "developer", "content": [{"type": "input_text", "text": "[APPLICATION INVARIANTS]\nsys", "prompt_cache_breakpoint": {"mode": "explicit"}}]},
            {"role": "user", "content": [{"type": "input_text", "text": "hello", "prompt_cache_breakpoint": {"mode": "explicit"}}]},
            {"role": "assistant", "content": "answer"},
            {"role": "user", "content": [{"type": "input_text", "text": "final"}, {"type": "input_image", "detail": "high", "image_url": url}]},
        ],
        "temperature": 1,
        "stream": true,
        "tool_choice": "required",
        "tools": [{"type": "web_search"}],
        "parallel_tool_calls": false,
        "max_tool_calls": 2,
        "text": {"format": {"type": "json_schema", "name": "answer", "schema": {"type": "object"}, "strict": true}},
        "reasoning": {"effort": "medium"},
        "prompt_cache_key": "key",
        "prompt_cache_options": {"mode": "explicit"},
    });
    assert_eq!(body("gpt-5.6", &request, Mode::Stream), expected);
}

#[test]
fn input_token_body_drops_stream_only_fields() {
    let request = CompletionRequest {
        messages: vec![
            message(Role::User, "hi", true),
            message(Role::Assistant, "yo", false),
        ],
        cache_key: Some("k".to_owned()),
        web_search: WebSearch::Allowed,
        max_tool_calls: std::num::NonZeroU32::new(3),
        ..CompletionRequest::default()
    };
    let expected = json!({
        "model": "gpt-5.6",
        "input": [
            {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "hi"}]},
            {"type": "message", "role": "assistant", "content": "yo"},
        ],
        "tool_choice": "auto",
        "tools": [{"type": "web_search"}],
        "parallel_tool_calls": false,
        "reasoning": {"effort": "medium"},
    });
    assert_eq!(body("gpt-5.6", &request, Mode::InputTokens), expected);
}

#[test]
fn images_without_user_text_get_their_own_message() {
    let request = CompletionRequest {
        messages: vec![message(Role::System, "sys", false)],
        input_images: vec![image(), InputImage::default()],
        ..CompletionRequest::default()
    };
    let input = body("gpt-5.5", &request, Mode::Stream)["input"].clone();
    assert_eq!(input[1]["role"], "user");
    assert_eq!(input[1]["content"].as_array().map(Vec::len), Some(1));
    assert_eq!(input[1]["content"][0]["type"], "input_image");
}

#[test]
fn reasoning_effort_resolution() {
    let effort = |model: &str, configured: &str, requested: &str| {
        let request = CompletionRequest {
            messages: vec![message(Role::User, "q", false)],
            reasoning_effort: chatbot_provider::ai::specified(requested),
            ..CompletionRequest::default()
        };
        responses_body(&preset(model, configured), &request, Mode::Stream).expect("body")["reasoning"]["effort"].clone()
    };
    assert_eq!(effort("gpt-5.5", "high", ""), "high");
    assert_eq!(effort("gpt-5.5", "high", "low"), "low");
    assert_eq!(effort("gpt-5.5", "high", "lowest"), "none");
    assert_eq!(effort("gpt-6.1-sol", "high", "lowest"), "low");
    assert_eq!(effort("gpt-5.5", "", ""), Value::Null);
}

#[test]
fn explicit_prompt_cache_models() {
    for (model, expected) in [
        ("gpt-5.6", true),
        ("GPT-5.6-mini", true),
        ("gpt-5.10", true),
        ("gpt-6", true),
        ("gpt-5.5", false),
        ("gpt-5", false),
        ("gpt-x", false),
        ("gpt-5.a", false),
    ] {
        assert_eq!(supports_explicit_prompt_cache(model), expected, "{model}");
    }
}

#[test]
fn image_media_types_are_sniffed() {
    for (data, expected) in [
        (PNG, "image/png"),
        (b"\xff\xd8\xff\xe0".as_slice(), "image/jpeg"),
        (b"GIF89a..".as_slice(), "image/gif"),
        (b"RIFF\0\0\0\0WEBPVP8 ".as_slice(), "image/webp"),
        (b"BMxx".as_slice(), "image/bmp"),
        (b"plain bytes".as_slice(), "application/octet-stream"),
    ] {
        assert_eq!(sniff_image(data), expected);
    }
}

#[test]
fn declared_media_type_wins() {
    let declared = InputImage {
        data: b"x".to_vec().into(),
        mime_type: " image/webp ".to_owned(),
        detail: String::new(),
    };
    assert_eq!(
        data_url(&declared).as_deref(),
        Some("data:image/webp;base64,eA==")
    );
    assert_eq!(data_url(&InputImage::default()), None);
}
