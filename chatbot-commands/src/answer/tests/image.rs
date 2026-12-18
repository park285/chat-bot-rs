use std::time::Duration;

use chatbot_provider::ai::WebSearch;
use tokio::time::Instant;

use super::pipeline::ask;
use super::support::{
    Build, CHAT_MODEL, FakeGenerator, Harness, IMAGE_MODEL, answer, context, locked, message,
    metric_line, settings,
};
use crate::answer::{
    Ask, IMAGE_DETAIL, ImagePreparation, MAX_VISION_IMAGE_BYTES, MAX_VISION_IMAGES, PreparedImage,
    Settings,
};

type Sent<'a> = (&'a [u8], &'a str, &'a str);

const PROMPT: &str = "이 사진 설명해줘";

fn image(data: &str, mime_type: &str) -> PreparedImage {
    PreparedImage {
        data: data.as_bytes().to_vec(),
        mime_type: mime_type.to_owned(),
    }
}

fn harness(settings: Settings) -> Harness {
    Build {
        generator: FakeGenerator::answering(vec![Ok(answer("고양이가 보입니다."))]),
        settings,
        ..Build::default()
    }
    .harness()
}

async fn run(harness: &Harness, prepared: ImagePreparation) {
    let context = context();
    harness
        .controller
        .ask_image(ask(&context, PROMPT), async { prepared })
        .await;
}

#[tokio::test]
async fn ready_images_reach_the_vision_model_without_web_search() {
    let mut settings = settings();
    settings.native_web_search = true;
    let harness = harness(settings);
    let images = vec![image("first", "image/png"), image("second", "image/jpeg")];
    run(&harness, ImagePreparation::Ready(images)).await;
    let requests = harness.generator.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.model.as_deref(), Some(IMAGE_MODEL));
    assert_eq!(request.web_search, WebSearch::default());
    assert!(!request.disable_retries);
    assert!(request.response_format.is_some());
    let sent: Vec<Sent<'_>> = request
        .input_images
        .iter()
        .map(|image| {
            (
                image.data.as_ref(),
                image.mime_type.as_str(),
                image.detail.as_str(),
            )
        })
        .collect();
    assert_eq!(
        sent,
        [
            (&b"first"[..], "image/png", IMAGE_DETAIL),
            (&b"second"[..], "image/jpeg", IMAGE_DETAIL)
        ]
    );
    let runtime = harness.controller.runtime();
    assert_eq!(
        runtime.events(),
        ["load", "mention_answer", "stage", "send", "mark", "clear"]
    );
    let stored = runtime.stored().expect("staged answer");
    let content = stored.reply.content.answer().expect("answer content");
    assert_eq!(content.storage_text, "고양이가 보입니다.");
    assert_eq!(content.model, CHAT_MODEL);
    let memory = locked(&harness.memory.state);
    assert_eq!(memory.appended.len(), 1);
    assert_eq!(memory.appended[0].prompt, PROMPT);
    assert_eq!(memory.turn_count, 1);
}

#[tokio::test]
async fn empty_image_model_falls_back_to_the_chat_model() {
    let mut settings = settings();
    settings.image_model = None;
    let harness = harness(settings);
    run(
        &harness,
        ImagePreparation::Ready(vec![image("x", "image/png")]),
    )
    .await;
    assert_eq!(
        harness.generator.requests()[0].model.as_deref(),
        Some(CHAT_MODEL)
    );
}

#[tokio::test]
async fn image_limits_fail_closed_before_generation() {
    let too_many = (0..=MAX_VISION_IMAGES)
        .map(|_| image("x", "image/png"))
        .collect();
    let too_large = PreparedImage {
        data: vec![0; MAX_VISION_IMAGE_BYTES + 1],
        mime_type: "image/png".to_owned(),
    };
    let empty = image("", "image/png");
    for prepared in [too_many, vec![too_large], vec![empty]] {
        let harness = harness(settings());
        run(&harness, ImagePreparation::Ready(prepared)).await;
        assert_eq!(
            harness.controller.runtime().events(),
            ["load", "usage_failure"]
        );
        assert_eq!(harness.generator.requests().len(), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn short_remaining_budget_skips_image_generation() {
    let mut settings = settings();
    settings.image_vision_min_budget = Duration::from_secs(30);
    let harness = harness(settings);
    let context = context();
    let request = Ask {
        context: &context,
        prompt: PROMPT,
        deadline: Instant::now() + Duration::from_secs(10),
    };
    let images = vec![image("x", "image/png")];
    harness
        .controller
        .ask_image(request, async { ImagePreparation::Ready(images) })
        .await;
    assert_eq!(harness.generator.requests().len(), 0);
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.generation_failed")]
    );
    assert!(
        metric_line(
            &harness.metrics,
            "chat_bot_llm_generation_failures_total{reason=\"insufficient_generation_budget\"}"
        )
        .is_some_and(|line| line.ends_with(" 1"))
    );
}

#[tokio::test(start_paused = true)]
async fn hanging_vision_generation_is_bounded_by_the_vision_timeout() {
    let harness = Build {
        generator: FakeGenerator {
            hang: true,
            ..FakeGenerator::default()
        },
        ..Build::default()
    }
    .harness();
    let started = Instant::now();
    run(
        &harness,
        ImagePreparation::Ready(vec![image("x", "image/png")]),
    )
    .await;
    let elapsed = started.elapsed();
    assert!(
        (Duration::from_secs(20)..Duration::from_secs(21)).contains(&elapsed),
        "{elapsed:?}"
    );
    assert_eq!(
        harness.controller.runtime().replies(),
        [message("bot.errors.generation_failed")]
    );
}

#[tokio::test(start_paused = true)]
async fn preparation_timeout_reports_usage_failure_once() {
    let harness = harness(settings());
    let context = context();
    let started = Instant::now();
    let request = Ask {
        context: &context,
        prompt: PROMPT,
        deadline: started + Duration::from_secs(7),
    };
    harness
        .controller
        .ask_image(request, std::future::pending::<ImagePreparation>())
        .await;
    assert!(started.elapsed() <= Duration::from_secs(8));
    assert_eq!(
        harness.controller.runtime().events(),
        ["load", "usage_failure"]
    );
    assert_eq!(harness.generator.requests().len(), 0);
}
