use std::assert_matches;
use std::time::Duration;

use chatbot_emoticon::parse::CommandKind;
use tokio::time::Instant;

use super::*;
use crate::answer::Question;
use crate::answer::tests::support::{Build, FakeGenerator, QUESTION, answer, context, metric_line};

fn is_promise(raw: &str) -> bool {
    inspect_output(raw, Some(MAX_PROMISE_SCAN_BYTES)).is_promise
}

#[test]
fn promise_detector_is_narrow() {
    for value in [
        "찾아볼게요.",
        "먼저 찾아보겠습니다.",
        "검색해보겠습니다",
        "관련 출처를 먼저 확인하겠습니다.",
        "I'll look it up.",
        r#"{"answer_body":"검색해볼게요.","sources":[]}"#,
    ] {
        assert!(is_promise(value), "{value}");
    }
    for value in [
        "오늘 서울 기온은 18도입니다.",
        "현재 확인 가능한 내용은 A입니다. 추가 검증이 필요합니다.",
        "답은 4입니다. 필요하면 관련 출처를 찾아볼게요.",
        "'찾아볼게요'는 영어로 'I'll look it up'입니다.",
        "관련 출처를 먼저 확인하겠습니다라는 문장을 더 자연스럽게 고쳐 주세요.",
        r#"{"answer_body":"현재 답은 A입니다.","sources":[]}"#,
        r#"{"answer_body":"검색해볼게요.","answer_body":"A입니다."}"#,
        r#"{"answer_body":null}"#,
    ] {
        assert!(!is_promise(value), "{value}");
    }
}

#[test]
fn promise_detector_bounds_its_scan() {
    for (padding, promise) in [
        (MAX_PROMISE_SCAN_BYTES, "찾아볼게요."),
        (65 * 1024, "먼저 찾아보겠습니다."),
    ] {
        assert!(!is_promise(&format!("{}{promise}", " ".repeat(padding))));
    }
    let huge = format!(
        "{{\"answer_body\":\"{}\"}}",
        "가".repeat(4 * MAX_PROMISE_SCAN_BYTES)
    );
    let started = std::time::Instant::now();
    assert!(!is_promise(&huge));
    assert!(started.elapsed() < Duration::from_secs(2));
}

fn request() -> CompletionRequest {
    CompletionRequest {
        messages: vec![
            Message::new(Role::System, "system prompt"),
            Message::new(Role::User, QUESTION),
        ],
        ..CompletionRequest::default()
    }
}

#[tokio::test]
async fn protect_and_validate_answer_reject_expired_deadlines() {
    let harness = Build::default().harness();
    let meta = context();
    let expired = Instant::now() - Duration::from_secs(1);
    let engine = Engine {
        controller: &harness.controller,
        question: Question {
            context: &meta,
            kind: CommandKind::Ask,
            prompt: QUESTION,
        },
        deadline: expired,
    };
    let req = request();
    assert_matches!(
        engine.protect(&req.messages).await,
        Err(GenerationFailure::Deadline)
    );
    let protection = guarded::protect(&req.messages).await.expect("protection");
    assert_matches!(
        engine
            .validate_answer(
                &protection,
                AnswerValidation {
                    text: "완결된 답변입니다.".to_owned(),
                    answer_body: None,
                    artifact_content: None,
                    is_promise: false,
                }
            )
            .await,
        Err(GenerationFailure::Deadline),
    );
}

#[tokio::test]
async fn correct_promise_only_records_unavailable_when_protection_deadline_is_expired() {
    let harness = Build {
        generator: FakeGenerator::answering(vec![Ok(answer("완결된 답변입니다."))]),
        ..Build::default()
    }
    .harness();
    let meta = context();
    let engine = Engine {
        controller: &harness.controller,
        question: Question {
            context: &meta,
            kind: CommandKind::Ask,
            prompt: QUESTION,
        },
        deadline: Instant::now() - Duration::from_secs(1),
    };
    let result = engine
        .correct_promise_only(&request(), answer("찾아볼게요."))
        .await;
    assert_matches!(result, Err(GenerationFailure::Deadline));
    assert_eq!(harness.generator.requests().len(), 0);
    assert!(
        metric_line(
            &harness.metrics,
            "chat_bot_answer_promise_correction_terminal_total{status=\"unavailable\"}"
        )
        .is_some_and(|line| line.ends_with(" 1"))
    );
}

#[tokio::test(start_paused = true)]
async fn correct_promise_only_records_unavailable_when_validation_deadline_expires() {
    let mut generator = FakeGenerator::answering(vec![Ok(answer("완결된 답변입니다."))]);
    generator.delay = Duration::from_secs(1);
    let harness = Build {
        generator,
        ..Build::default()
    }
    .harness();
    let meta = context();
    let engine = Engine {
        controller: &harness.controller,
        question: Question {
            context: &meta,
            kind: CommandKind::Ask,
            prompt: QUESTION,
        },
        deadline: Instant::now() + Duration::from_secs(1),
    };
    let result = engine
        .correct_promise_only(&request(), answer("찾아볼게요."))
        .await;
    assert_matches!(result, Err(GenerationFailure::Deadline));
    assert_eq!(harness.generator.requests().len(), 1);
    assert!(
        metric_line(
            &harness.metrics,
            "chat_bot_answer_promise_correction_terminal_total{status=\"unavailable\"}"
        )
        .is_some_and(|line| line.ends_with(" 1"))
    );
}
