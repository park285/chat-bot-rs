use std::time::Duration;

use chatbot_features::usage::ReplyState;
use tokio::time::Instant;

use super::pipeline::ask;
use super::support::{
    Build, Checkpoint, FakeGenerator, Harness, QUESTION, context, locked, message, metric_line,
    settings,
};
use crate::answer::{Ask, ImagePreparation};

fn timed(delay: Duration) -> Harness {
    let mut settings = settings();
    settings.first_notice_delay = Duration::from_secs(10);
    settings.second_notice_delay = Duration::from_secs(20);
    Build {
        generator: FakeGenerator {
            delay,
            ..FakeGenerator::default()
        },
        settings,
        ..Build::default()
    }
    .harness()
}

#[tokio::test(start_paused = true)]
async fn progress_notices_follow_the_configured_delays() {
    let progress = message("bot.notify.progress");
    let extended = message("bot.notify.progress_extended");
    for (seconds, want) in [
        (5, vec![]),
        (15, vec![progress.clone()]),
        (25, vec![progress.clone(), extended.clone()]),
    ] {
        let harness = timed(Duration::from_secs(seconds));
        let context = context();
        harness.controller.ask(ask(&context, QUESTION)).await;
        assert_eq!(harness.controller.runtime().replies(), want, "{seconds}s");
        tokio::time::advance(Duration::from_hours(1)).await;
        assert_eq!(
            harness.controller.runtime().replies().len(),
            want.len(),
            "{seconds}s"
        );
        assert_eq!(locked(&harness.memory.state).appended.len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn first_progress_is_recorded_once_only_for_eligible_questions() {
    for (eligible, seconds, outcome) in [
        (true, 15, Some("invalid_source_time")),
        (true, 5, Some("not_triggered")),
        (false, 15, None),
    ] {
        let harness = timed(Duration::from_secs(seconds));
        let mut context = context();
        context.question_progress_eligible = eligible;
        harness.controller.ask(ask(&context, QUESTION)).await;
        let line = metric_line(&harness.metrics, "chat_bot_question_first_progress_total{");
        match outcome {
            Some(outcome) => {
                let line = line.expect("first progress metric");
                assert!(line.contains(outcome) && line.ends_with(" 1"), "{line}");
            }
            None => assert_eq!(line, None),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn hanging_provider_releases_by_the_generation_deadline() {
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
    assert!(
        started.elapsed() <= Duration::from_secs(61),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.generation_failed")]
    );
    assert!(
        metric_line(
            &harness.metrics,
            "chat_bot_llm_generation_failures_total{reason=\"deadline_exceeded\"}"
        )
        .is_some_and(|line| line.ends_with(" 1"))
    );
}

#[tokio::test(start_paused = true)]
async fn request_deadline_caps_generation_and_image_preparation() {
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
    let deadline = started + Duration::from_secs(7);
    let request = Ask {
        context: &context,
        prompt: QUESTION,
        deadline,
    };
    harness.controller.ask(request).await;
    assert!(started.elapsed() <= Duration::from_secs(8));
    harness
        .controller
        .ask_image(
            Ask {
                deadline: Instant::now() + Duration::from_secs(7),
                ..request
            },
            std::future::pending::<ImagePreparation>(),
        )
        .await;
    assert!(started.elapsed() <= Duration::from_secs(16));
    assert_eq!(harness.controller.runtime().stored(), None);
}

async fn interrupt(harness: &Harness, checkpoint: Checkpoint) {
    let runtime = harness.controller.runtime();
    let park = match checkpoint {
        Checkpoint::BeforeTurn | Checkpoint::AfterTurn => &harness.memory.park,
        Checkpoint::Stage | Checkpoint::Send | Checkpoint::Mark | Checkpoint::Clear => {
            &runtime.park
        }
    };
    *locked(&park.at) = Some(checkpoint);
    let context = context();
    let run = harness.controller.ask(ask(&context, QUESTION));
    tokio::select! {
        () = run => panic!("pipeline finished past the {checkpoint:?} checkpoint"),
        () = park.reached.notified() => {}
    }
    *locked(&park.at) = None;
    harness.controller.ask(ask(&context, QUESTION)).await;
}

#[tokio::test]
async fn cancellation_at_every_checkpoint_delivers_and_finalizes_exactly_once() {
    for checkpoint in [
        Checkpoint::Stage,
        Checkpoint::Send,
        Checkpoint::Mark,
        Checkpoint::BeforeTurn,
        Checkpoint::AfterTurn,
        Checkpoint::Clear,
    ] {
        let harness = Build::default().harness();
        interrupt(&harness, checkpoint).await;
        let runtime = harness.controller.runtime();
        assert_eq!(locked(&runtime.state).deliveries.len(), 1, "{checkpoint:?}");
        assert_eq!(
            runtime.stored().map(|stored| stored.state),
            Some(ReplyState::Finalized),
            "{checkpoint:?}"
        );
        let memory = locked(&harness.memory.state);
        assert_eq!(memory.appended.len(), 1, "{checkpoint:?}");
        assert_eq!(memory.turn_count, 1, "{checkpoint:?}");
        assert_eq!(memory.applied.len(), 1, "{checkpoint:?}");
        let generations = if checkpoint == Checkpoint::Stage {
            2
        } else {
            1
        };
        assert_eq!(
            harness.generator.requests().len(),
            generations,
            "{checkpoint:?}"
        );
    }
}
