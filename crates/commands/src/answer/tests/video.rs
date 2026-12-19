use std::time::Duration;

use chatbot_provider::ai::{
    BoxError, CompletionRequest, CompletionResult, Failure, GenerationError, Role, StatusError,
    TokenUsage, VideoProcessing,
};

use super::pipeline::ask;
use super::support::{
    Build, FakeGenerator, Fault, Harness, answer, context, locked, message, settings,
};

const VIDEO: &str = "https://youtu.be/J-uSa6gguww 이 영상 전체를 요약해줘";
const LIMIT: i64 = 1_030_480;

fn harness(generator: FakeGenerator, video_input: bool) -> Harness {
    let settings = settings();
    let harness = Build {
        generator: FakeGenerator {
            video: video_input,
            ..generator
        },
        settings,
        ..Build::default()
    }
    .harness();
    locked(&harness.memory.state).admission_limit = LIMIT;
    harness
}

async fn run(harness: &Harness, prompt: &str) {
    let context = context();
    harness.controller.ask(ask(&context, prompt)).await;
}

fn processing(request: &CompletionRequest) -> Vec<VideoProcessing> {
    request
        .videos
        .iter()
        .map(|video| video.processing)
        .collect()
}

fn estimate(minutes: &[u64]) -> Vec<Duration> {
    minutes
        .iter()
        .map(|minutes| Duration::from_mins(*minutes))
        .collect()
}

fn counts(values: &[u64]) -> Vec<Result<u64, BoxError>> {
    values.iter().map(|value| Ok(*value)).collect()
}

fn agentic_rejected(usage: TokenUsage) -> GenerationError {
    let mut status = StatusError::new("responses", 400);
    status.failure = Some(Failure::AgenticVideoUnsupported);
    let partial = CompletionResult {
        usage,
        ..CompletionResult::default()
    };
    GenerationError::new(partial, status)
}

#[tokio::test]
async fn unsupported_generator_does_not_downgrade_video_to_text() {
    let harness = harness(FakeGenerator::default().counting(counts(&[100])), false);
    run(&harness, VIDEO).await;
    assert_eq!(harness.generator.requests().len(), 0);
    assert_eq!(harness.generator.counted().len(), 0);
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.generation_failed")]
    );
}

#[tokio::test]
async fn video_requires_a_token_counter() {
    let harness = harness(FakeGenerator::default(), true);
    run(&harness, VIDEO).await;
    assert_eq!(harness.generator.requests().len(), 0);
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.video_generation_failed")]
    );
}

#[tokio::test]
async fn video_cannot_skip_failed_or_over_budget_preflight() {
    let unsupported: BoxError = Box::new(Failure::InputTokenCountUnsupported);
    for count in [Ok(10_000), Err(unsupported)] {
        let harness = harness(FakeGenerator::default().counting(vec![count]), true);
        locked(&harness.memory.state).faults.insert(Fault::Compact);
        run(&harness, VIDEO).await;
        assert_eq!(harness.generator.requests().len(), 0);
        assert_eq!(
            harness.controller.runtime().replies(),
            [message("bot.errors.video_generation_failed")]
        );
    }
}

#[tokio::test]
async fn video_promise_cannot_trigger_another_paid_generation() {
    let generator =
        FakeGenerator::answering(vec![Ok(answer("확인해 볼게요."))]).counting(counts(&[100, 100]));
    let harness = harness(generator, true);
    run(&harness, VIDEO).await;
    assert_eq!(harness.generator.requests().len(), 1);
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.video_generation_failed")]
    );
}

#[tokio::test]
async fn processing_follows_estimated_duration() {
    for (minutes, want) in [(3, VideoProcessing::Static), (15, VideoProcessing::Agentic)] {
        let generator = FakeGenerator::default()
            .counting(counts(&[100, 100]))
            .estimating(vec![Ok(estimate(&[minutes]))]);
        let harness = harness(generator, true);
        run(&harness, VIDEO).await;
        let requests = harness.generator.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(processing(&requests[0]), [want]);
        assert!(requests[0].disable_retries);
        assert!(requests[0].messages.iter().any(|message| {
            message.role == Role::Developer
                && message
                    .content
                    .contains("No playback clipping has been applied")
        }));
    }
}

#[tokio::test]
async fn estimate_failure_stops_before_preflight_and_generation() {
    let generator = FakeGenerator::default()
        .counting(counts(&[100]))
        .estimating(vec![Err("video unavailable".into())]);
    let harness = harness(generator, true);
    run(&harness, VIDEO).await;
    assert_eq!(harness.generator.requests().len(), 0);
    assert_eq!(harness.generator.counted().len(), 0);
}

#[tokio::test]
async fn agentic_rejection_retries_once_as_static() {
    let cases = [
        (
            TokenUsage::default(),
            vec![VideoProcessing::Agentic, VideoProcessing::Static],
        ),
        (
            TokenUsage {
                input: 1,
                ..TokenUsage::default()
            },
            vec![VideoProcessing::Agentic],
        ),
    ];
    for (usage, want) in cases {
        let generator = FakeGenerator::answering(vec![
            Err(agentic_rejected(usage)),
            Ok(answer("요약입니다.")),
        ])
        .counting(counts(&[10_000, 10_000, 10_000]))
        .estimating(vec![Ok(estimate(&[120]))]);
        let harness = harness(generator, true);
        run(&harness, VIDEO).await;
        let requests = harness.generator.requests();
        let seen: Vec<VideoProcessing> = requests.iter().flat_map(processing).collect();
        assert_eq!(seen, want);
        if want.len() == 2 {
            assert_eq!(requests[1].video_fps, Some(0.75));
            let counted = harness.generator.counted();
            assert_eq!(
                counted.last().map(processing),
                Some(vec![VideoProcessing::Static])
            );
        }
    }
}

#[tokio::test]
async fn clipped_video_is_sent_static_with_range_instruction() {
    let generator = FakeGenerator::default()
        .counting(counts(&[100, 100]))
        .estimating(vec![Ok(estimate(&[15]))]);
    let harness = harness(generator, true);
    run(
        &harness,
        "https://youtu.be/J-uSa6gguww 2:20:00~2:35:00 대화 번역해줘",
    )
    .await;
    let request = &harness.generator.requests()[0];
    assert_eq!(processing(request), [VideoProcessing::Static]);
    assert_eq!(
        request
            .video_clip
            .map(|clip| (clip.start().as_secs(), clip.end().as_secs())),
        Some((8400, 9300))
    );
    assert!(request.messages.iter().any(|message| {
        message.role == Role::Developer && message.content.contains("range 2:20:00-2:35:00")
    }));
}

#[tokio::test]
async fn over_limit_agentic_video_switches_to_static_frame_fitting() {
    let generator = FakeGenerator::default()
        .counting(counts(&[2_000_000, 1_500_000, 200_000, 900_000, 100]))
        .estimating(vec![Ok(estimate(&[30]))]);
    let harness = harness(generator, true);
    run(&harness, VIDEO).await;
    let requests = harness.generator.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(processing(&requests[0]), [VideoProcessing::Static]);
    let fps = requests[0].video_fps.expect("fitted fps");
    assert!(fps > 0.1 && fps < 1.0, "{fps}");
    assert_eq!(locked(&harness.memory.state).compactions, [900_000]);
}

#[tokio::test]
async fn output_repeating_the_video_instruction_is_blocked() {
    let generator =
        FakeGenerator::answering(vec![Ok(answer(crate::answer::video::VIDEO_INSTRUCTION))])
            .counting(counts(&[100, 100]))
            .estimating(vec![Ok(estimate(&[3]))]);
    let harness = harness(generator, true);
    run(&harness, VIDEO).await;
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.answer_blocked")]
    );
}

#[tokio::test]
async fn unconverged_video_is_admitted_by_the_count_of_the_final_request() {
    let limit = u64::try_from(LIMIT).unwrap();
    for (last, admitted) in [(limit - 1, 1), (limit, 0)] {
        let generator = FakeGenerator::default()
            .counting(counts(&[100, 100, 100, last, 100]))
            .estimating(vec![Ok(estimate(&[3]))]);
        let harness = harness(generator, true);
        locked(&harness.memory.state).compact_script = [true, true, true].into();
        run(&harness, VIDEO).await;
        assert_eq!(locked(&harness.memory.state).compactions.len(), 3);
        assert_eq!(harness.generator.requests().len(), admitted, "{last}");
        assert_eq!(harness.generator.counted().len(), 4);
        if admitted == 1 {
            assert_eq!(
                locked(&harness.memory.state).appended[0].input_tokens,
                i64::try_from(last).expect("final count")
            );
        }
    }
}
