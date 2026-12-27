use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_features::types::MessageContext;
use chatbot_provider::ai::{CompletionResult, GenerationError, StatusError};
use tokio::time::Instant;

use super::pipeline::ask;
use super::support::{
    Build, FakeGenerator, Fault, Harness, QUESTION, Stall, context, locked, message, metric_line,
    settings,
};

const VIDEO: &str = "https://youtu.be/J-uSa6gguww 이 영상 전체를 요약해줘";

fn timed(generator: FakeGenerator) -> Harness {
    let mut settings = settings();
    settings.first_notice_delay = Duration::from_secs(10);
    settings.second_notice_delay = Duration::from_secs(20);
    Build {
        generator,
        settings,
        ..Build::default()
    }
    .harness()
}

fn eligible() -> MessageContext {
    let now = SystemTime::now();
    let source = now - Duration::from_secs(3);
    let millis = source
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_millis();
    MessageContext {
        question_progress_eligible: true,
        source_created_at_ms: std::num::NonZeroU64::new(u64::try_from(millis).expect("millis")),
        inbox_admitted_at: Some(now - Duration::from_secs(2)),
        processing_started_at: Some(now - Duration::from_secs(1)),
        ..context()
    }
}

fn first_progress(harness: &Harness, outcome: &str) -> bool {
    let prefix = format!("chat_bot_question_first_progress_total{{outcome=\"{outcome}\"}}");
    metric_line(&harness.metrics, &prefix).is_some_and(|line| line.ends_with(" 1"))
}

#[tokio::test(start_paused = true)]
async fn failed_progress_send_is_recorded_as_send_failed() {
    let harness = timed(FakeGenerator {
        delay: Duration::from_secs(15),
        ..FakeGenerator::default()
    });
    harness.controller.runtime().fail(Fault::Reply);
    let context = eligible();
    harness.controller.ask(ask(&context, QUESTION)).await;
    assert!(first_progress(&harness, "send_failed"));
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.notify.progress")]
    );
}

#[tokio::test(start_paused = true)]
async fn generation_finishes_without_waiting_for_pending_progress() {
    for success in [true, false] {
        let mut generator = if success {
            FakeGenerator::default()
        } else {
            FakeGenerator::answering(vec![Err(GenerationError::new(
                CompletionResult::default(),
                StatusError::new("responses", 503),
            ))])
        };
        generator.delay = Duration::from_secs(15);
        let harness = timed(generator);
        let runtime = harness.controller.runtime();
        runtime.fail(Fault::HangProgress);
        let context = eligible();
        let started = Instant::now();
        harness.controller.ask(ask(&context, QUESTION)).await;
        assert!(started.elapsed() < Duration::from_secs(20));
        assert_eq!(harness.generator.requests().len(), 1);
        assert!(first_progress(&harness, "canceled"));
        tokio::time::advance(Duration::from_hours(1)).await;
        let mut expected = vec![message("bot.notify.progress")];
        if !success {
            expected.push(message("bot.errors.generation_failed"));
        }
        assert_eq!(runtime.replies(), expected);
        assert_eq!(
            locked(&harness.memory.state).appended.len(),
            usize::from(success)
        );
    }
}

#[tokio::test(start_paused = true)]
async fn dropped_answer_records_canceled_progress_once() {
    let harness = timed(FakeGenerator {
        hang: true,
        ..FakeGenerator::default()
    });
    let context = eligible();
    {
        let answer = harness.controller.ask(ask(&context, QUESTION));
        tokio::pin!(answer);
        tokio::select! {
            () = &mut answer => panic!("a hanging provider cannot finish"),
            () = harness.generator.started.notified() => {}
        }
    }
    assert!(first_progress(&harness, "canceled"));
    tokio::time::advance(Duration::from_hours(1)).await;
    assert_eq!(harness.controller.runtime().replies(), Vec::<String>::new());
}

#[tokio::test(start_paused = true)]
async fn hanging_generation_is_bounded_by_the_stream_timeout() {
    let harness = Build {
        generator: FakeGenerator {
            hang: true,
            ..FakeGenerator::default()
        },
        ..Build::default()
    }
    .harness();
    let context = context();
    let started = Instant::now();
    harness.controller.ask(ask(&context, QUESTION)).await;
    let elapsed = started.elapsed();
    assert!(
        (Duration::from_secs(30)..Duration::from_secs(31)).contains(&elapsed),
        "{elapsed:?}"
    );
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.generation_failed")]
    );
}

async fn stalled_video(stall: Stall) -> (Harness, Duration) {
    let settings = settings();
    let generator = FakeGenerator {
        stall: Some(stall),
        video: true,
        ..FakeGenerator::default()
    }
    .counting(vec![Ok(100)])
    .estimating(vec![Ok(vec![Duration::from_mins(1)])]);
    let harness = Build {
        generator,
        settings,
        ..Build::default()
    }
    .harness();
    locked(&harness.memory.state).admission_limit = 1_030_480;
    let context = context();
    let started = Instant::now();
    harness.controller.ask(ask(&context, VIDEO)).await;
    (harness, started.elapsed())
}

#[tokio::test(start_paused = true)]
async fn hanging_counter_and_estimator_release_by_the_generation_deadline() {
    for stall in [Stall::Count, Stall::Estimate] {
        let (harness, elapsed) = stalled_video(stall).await;
        assert!(elapsed <= Duration::from_secs(61), "{stall:?} {elapsed:?}");
        assert_eq!(harness.generator.requests().len(), 0, "{stall:?}");
        assert_eq!(
            harness.controller.runtime().replies(),
            [message("bot.errors.video_generation_failed")],
            "{stall:?}"
        );
        assert_eq!(harness.controller.runtime().stored(), None, "{stall:?}");
    }
}
