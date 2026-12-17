use chatbot_features::persona::PersonaId;
use chatbot_provider::ai::{
    CompletionResult, Failure, GenerationError, Role, StatusError, TokenUsage, WebSearch,
};
use chatbot_state::testsupport::logs::Logs;

use crate::answer::promise::CORRECTION_INSTRUCTION;
use crate::answer::{RESPONSE_FORMAT_NAME, SHARED_PROMPT_CACHE_KEY};

use super::pipeline::ask;
use super::support::{
    Build, CHAT_MODEL, FakeGenerator, Harness, QUESTION, answer, context, locked, message,
    metric_line, settings,
};

fn native(generator: FakeGenerator) -> Harness {
    let mut settings = settings();
    settings.native_web_search = true;
    Build {
        generator,
        settings,
        ..Build::default()
    }
    .harness()
}

fn plain(generator: FakeGenerator) -> Harness {
    Build {
        generator,
        ..Build::default()
    }
    .harness()
}

async fn run(harness: &Harness, prompt: &str) {
    let context = context();
    harness.controller.ask(ask(&context, prompt)).await;
}

fn web_search_calls(harness: &Harness) -> Option<String> {
    metric_line(&harness.metrics, "chat_bot_web_search_tool_calls_total")
}

fn appended(harness: &Harness) -> usize {
    locked(&harness.memory.state).appended.len()
}

#[tokio::test]
async fn request_carries_canonical_roles_format_and_cache_key() {
    let harness = plain(FakeGenerator::default());
    run(&harness, QUESTION).await;
    let requests = harness.generator.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.model.as_deref(), Some(CHAT_MODEL));
    assert_eq!(request.cache_key.as_deref(), Some(SHARED_PROMPT_CACHE_KEY));
    assert_eq!(request.web_search, WebSearch::Disabled);
    assert!(!request.disable_retries);
    let format = request
        .response_format
        .as_ref()
        .expect("structured output format");
    assert_eq!(format.name, RESPONSE_FORMAT_NAME);
    assert!(format.strict);
    assert_eq!(
        request.messages.first().map(|message| message.role),
        Some(Role::System)
    );
    let last = request.messages.last().expect("user message");
    assert_eq!(last.role, Role::User);
    assert!(last.content.contains(QUESTION));
}

#[tokio::test]
async fn native_web_search_uses_exactly_one_completion() {
    let mut generated = answer("검색 결과입니다.");
    generated.web_search_calls = 2;
    let harness = native(FakeGenerator::answering(vec![Ok(generated)]));
    run(&harness, QUESTION).await;
    let requests = harness.generator.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].web_search, WebSearch::Allowed);
    assert!(requests[0].disable_retries);
    assert_eq!(appended(&harness), 1);
    assert!(
        web_search_calls(&harness)
            .is_some_and(|line| line.contains("_sum 2") || line.ends_with(" 2"))
    );
}

#[tokio::test]
async fn native_stream_error_still_observes_web_search_calls() {
    let partial = CompletionResult {
        web_search_calls: 3,
        ..CompletionResult::default()
    };
    let failure = GenerationError::new(partial, StatusError::new("responses", 502));
    let harness = native(FakeGenerator::answering(vec![Err(failure)]));
    run(&harness, QUESTION).await;
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.generation_failed")]
    );
    assert!(web_search_calls(&harness).is_some_and(|line| line.contains(" 3")));
}

#[tokio::test]
async fn native_promise_only_fails_closed_after_one_completion() {
    let mut generated = answer("검색해볼게요.");
    generated.web_search_calls = 2;
    let harness = native(FakeGenerator::answering(vec![Ok(generated)]));
    run(&harness, QUESTION).await;
    assert_eq!(harness.generator.requests().len(), 1);
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.generation_failed")]
    );
    assert_eq!(appended(&harness), 0);
    assert!(
        metric_line(
            &harness.metrics,
            "chat_bot_answer_promise_correction_terminal_total{status=\"unavailable\"}"
        )
        .is_some_and(|line| line.ends_with(" 1"))
    );
}

#[tokio::test]
async fn promise_only_runs_one_corrective_completion() {
    let mut first = answer("찾아볼게요.");
    first.usage = TokenUsage {
        output: 3,
        cached_input: 2,
        reasoning_output: 1,
        ..TokenUsage::default()
    };
    let mut second = answer("완결된 답변입니다.");
    second.usage = TokenUsage {
        output: 7,
        cached_input: 5,
        reasoning_output: 4,
        ..TokenUsage::default()
    };
    let generator =
        FakeGenerator::answering(vec![Ok(first), Ok(second)]).counting(vec![Ok(4321), Ok(4321)]);
    let harness = plain(generator);
    run(&harness, "최신 정보를 알려줘").await;
    let requests = harness.generator.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].web_search, WebSearch::Disabled);
    assert!(
        requests[1]
            .messages
            .iter()
            .any(|message| message.content == CORRECTION_INSTRUCTION)
    );
    let counted = harness.generator.counted();
    assert_eq!(counted.len(), 2);
    assert!(
        counted[1]
            .messages
            .iter()
            .any(|message| message.content == CORRECTION_INSTRUCTION)
    );
    assert_corrected_answer_stored(&harness);
}

fn assert_corrected_answer_stored(harness: &Harness) {
    let memory = locked(&harness.memory.state);
    assert_eq!(memory.appended.len(), 1);
    assert_eq!(memory.appended[0].answer, "완결된 답변입니다.");
    assert_eq!(memory.appended[0].input_tokens, 8642);
    drop(memory);
    let staged = harness.controller.runtime().stored().expect("staged reply");
    let tokens = staged.reply.content.answer().expect("answer").tokens;
    assert_eq!(
        (tokens.output, tokens.cached_input, tokens.reasoning_output),
        (10, 7, 5)
    );
    assert!(
        metric_line(
            &harness.metrics,
            "chat_bot_answer_promise_correction_terminal_total{status=\"success\"}"
        )
        .is_some_and(|line| line.ends_with(" 1"))
    );
}

#[tokio::test]
async fn promise_correction_stops_after_one_retry() {
    let generator = FakeGenerator::answering(vec![
        Ok(answer("검색해볼게요.")),
        Ok(answer("확인해보겠습니다.")),
    ]);
    let harness = plain(generator);
    run(&harness, QUESTION).await;
    assert_eq!(harness.generator.requests().len(), 2);
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.generation_failed")]
    );
    assert!(
        metric_line(
            &harness.metrics,
            "chat_bot_answer_promise_correction_terminal_total{status=\"still_promise\"}"
        )
        .is_some_and(|line| line.ends_with(" 1"))
    );
}

#[tokio::test]
async fn promise_correction_rejects_instruction_echo() {
    let generator = FakeGenerator::answering(vec![
        Ok(answer("찾아볼게요.")),
        Ok(answer(CORRECTION_INSTRUCTION)),
    ]);
    let harness = plain(generator);
    run(&harness, QUESTION).await;
    assert_eq!(harness.generator.requests().len(), 2);
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.answer_blocked")]
    );
    assert_eq!(appended(&harness), 0);
    assert!(
        metric_line(
            &harness.metrics,
            "chat_bot_answer_promise_correction_terminal_total{status=\"restricted\"}"
        )
        .is_some_and(|line| line.ends_with(" 1"))
    );
}

#[tokio::test]
async fn complete_answer_is_not_corrected() {
    let harness = plain(FakeGenerator::answering(vec![Ok(answer(
        "현재 확인된 답은 A입니다.",
    ))]));
    run(&harness, QUESTION).await;
    assert_eq!(harness.generator.requests().len(), 1);
    assert_eq!(appended(&harness), 1);
}

#[tokio::test]
async fn preflight_counts_once_and_skips_fallback_when_usage_present() {
    let mut generated = answer("답변입니다.");
    generated.usage.input = 900;
    let generator = FakeGenerator::answering(vec![Ok(generated)]).counting(vec![Ok(120)]);
    let harness = plain(generator);
    run(&harness, QUESTION).await;
    assert_eq!(harness.generator.counted().len(), 1);
    assert_eq!(locked(&harness.memory.state).appended[0].input_tokens, 900);
    assert_eq!(locked(&harness.memory.state).compactions, [120]);
}

#[tokio::test]
async fn missing_usage_reuses_the_final_accepted_request_count() {
    for total in [0, 888] {
        let mut response = answer("답변입니다.");
        response.usage.output = 7;
        response.usage.total = total;
        let generator = FakeGenerator::answering(vec![Ok(response)]).counting(vec![Ok(120)]);
        let harness = plain(generator);
        run(&harness, QUESTION).await;
        assert_eq!(harness.generator.counted().len(), 1);
        assert_eq!(locked(&harness.memory.state).appended[0].input_tokens, 120);
        let stored = harness.controller.runtime().stored().expect("stored");
        let tokens = stored.reply.content.answer().expect("answer").tokens;
        assert_eq!(tokens.billable(), Some(if total == 0 { 127 } else { 888 }));
    }
}

#[tokio::test]
async fn corrections_complete_each_requests_usage_before_summing() {
    for (input, other, expected) in [(12, 0, 32), (0, 8, 18), (0, 0, 30)] {
        let mut first = answer("찾아볼게요.");
        first.usage = TokenUsage {
            input,
            output: 2,
            total: if input > 0 { 14 } else { 0 },
            ..TokenUsage::default()
        };
        let mut second = answer("완결된 답변입니다.");
        second.usage = TokenUsage {
            input: other,
            output: 3,
            ..TokenUsage::default()
        };
        let generator =
            FakeGenerator::answering(vec![Ok(first), Ok(second)]).counting(vec![Ok(10), Ok(20)]);
        let harness = plain(generator);
        run(&harness, QUESTION).await;
        let stored = harness.controller.runtime().stored().expect("stored");
        let tokens = stored.reply.content.answer().expect("answer").tokens;
        assert_eq!(tokens.input, expected);
        assert_eq!(tokens.billable(), Some(expected + 5));
        assert_eq!(
            harness.generator.counted().len(),
            1 + usize::from(other == 0)
        );
    }
}

#[tokio::test]
async fn compaction_recomposes_before_generation() {
    let generator = FakeGenerator::default().counting(vec![Ok(5000), Ok(100)]);
    let harness = plain(generator);
    {
        let mut memory = locked(&harness.memory.state);
        memory.compact_script = [true, false].into();
    }
    run(&harness, QUESTION).await;
    let memory = locked(&harness.memory.state);
    assert_eq!(memory.compactions, [5000, 100]);
    assert_eq!(memory.loads, 2);
    assert_eq!(harness.generator.requests().len(), 1);
}

#[tokio::test]
async fn unsupported_count_skips_compaction_and_generates() {
    let unsupported: chatbot_provider::ai::BoxError = Box::new(Failure::InputTokenCountUnsupported);
    let generator = FakeGenerator::default().counting(vec![Err(unsupported)]);
    let harness = plain(generator);
    run(&harness, QUESTION).await;
    assert_eq!(locked(&harness.memory.state).compactions, Vec::<i64>::new());
    assert_eq!(harness.generator.requests().len(), 1);
    assert!(
        metric_line(
            &harness.metrics,
            "chat_bot_llm_input_tokens_preflight_total{outcome=\"skipped\",reason=\"unsupported\"}"
        )
        .is_some_and(|line| line.ends_with(" 1"))
    );
}

#[tokio::test]
async fn count_failure_stops_generation() {
    let generator = FakeGenerator::default().counting(vec![Err("provider down".into())]);
    let harness = plain(generator);
    run(&harness, QUESTION).await;
    assert_eq!(harness.generator.requests().len(), 0);
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.generation_failed")]
    );
}

#[tokio::test]
async fn compaction_non_convergence_stops_generation() {
    let generator = FakeGenerator::default().counting((0..4).map(|_| Ok(5000)).collect());
    let harness = plain(generator);
    locked(&harness.memory.state).compact_script = [true, true, true, true].into();
    run(&harness, QUESTION).await;
    assert_eq!(harness.generator.requests().len(), 0);
    assert_eq!(locked(&harness.memory.state).compactions.len(), 3);
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.generation_failed")]
    );
}

async fn recomposed_messages(persona: PersonaId) -> Vec<Vec<chatbot_provider::ai::Message>> {
    let generator = FakeGenerator::default().counting(vec![Ok(5000), Ok(100)]);
    let harness = plain(generator);
    locked(&harness.memory.state).compact_script = [true, false].into();
    let mut context = context();
    context.persona_id = Some(persona.stored().to_owned());
    harness.controller.ask(ask(&context, QUESTION)).await;
    assert_eq!(locked(&harness.memory.state).compactions, [5000, 100]);
    harness
        .generator
        .counted()
        .into_iter()
        .map(|request| request.messages)
        .collect()
}

#[tokio::test]
async fn recomposition_keeps_the_request_persona() {
    let default = recomposed_messages(PersonaId::Default).await;
    for persona in [PersonaId::Miku, PersonaId::Sosuke] {
        let counted = recomposed_messages(persona).await;
        assert!(counted.len() >= 2, "{persona:?}");
        assert!(
            counted.iter().all(|messages| *messages == counted[0]),
            "{persona:?}"
        );
        assert_ne!(counted[0], default[0], "{persona:?}");
    }
}

#[tokio::test]
async fn stage_logs_preserve_error_cause_chains() {
    let malformed = CompletionResult {
        text: "not-json".to_owned(),
        model: "provider-model".to_owned(),
        ..CompletionResult::default()
    };
    let harness = plain(FakeGenerator::answering(vec![Ok(malformed)]));
    let (logs, _guard) = Logs::capture();
    run(&harness, QUESTION).await;
    let line = logs
        .lines("answer_pipeline_stage")
        .into_iter()
        .find(|line| line.field("stage") == "structured_output_fallback")
        .expect("structured_output_fallback stage log");
    let error = line.field("error");
    assert!(
        error.contains("parse response strict json")
            && error.contains("invalid JSON at byte offset 0"),
        "expected full cause chain in stage error field, got: {error:?}"
    );
}

async fn rejection_after_work(harness: &Harness) -> GenerationError {
    use crate::answer::engine::Engine;
    use crate::answer::failure::GenerationFailure;
    let context = context();
    let request = ask(&context, QUESTION);
    let engine = Engine {
        controller: &harness.controller,
        question: crate::answer::Question {
            context: &context,
            prompt: QUESTION,
            kind: chatbot_features::parse::CommandKind::Ask,
        },
        deadline: request.deadline,
    };
    let composed = engine.compose().await.expect("compose");
    let plan = crate::answer::pipeline::Plan::Text;
    let Err(GenerationFailure::Provider(error)) = engine.run(plan, composed).await else {
        panic!("expected provider refusal");
    };
    error
}

fn refused() -> GenerationError {
    GenerationError::new(
        CompletionResult::default(),
        StatusError::new("generate", 400),
    )
}

#[tokio::test]
async fn rejection_is_not_proof_of_no_work_after_correction_or_grounding() {
    use super::grounding::{FakeGrounder, Script, evidence, grounded};
    let plain_rejection = plain(FakeGenerator::answering(vec![Err(refused())]));
    assert!(rejection_after_work(&plain_rejection).await.rejected());
    let first = CompletionResult {
        text: "찾아볼게요.".to_owned(),
        ..CompletionResult::default()
    };
    let corrected = plain(FakeGenerator::answering(vec![Ok(first), Err(refused())]));
    let failure = rejection_after_work(&corrected).await;
    assert_eq!(corrected.generator.requests().len(), 2);
    assert!(!failure.rejected());
    for script in [Script::Found(evidence()), Script::Failed(0)] {
        let source = FakeGrounder::new(script);
        let run = grounded(FakeGenerator::answering(vec![Err(refused())]), &source);
        let failure = rejection_after_work(&run).await;
        assert!(!failure.rejected());
        assert!(failure.result.web_search_grounding_failed || failure.result.web_search_calls == 2);
    }
}
