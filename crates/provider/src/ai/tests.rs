use chatbot_platform::errorchain::Chain;

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::time::Duration;

use super::llm::{SequenceError, SequenceViolation};
use super::{
    ContextWindow, ContextWindowResolver, ContextWindowSource, ConversationError, Failure,
    InlineImageError, InputImage, Message, Role, StatusError, TokenUsage, TransportError,
    VideoClip, is_claude_family, is_gpt56_family, model_uses_reasoning_budget, provider_failure,
    provider_status, provider_transport, system_conversation,
};

#[derive(Debug)]
struct Wrapped(Box<dyn Error + 'static>);

impl fmt::Display for Wrapped {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "wrapped: {}", self.0)
    }
}

impl Error for Wrapped {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.0.as_ref())
    }
}

const fn window(tokens: u64, source: ContextWindowSource) -> ContextWindow {
    ContextWindow { tokens, source }
}

#[test]
fn known_model_families_resolve_their_windows() {
    let cases = [
        ("gemini-3.8-flash", 272_000),
        ("gemini-3.1-pro-preview", 272_000),
        (" GEMINI-3.8-FLASH ", 272_000),
        ("gemini-claude-opus-4-1", 200_000),
        ("gemini-claude-sonnet-4-5", 200_000),
        ("claude-opus-5-5", 300_000),
        (" CLAUDE-HAIKU-5-5 ", 300_000),
        ("gpt-5.3-codex-spark", 272_000),
        (" GPT-5.3-CODEX-SPARK ", 272_000),
        ("gpt-5.4-mini", 272_000),
        ("gpt-5.1-codex", 272_000),
        ("gpt-5.6-sol", 257_000),
        ("gpt-5.6-future-variant", 257_000),
        ("gemini-4-argon", 272_000),
    ];
    let resolver = ContextWindowResolver::default();
    for (model, tokens) in cases {
        let want = window(tokens, ContextWindowSource::Known);
        assert_eq!(resolver.lookup(model), want, "{model:?}");
    }
}

#[test]
fn overrides_beat_known_windows_after_normalization() {
    let overrides = BTreeMap::from([
        ("gpt-5.3-codex-spark".to_owned(), 123_456),
        ("custom-model".to_owned(), 654_321),
    ]);
    let resolver = ContextWindowResolver::new(&overrides, None);
    for (model, tokens) in [
        ("gpt-5.3-codex-spark", 123_456),
        (" CUSTOM-MODEL ", 654_321),
    ] {
        let want = window(tokens, ContextWindowSource::Override);
        assert_eq!(resolver.lookup(model), want, "{model:?}");
    }
}

#[test]
fn unknown_models_use_the_fallback_window() {
    let resolver = ContextWindowResolver::default();
    for model in ["unknown-model", "", "   "] {
        let want = window(0, ContextWindowSource::Fallback);
        assert_eq!(resolver.lookup(model), want, "{model:?}");
    }
    let resolver = ContextWindowResolver::new(&BTreeMap::new(), Some(54_321));
    for model in ["unknown-model", ""] {
        let want = window(54_321, ContextWindowSource::Fallback);
        assert_eq!(resolver.lookup(model), want, "{model:?}");
    }
    assert_eq!(ContextWindowSource::Fallback.into_str(), "fallback");
}

#[test]
fn input_token_limits_reserve_gemini_output() {
    let resolver = ContextWindowResolver::default();
    assert_eq!(resolver.input_token_limit("gemini-4-argon"), 1_048_576);
    assert_eq!(resolver.input_token_limit("gemini-4-carbon"), 983_040);
    assert_eq!(resolver.input_token_limit("gemini-4-neon"), 983_040);
    assert_eq!(resolver.input_token_limit("gpt-5.5"), 272_000);
}

#[test]
fn model_families_ignore_case_and_surrounding_space() {
    let families = [
        " GPT-5.6-sol ",
        "gpt-5.5",
        "Claude-opus-5",
        "gemini-claude-opus-4",
    ]
    .map(|model| (is_gpt56_family(model), is_claude_family(model)));
    assert_eq!(
        families,
        [(true, false), (false, false), (false, true), (false, false)]
    );
}

#[test]
fn reasoning_budget_follows_family_and_name_hints() {
    let models = [
        "gpt-5.6",
        "claude-sonnet",
        "o4-Thinking",
        "deep-reasoning",
        "gpt-5.3-codex",
        "",
        "  ",
        "gpt-5.5",
        "gemini-3.1-pro",
    ];
    let budgets = models.map(model_uses_reasoning_budget);
    assert_eq!(
        budgets,
        [true, true, true, true, true, false, false, false, false]
    );
}

#[test]
fn system_conversation_splits_layers_and_trims_turns() {
    let conversation = system_conversation(&[
        Message::new(Role::System, "invariant").cached(),
        Message::new(Role::Developer, "developer"),
        Message::new(Role::User, " \t\u{3000} first \u{85}  ").cached(),
        Message::new(Role::Assistant, "\u{b}prior\r\n"),
        Message::new(Role::Assistant, "  \u{a0} "),
        Message::new(Role::User, "question"),
    ])
    .unwrap();
    assert_eq!(
        conversation.system,
        [
            Message::new(Role::System, "[APPLICATION INVARIANTS]\ninvariant").cached(),
            Message::new(Role::System, "[DEVELOPER INSTRUCTIONS]\ndeveloper"),
        ]
    );
    let want = vec![
        Message::new(Role::User, "first").cached(),
        Message::new(Role::Assistant, "prior"),
        Message::new(Role::User, "question"),
    ];
    assert_eq!(conversation.turns, want);
}

#[test]
fn system_conversation_keeps_unicode_and_inner_spaces_at_padding_boundaries() {
    for count in [
        15, 16, 17, 31, 32, 33, 63, 64, 65, 255, 256, 257, 511, 512, 513,
    ] {
        let padding = " \t".repeat(count);
        let messages = [
            Message::new(Role::Assistant, &padding),
            Message::new(
                Role::User,
                format!("{padding}\u{3000}가  나\u{85}{padding}"),
            )
            .cached(),
            Message::new(Role::Assistant, format!("{padding}\u{b}")),
        ];
        let conversation = system_conversation(&messages).unwrap();
        assert_eq!(
            conversation.turns,
            [Message::new(Role::User, "가  나").cached()]
        );
    }
}

#[test]
fn differing_padding_blocks_preserve_the_first_non_whitespace_character() {
    let tabs = "\t".repeat(1024);
    let mixed = " \r\n\u{c}".repeat(256);
    let message = Message::new(
        Role::User,
        format!("{tabs}{mixed}\u{85}가\u{1f} 나\u{b}{tabs}{mixed}"),
    );
    assert_eq!(
        system_conversation(&[message]).unwrap().turns,
        [Message::new(Role::User, "가\u{1f} 나")]
    );
}

#[test]
fn system_conversation_without_instructions_has_no_system() {
    let conversation = system_conversation(&[Message::new(Role::User, "question")]).unwrap();
    assert_eq!(conversation.system, []);
    assert_eq!(conversation.turns.len(), 1);
}

#[test]
fn system_conversation_rejects_invalid_shapes() {
    let user = Message::new(Role::User, "question");
    let cases = [
        (
            vec![Message::new(Role::System, "rules")],
            "conversation has no user or assistant message",
        ),
        (
            vec![Message::new(Role::User, "  ")],
            "conversation has no user or assistant message",
        ),
        (
            vec![user.clone(), Message::new(Role::Assistant, "prefill")],
            "conversation must end with a user message",
        ),
        (
            vec![user.clone(), Message::new(Role::System, "late"), user],
            "adapt shared instruction messages: llm: invalid instruction sequence: invariant at index 1 follows history",
        ),
    ];
    for (messages, want) in cases {
        let error = system_conversation(&messages).unwrap_err();
        assert_eq!(Chain(&error).to_string(), want);
    }
}

#[test]
fn late_instruction_reports_its_sequence_violation() {
    let error = system_conversation(&[
        Message::new(Role::User, "question"),
        Message::new(Role::Developer, "late"),
    ])
    .unwrap_err();
    let want = SequenceError {
        index: 1,
        violation: SequenceViolation::DeveloperAfterHistory,
    };
    assert_eq!(error, ConversationError::Instructions(want));
}

#[test]
fn inline_image_mime_type_is_trimmed_and_validated() {
    let image = |data: &[u8], mime: &str| InputImage {
        data: data.to_vec().into(),
        mime_type: mime.to_owned(),
    };
    assert_eq!(
        image(b"bytes", " Image/PNG ").inline_mime_type(),
        Ok("Image/PNG")
    );
    assert_eq!(
        image(b"", "image/png").inline_mime_type(),
        Err(InlineImageError::MissingData)
    );
    for mime in ["application/pdf", "", "text/plain"] {
        let input = image(b"bytes", mime);
        assert_eq!(
            input.inline_mime_type(),
            Err(InlineImageError::InvalidMimeType),
            "{mime:?}"
        );
    }
    assert_eq!(
        InlineImageError::MissingData.to_string(),
        "image input requires inline data"
    );
}

#[test]
fn provider_status_is_found_through_wrapping() {
    let wrapped = Wrapped(Box::new(StatusError::new(
        "image generation streaming",
        400,
    )));
    assert_eq!(
        provider_status(&wrapped).map(|error| error.status),
        Some(400)
    );
    assert!(
        wrapped
            .to_string()
            .ends_with("image generation streaming status 400")
    );
    assert!(provider_transport(&wrapped).is_none());
}

#[test]
fn status_error_keeps_only_token_metadata() {
    let safe = StatusError {
        operation: "input token".to_owned(),
        status: 400,
        code: Some("unknown_parameter".to_owned()),
        error_type: Some("invalid_request_error".to_owned()),
        param: Some("input[0].content".to_owned()),
        request_id: Some("req_011CS".to_owned()),
        retry_after: None,
        failure: None,
    };
    assert_eq!(
        safe.to_string(),
        "input token status 400 type=invalid_request_error code=unknown_parameter param=input[0].content request_id=req_011CS"
    );
    let wrapped = Wrapped(Box::new(safe));
    let code = provider_status(&wrapped).and_then(StatusError::provider_code);
    assert_eq!(code, Some("unknown_parameter"));
    let leaky = StatusError {
        operation: "claude".to_owned(),
        status: 429,
        code: Some("unknown parameter".to_owned()),
        error_type: Some("echo user prompt secret".to_owned()),
        param: Some("제1원리".to_owned()),
        request_id: Some("a".repeat(65)),
        retry_after: None,
        failure: None,
    };
    assert_eq!(leaky.to_string(), "claude status 429");
    assert_eq!(leaky.provider_code(), None);
}

#[test]
fn status_errors_carry_the_failure_they_signal() {
    let rejected = StatusError {
        failure: Some(Failure::AgenticVideoUnsupported),
        ..StatusError::new("vertex ai", 400)
    };
    let wrapped = Wrapped(Box::new(rejected));
    assert_eq!(
        provider_status(&wrapped).map(|status| status.status),
        Some(400)
    );
    assert_eq!(
        provider_failure(&wrapped),
        Some(Failure::AgenticVideoUnsupported)
    );
    let plain = Wrapped(Box::new(StatusError::new("vertex ai", 500)));
    assert_eq!(provider_failure(&plain), None);
}

#[test]
fn transport_error_keeps_only_operation_and_timeout() {
    let wrapped = Wrapped(Box::new(TransportError::new("vertex ai", true)));
    let transport = provider_transport(&wrapped).unwrap();
    assert!(transport.is_timeout());
    assert_eq!(transport.to_string(), "vertex ai transport failed");
    assert!(transport.source().is_none());
}

#[test]
fn failures_keep_provider_sentinel_text() {
    assert_eq!(
        Failure::MalformedProviderEnvelope.to_string(),
        "provider response envelope is malformed"
    );
    assert_eq!(
        Failure::AgenticVideoUnsupported.to_string(),
        "provider model does not support agentic video processing"
    );
}

#[test]
fn video_clip_requires_an_end() {
    assert_eq!(VideoClip::new(Duration::from_secs(1), Duration::ZERO), None);
    let clip = VideoClip::new(Duration::from_secs(1), Duration::from_secs(5)).unwrap();
    assert_eq!(
        (clip.start(), clip.end()),
        (Duration::from_secs(1), Duration::from_secs(5))
    );
}

#[test]
fn token_usage_sums_saturate_instead_of_wrapping() {
    let mut total = TokenUsage {
        input: i64::MAX,
        output: 1,
        ..TokenUsage::default()
    };
    total += TokenUsage {
        input: 1,
        output: 2,
        cached_input: 3,
        ..TokenUsage::default()
    };
    let want = TokenUsage {
        input: i64::MAX,
        output: 3,
        cached_input: 3,
        ..TokenUsage::default()
    };
    assert_eq!(total, want);
}

#[tokio::test]
async fn provider_client_returns_redirects_without_following_them() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let target = TcpListener::bind("127.0.0.1:0").await.expect("bind target");
    let origin = TcpListener::bind("127.0.0.1:0").await.expect("bind origin");
    let location = format!(
        "http://{}/leak",
        target.local_addr().expect("target address")
    );
    let origin_url = format!("http://{}/v1", origin.local_addr().expect("origin address"));
    let redirecting = tokio::spawn(async move {
        let (mut stream, _) = origin.accept().await.expect("accept origin");
        let mut head = [0; 4096];
        let read = stream.read(&mut head).await.expect("read request");
        assert!(read > 0);
        let reply = format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream
            .write_all(reply.as_bytes())
            .await
            .expect("write redirect");
    });
    let client = super::transport::client(Duration::from_secs(2), Duration::from_secs(30), 4)
        .expect("provider client");
    let sent = client
        .post(origin_url)
        .header("x-api-key", "provider-key")
        .body("{}")
        .send();
    let response = tokio::time::timeout(Duration::from_secs(5), sent)
        .await
        .expect("redirect was followed to a silent target")
        .expect("redirect response");
    assert_eq!(response.status().as_u16(), 307);
    redirecting.await.expect("origin task");
    let followed = tokio::time::timeout(Duration::from_millis(200), target.accept()).await;
    assert!(followed.is_err(), "redirect was followed to the target");
}
