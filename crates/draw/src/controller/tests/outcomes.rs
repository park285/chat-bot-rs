use std::sync::atomic::Ordering;
use std::time::Duration;

use chatbot_inbox::Outcome;
use chatbot_media::ImageSource;
use chatbot_openaicompat::fixture::{Reply, json};

use super::{Fake, Harness, LIMIT, PROMPT, advance, context, locked, settings};
use crate::controller::Base;
use crate::tests::support::{BRIEF, empty_image_reply, grounding_reply, image_reply};
use chatbot_features::types::{ImageDownloadResult, JobOutcome};

fn generation() -> Vec<Reply> {
    vec![grounding_reply(1, BRIEF), image_reply()]
}

#[tokio::test]
async fn generated_images_are_delivered_remembered_and_charged() {
    let harness = Harness::new(generation()).await;
    harness.submit(Base::Previous).await;
    assert_eq!(harness.fake().held.load(Ordering::SeqCst), 1);
    assert_eq!(harness.complete().await, Outcome::Success);
    assert_eq!(
        harness.replies(),
        [
            "accepted",
            "mention",
            &format!("remaining {}/{LIMIT}", LIMIT - 1)
        ]
    );
    let images = locked(&harness.fake().images).clone();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].image_data, &b"hello"[..]);
    assert_eq!(images[0].thread_id, "thread-1");
    assert!(images[0].client_request_id.contains(":image:"));
    assert_eq!(
        locked(&harness.fake().finalized).clone(),
        [(PROMPT.to_owned(), "이미지 생성 완료".to_owned())]
    );
    assert!(
        harness
            .controller
            .has_previous_state(&context())
            .await
            .expect("state")
    );
    assert_eq!(harness.used().await, 1);
    assert_eq!(harness.fake().held.load(Ordering::SeqCst), 0);
    harness.close().await;
}

#[tokio::test]
async fn unconfirmed_mentions_leave_time_to_send_the_image() {
    let fake = Fake::default();
    fake.hang_mention.store(true, Ordering::SeqCst);
    let harness = Harness::with(generation(), fake).await;
    harness.submit(Base::Previous).await;
    let (meta, job) = harness.take_job();
    let mut run = (job.run)(meta.clone());
    let mentioned = || locked(&harness.fake().replies).contains(&"mention".to_owned());
    assert!(advance(&mut run, mentioned).await);
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(12)).await;
    tokio::time::resume();
    assert!(
        tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .is_ok(),
        "the image must not wait for the mention confirmation"
    );
    assert_eq!(locked(&harness.fake().images).len(), 1);
    assert_eq!(
        (job.settle)(meta, JobOutcome::Success).await,
        Outcome::Success
    );
    harness.close().await;
}

#[tokio::test]
async fn grounding_failures_are_refunded() {
    let harness = Harness::new(vec![grounding_reply(0, BRIEF)]).await;
    harness.submit(Base::Previous).await;
    assert_eq!(harness.complete().await, Outcome::Success);
    assert_eq!(
        harness.replies(),
        ["accepted", "failed", &format!("remaining {LIMIT}/{LIMIT}")]
    );
    assert_eq!(harness.used().await, 0);
    assert!(locked(&harness.fake().images).is_empty());
    harness.close().await;
}

#[tokio::test]
async fn missing_images_are_charged_and_explained() {
    let harness = Harness::new(vec![grounding_reply(1, BRIEF), empty_image_reply()]).await;
    harness.submit(Base::Previous).await;
    assert_eq!(harness.complete().await, Outcome::Success);
    assert_eq!(
        harness.replies(),
        [
            "accepted",
            "no image",
            &format!("remaining {}/{LIMIT}", LIMIT - 1)
        ]
    );
    assert_eq!(harness.used().await, 1);
    harness.close().await;
}

#[tokio::test]
async fn provider_failures_leave_the_outcome_unknown() {
    let replies = vec![grounding_reply(1, BRIEF), Reply::Full(json(500, "{}"))];
    let harness = Harness::new(replies).await;
    harness.submit(Base::Previous).await;
    assert_eq!(harness.complete().await, Outcome::Unknown);
    assert_eq!(
        harness.replies(),
        [
            "accepted",
            "unknown",
            &format!("remaining {}/{LIMIT}", LIMIT - 1)
        ]
    );
    assert_eq!(harness.used().await, 1);
    harness.close().await;
}

#[tokio::test]
async fn errors_raised_before_the_provider_call_are_refunded() {
    let fake = Fake::default();
    *locked(&fake.upload) = Some(Ok(ImageDownloadResult {
        data: b"GIF89a".to_vec().into(),
        mime_type: "image/gif".to_owned(),
    }));
    let harness = Harness::with(Vec::new(), fake).await;
    let source = ImageSource::url("https://example.invalid/a.gif").expect("source");
    harness.submit(Base::Upload(source)).await;
    assert_eq!(harness.complete().await, Outcome::Success);
    assert_eq!(
        harness.replies(),
        [
            "edit accepted",
            "failed",
            &format!("remaining {LIMIT}/{LIMIT}")
        ]
    );
    assert_eq!(harness.used().await, 0);
    assert!(harness.server.requests().is_empty());
    harness.close().await;
}

#[tokio::test]
async fn rejected_jobs_are_refunded_and_a_redelivery_runs() {
    let harness = Harness::new(generation()).await;
    harness.fake().reject.store(true, Ordering::SeqCst);
    harness.submit(Base::Previous).await;
    let (meta, rejected) = harness.take_job();
    let settled = (rejected.settle)(meta, JobOutcome::Rejected).await;
    assert_eq!(settled, Outcome::Rejected);
    assert_eq!(harness.replies(), ["bot.draw.queue_full"]);
    assert_eq!(harness.used().await, 0);
    assert_eq!(harness.fake().held.load(Ordering::SeqCst), 0);
    harness.fake().reject.store(false, Ordering::SeqCst);
    harness.submit(Base::Previous).await;
    assert_eq!(harness.complete().await, Outcome::Success);
    assert_eq!(harness.used().await, 1);
    assert_eq!(locked(&harness.fake().images).len(), 1);
    harness.close().await;
}

#[tokio::test]
async fn duplicates_of_a_running_draw_report_an_unknown_outcome() {
    let harness = Harness::new(generation()).await;
    harness.submit(Base::Previous).await;
    let (meta, first) = harness.take_job();
    let duplicate = harness.submit(Base::Previous).await;
    assert_eq!(duplicate.reported(), Outcome::Unknown);
    assert!(locked(&harness.fake().jobs).is_empty());
    (first.run)(meta.clone()).await;
    assert_eq!(
        (first.settle)(meta, JobOutcome::Success).await,
        Outcome::Success
    );
    harness.close().await;
}

#[tokio::test]
async fn exhausted_quota_is_explained_before_queueing() {
    let harness = Harness::new(Vec::new()).await;
    for index in 0..LIMIT {
        let mut context = context();
        context.canonical_message_id = format!("seed-{index}");
        let request = chatbot_quota::DrawRequest::new(&context, false, Duration::from_secs(60));
        harness
            .quota
            .reserve_draw(request, None)
            .await
            .expect("seed");
    }
    harness.submit(Base::Previous).await;
    assert_eq!(harness.replies(), [format!("exceeded {LIMIT}/{LIMIT}")]);
    assert!(locked(&harness.fake().jobs).is_empty());
    assert_eq!(harness.fake().held.load(Ordering::SeqCst), 0);
    harness.close().await;
}

#[tokio::test]
async fn redelivered_finished_draws_are_not_repeated() {
    let harness = Harness::new(generation()).await;
    harness.submit(Base::Previous).await;
    assert_eq!(harness.complete().await, Outcome::Success);
    harness.replies();
    harness.submit(Base::Previous).await;
    assert!(locked(&harness.fake().jobs).is_empty());
    assert_eq!(harness.replies(), Vec::<String>::new());
    assert_eq!(locked(&harness.fake().images).len(), 1);
    assert_eq!(harness.used().await, 1);
    assert_eq!(harness.fake().held.load(Ordering::SeqCst), 0);
    harness.close().await;
}

#[tokio::test]
async fn exempt_users_are_never_charged() {
    let mut settings = settings();
    settings.exempt_users.insert(super::USER.to_owned());
    let harness = Harness::configured(generation(), Fake::default(), settings).await;
    harness.submit(Base::Previous).await;
    assert_eq!(harness.complete().await, Outcome::Success);
    assert_eq!(harness.replies(), ["accepted", "mention"]);
    assert_eq!(locked(&harness.fake().images).len(), 1);
    assert_eq!(harness.used().await, 0);
    harness.close().await;
}

async fn run_gemini_command(
    controller: &std::sync::Arc<crate::controller::Controller<Fake>>,
    id: &str,
    base: Base,
) -> Option<Outcome> {
    let mut ctx = context();
    ctx.canonical_message_id = id.to_owned();
    let processing = chatbot_inbox::Processing::default();
    controller
        .handle(
            &processing,
            &ctx,
            crate::controller::Command {
                prompt: PROMPT.to_owned(),
                base,
            },
        )
        .await;
    let (ctx, job) = locked(&controller.runtime.jobs).pop()?;
    (job.run)(ctx.clone()).await;
    Some((job.settle)(ctx, JobOutcome::Success).await)
}

#[tokio::test]
async fn gemini_draw_preserves_quota_enforcement_charging_and_refunds() {
    use chatbot_provider::ai::exchange::fixture::{Reply as StubReply, Stub};

    let ok = StubReply::json(
        200,
        r#"{"candidates":[{"content":{"role":"model","parts":[{"inlineData":{"mimeType":"image/png","data":"aGVsbG8="}}]},"finishReason":"STOP"}],"modelVersion":"gemini-nano-banana-3"}"#,
    );
    let refused = StubReply::json(200, r#"{"candidates":[{"finishReason":"IMAGE_SAFETY"}]}"#);
    let stub = Stub::start(vec![ok, refused]).await;
    let (state, quota, controller) = gemini_draw_controller(&stub.url).await;

    for (id, expected_used) in [("gemini-msg-1", 1), ("gemini-msg-2", 2)] {
        assert_eq!(
            run_gemini_command(&controller, id, Base::Previous).await,
            Some(Outcome::Success)
        );
        assert_eq!(
            quota.snapshot(super::USER).await.expect("snap").used,
            expected_used
        );
    }
    assert_eq!(locked(&controller.runtime.images).len(), 1);
    assert!(
        locked(&controller.runtime.replies)
            .iter()
            .any(|reply| reply == "blocked")
    );
    assert_eq!(
        run_gemini_command(&controller, "gemini-msg-3", Base::Previous).await,
        None
    );
    assert_eq!(stub.captured().len(), 2);
    state.close().await;
}

#[tokio::test]
async fn gemini_draw_refunds_never_sent_and_marks_5xx_unknown() {
    use chatbot_provider::ai::exchange::fixture::{Reply as StubReply, Stub};

    let server_err = StubReply::json(500, r#"{"error":{"code":500,"message":"boom"}}"#);
    let stub = Stub::start(vec![server_err]).await;
    let (state, quota, controller) = gemini_draw_controller(&stub.url).await;
    *locked(&controller.runtime.upload) = Some(Ok(ImageDownloadResult {
        data: b"GIF89a".to_vec().into(),
        mime_type: "image/gif".to_owned(),
    }));
    let source = ImageSource::url("https://example.invalid/a.gif").expect("source");

    assert_eq!(
        run_gemini_command(&controller, "gemini-refund-1", Base::Upload(source)).await,
        Some(Outcome::Success)
    );
    assert_eq!(quota.snapshot(super::USER).await.expect("snap").used, 0);
    assert!(stub.captured().is_empty());

    assert_eq!(
        run_gemini_command(&controller, "gemini-unknown-1", Base::Previous).await,
        Some(Outcome::Unknown)
    );
    assert_eq!(quota.snapshot(super::USER).await.expect("snap").used, 1);
    assert_eq!(stub.captured().len(), 1);
    state.close().await;
}

fn gemini_creator(url: &str) -> std::sync::Arc<crate::creator::Creator> {
    use std::sync::Arc;
    use std::time::Duration;

    use chatbot_provider::ai::exchange::fixture::{http, policy};
    use chatbot_vertexai::{Client, GeminiSettings, ImageThinkingLevel};

    use crate::creator::{Creator, ImageSettings};

    let client = Arc::new(
        Client::gemini(
            GeminiSettings {
                base_url: url,
                api_key: "test-gemini-key",
                model: "gemini-nano-banana-3",
                thinking_level: "low",
            },
            http(),
            policy(1, None),
        )
        .expect("gemini client"),
    );
    Arc::new(Creator::gemini(
        client,
        ImageSettings {
            model: "gemini-nano-banana-3".to_owned(),
            edit_model: "gemini-nano-banana-3".to_owned(),
            size: "2K".to_owned(),
            aspect_ratio: String::new(),
            thinking_level: ImageThinkingLevel::Medium,
            quality: "high".to_owned(),
            moderation: "low".to_owned(),
            grounding_timeout: Duration::from_secs(5),
        },
    ))
}

async fn gemini_draw_controller(
    url: &str,
) -> (
    chatbot_state::testsupport::TempState,
    std::sync::Arc<chatbot_quota::Enforcer>,
    std::sync::Arc<crate::controller::Controller<Fake>>,
) {
    use std::sync::Arc;

    use chatbot_observability::Metrics;
    use chatbot_quota::Enforcer;
    use chatbot_session::messages::Catalog;
    use chatbot_session::prompt::Store;
    use chatbot_state::testsupport::{TempState, guard};

    use crate::controller::{Controller, Parts};
    use crate::state::StateStore;

    let state = TempState::open().await;
    let quota = Arc::new(Enforcer::new(Arc::clone(&state.db), 2));
    let messages = "bot:\n  draw:\n    accepted: accepted\n    edit_accepted: edit accepted\n    failed: failed\n    no_image: no image\n    outcome_unknown: unknown\n    quota_remaining: \"remaining {Remaining}/{Limit}\"\n    quota_exceeded: \"exceeded {Used}/{Limit}\"\n    quota_unavailable: quota unavailable\n    usage: usage\n  image:\n    download_failed: download failed\n  errors:\n    safety_blocked: blocked\n";
    let prompts =
        "image_generation:\n  system: \"Draw.\"\n  edit_refresh_user: \"{previous}{latest}\"\n";
    let parts = Parts {
        creator: gemini_creator(url),
        states: StateStore::new(Arc::clone(&state.db)),
        quota: Arc::clone(&quota),
        prompts: Arc::new(Store::from_yaml(prompts).expect("prompts")),
        guard: guard(true, None),
        messages: Arc::new(Catalog::from_yaml(messages).expect("messages")),
        metrics: Arc::new(Metrics::default()),
    };
    let controller =
        Arc::new(Controller::new(parts, settings(), Fake::default()).expect("controller"));
    (state, quota, controller)
}
