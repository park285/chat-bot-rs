use chatbot_features::types::MessageContext;
use chatbot_media::ImageSource;
use chatbot_platform::digest::log_ref;
use chatbot_state::testsupport::logs::Logs;
use std::assert_matches;

use super::support::{Harness, USER, context};
use crate::image::Origin;
use crate::image::observed::ObservedError;

const IMAGE_URL: &str = "https://dn.kakaocdn.net/privacy-sentinel.jpg";

fn sentinel_context(prefix: &str) -> MessageContext {
    MessageContext {
        room_id: format!("{prefix}-room-sentinel"),
        thread_id: format!("{prefix}-thread-sentinel"),
        chat_log_id: format!("{prefix}-message-sentinel"),
        user_id: format!("{prefix}-user-sentinel"),
        observed_thread_id: format!("{prefix}-thread-sentinel"),
        ..MessageContext::default()
    }
}

fn assert_redacted(logs: &Logs, event: &str, context: &MessageContext) {
    assert_eq!(logs.count(event), 1, "{event} must be logged once");
    for (name, raw) in [
        ("room_ref", &context.room_id),
        ("thread_id_ref", &context.thread_id),
        ("chat_log_id_ref", &context.chat_log_id),
        ("user_id_ref", &context.user_id),
    ] {
        assert_eq!(logs.field(event, name), log_ref(raw));
    }
    logs.assert_absent(&[
        &context.room_id,
        &context.thread_id,
        &context.chat_log_id,
        &context.user_id,
        IMAGE_URL,
    ]);
}

#[tokio::test]
async fn store_failures_are_logged_with_references_only() {
    let (logs, _guard) = Logs::capture();
    let harness = Harness::new().await;
    harness
        .state
        .exec("DROP TABLE observed_image_context", Vec::new())
        .await
        .expect("drop observed table");
    let context = sentinel_context("store");
    let sources = [ImageSource::url(IMAGE_URL).expect("url")];
    let stored = harness.controller.remember(&context, &sources).await;
    assert_matches!(stored, Err(ObservedError::Sql(..)));
    assert_redacted(&logs, "observed_image_store_failed", &context);
    harness.close().await;
}

#[tokio::test]
async fn lookup_failures_notify_and_log_references_only() {
    let (logs, _guard) = Logs::capture();
    let harness = Harness::new().await;
    let root = MessageContext {
        chat_log_id: "lookup-thread-sentinel".to_owned(),
        ..sentinel_context("lookup")
    };
    let sources = [ImageSource::url(IMAGE_URL).expect("url")];
    harness
        .controller
        .remember(&root, &sources)
        .await
        .expect("remember");
    harness
        .state
        .exec(
            "UPDATE observed_image_context SET payload = x'00'",
            Vec::new(),
        )
        .await
        .expect("corrupt observed row");
    let context = sentinel_context("lookup");
    assert!(
        harness
            .handle(&context, "!질문 이거 뭐야", Origin::Observed)
            .await
    );
    assert_eq!(harness.replies(), ["bot.image.download_failed"]);
    assert_redacted(&logs, "observed_image_lookup_failed", &context);
    harness.close().await;
}

#[tokio::test]
async fn anchorless_messages_are_not_remembered_or_logged() {
    let (logs, _guard) = Logs::capture();
    let harness = Harness::new().await;
    let sources = [ImageSource::url(IMAGE_URL).expect("url")];
    let stored = harness.controller.remember(&context(USER), &sources).await;
    assert_matches!(stored, Err(ObservedError::AnchorKey));
    assert!(
        harness
            .controller
            .remember(&context(USER), &[])
            .await
            .is_ok()
    );
    assert_eq!(logs.messages(), Vec::<String>::new());
    assert!(
        !harness
            .handle(&context(USER), "!질문 이거 뭐야", Origin::Observed)
            .await
    );
    harness.close().await;
}

#[tokio::test]
async fn unavailable_reference_logs_bounded_metadata() {
    let (logs, _guard) = Logs::capture();
    let harness = Harness::new().await;
    let meta = MessageContext {
        thread_scope: 3,
        ..context(USER)
    };
    let origin = Origin::Unavailable {
        message_type: "26",
        attachment_present: false,
    };
    assert!(harness.handle(&meta, "!그림 upscale", origin).await);
    let event = "referenced_image_unavailable";
    assert_eq!(logs.count(event), 1);
    assert_eq!(logs.field(event, "room_ref"), log_ref(&meta.room_id));
    assert_eq!(logs.field(event, "user_id"), log_ref(USER));
    assert_eq!(logs.field(event, "type"), "26");
    assert_eq!(logs.field(event, "thread_scope"), "3");
    assert_eq!(logs.field(event, "attachment_present"), "false");
    logs.assert_absent(&[&meta.room_id, USER]);
    harness.close().await;
}
