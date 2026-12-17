use chatbot_commands::image::{Commands as _, Runtime as _};
use chatbot_features::draw::{self, Base, Creator, ImageSettings, ImageState};
use chatbot_features::media::{DownloadError, UrlError};
use chatbot_features::media::{DownloadLimit, ImageSource, MediaRef, MediaRefParts};
use chatbot_features::types::{GuardReporter as _, ImageDownloadResult, QueueNotifier as _};
use chatbot_features::types::{IncomingMessage, JobOutcome, MessageContext};
use chatbot_provider::openaicompat::fixture::{self as provider, Reply, Server};
use chatbot_state::inbox::{Dispatcher, Job, ProcessingTiming};
use chatbot_state::inbox::{Outcome, Processing};
use chatbot_state::testsupport::logs::Logs;
use iris_client::webhook::MESSAGE_TYPE_REPLY;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use chatbot_platform::errorchain::Chain;
use chatbot_platform::promptguard::CheckError;

use super::fixture::{ANSWER, Fixture, ROOM, Setup, gif, message, photo};
use crate::access::AccessLists;
use crate::command::CommandStage;
use crate::images::{Attachment, parse_off_runtime};
use crate::scope::Attribution;

async fn started() -> Fixture {
    Fixture::start(Setup::default()).await
}

fn text(key: &str) -> String {
    super::catalog().get(key, &[])
}

fn in_thread(message: IncomingMessage, thread: &str) -> IncomingMessage {
    IncomingMessage {
        thread_id: thread.to_owned(),
        thread_scope: 2,
        ..message
    }
}

fn by(user: &str, message: IncomingMessage) -> IncomingMessage {
    IncomingMessage {
        user_id: user.to_owned(),
        ..message
    }
}

async fn asked(fixture: &Fixture, message: IncomingMessage) -> String {
    let before = fixture.requests().len();
    let answered = fixture.bodies().len();
    fixture
        .service
        .handle_incoming(&Processing::default(), message)
        .await;
    fixture
        .until(|fixture| fixture.requests().len() > before && fixture.bodies().len() > answered)
        .await;
    let chunk = fixture.iris.chunks().pop().expect("an image was fetched");
    chunk.chat_log_id().to_owned()
}

#[tokio::test]
async fn an_attached_photo_question_is_answered_through_the_whole_service() {
    let fixture = started().await;
    let source = asked(&fixture, photo("101", "!질문 이 사진 설명해줘")).await;
    assert_eq!(source, "1010");
    let request = fixture.requests().pop().expect("generation request");
    assert_eq!(request.model.as_deref(), Some(super::fixture::IMAGE_MODEL));
    assert_eq!(request.input_images.len(), 1);
    assert_eq!(request.input_images[0].data, gif(101));
    assert!(fixture.bodies().iter().any(|body| body.contains(ANSWER)));
    assert_eq!(
        super::counter(&fixture.metrics, "chat_bot_bot_ask_accepted_total"),
        1
    );
    fixture.close().await;
}

#[tokio::test]
async fn attached_then_referenced_then_observed_images_are_chosen_in_that_order() {
    let fixture = started().await;
    let plain = by("7001", photo("201", ""));
    fixture
        .service
        .handle_incoming(&Processing::default(), plain)
        .await;
    assert_eq!(fixture.requests().len(), 0);
    assert_eq!(
        super::counter(&fixture.metrics, "chat_bot_bot_ignored_total"),
        0
    );
    let observed = by("7002", in_thread(message("202", "!질문 이거 뭐야"), "2010"));
    assert_eq!(asked(&fixture, observed).await, "2010");
    let reply = IncomingMessage {
        message_type: MESSAGE_TYPE_REPLY.to_owned(),
        attachment: r#"{"src_type":"2","srcLogId":"301","src_media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#.to_owned(),
        ..by("7003", in_thread(message("203", "!질문 이건 뭐야"), "2010"))
    };
    let (logs, guard) = Logs::capture();
    assert_eq!(asked(&fixture, reply).await, "2030");
    drop(guard);
    assert_eq!(logs.count("referenced_context_grounding"), 1);
    let referenced = fixture.iris.chunks().pop().expect("referenced fetch");
    assert_eq!(
        (referenced.kind().as_str(), referenced.message_id()),
        ("2", "message-203")
    );
    let attached = by("7004", in_thread(photo("204", "!질문 둘 다 봐줘"), "2010"));
    assert_eq!(asked(&fixture, attached).await, "2040");
    fixture.close().await;
}

#[tokio::test]
async fn image_commands_without_an_image_answer_with_the_usage_notice() {
    let fixture = started().await;
    for (id, command) in [("501", "!질문 이미지 고양이 설명"), ("502", "!질문 이미지")]
    {
        fixture
            .service
            .handle_incoming(&Processing::default(), message(id, command))
            .await;
    }
    let usage = text("bot.image.usage");
    assert_eq!(fixture.bodies(), vec![usage.clone(), usage]);
    assert_eq!(fixture.requests().len(), 0);
    fixture.close().await;
}

#[tokio::test]
async fn a_banned_users_photo_is_still_remembered_for_the_thread() {
    let none: [&str; 0] = [];
    let fixture = Fixture::start(Setup {
        access: AccessLists::new(&["666"], &none, &none, &none),
        ..Setup::default()
    })
    .await;
    let banned = by("666", photo("601", "!질문 이거"));
    fixture
        .service
        .handle_incoming(&Processing::default(), banned)
        .await;
    assert_eq!(
        super::counter(&fixture.metrics, "chat_bot_bot_ignored_total"),
        1
    );
    assert_eq!(fixture.iris.chunks().len(), 0);
    let follow = in_thread(message("602", "!질문 아까 사진 뭐야"), "6010");
    assert_eq!(asked(&fixture, follow).await, "6010");
    let chunk = &fixture.iris.chunks()[0];
    assert_eq!(chunk.message_id(), "message-601");
    assert_eq!(fixture.iris.chunks().len(), 1);
    assert_eq!(fixture.requests().len(), 1);
    assert_eq!(fixture.bodies().len(), 1);
    fixture.close().await;
}

async fn observer_outcome(fixture: &Fixture, message: &IncomingMessage) -> Outcome {
    let processing = Processing::default();
    Attribution::Message(processing.clone())
        .scope(fixture.service.observe_observer(message))
        .await;
    processing.reported()
}

#[tokio::test]
async fn observer_messages_remember_images_and_report_broken_markers() {
    let fixture = started().await;
    let broken = IncomingMessage {
        attachment: r#"{"media":{"version":1,"type":"27","count":1,"items":[{"index":0}]}}"#
            .to_owned(),
        ..photo("701", "")
    };
    assert_eq!(
        observer_outcome(&fixture, &broken).await,
        Outcome::Permanent
    );
    let anchorless = IncomingMessage {
        chat_log_id: String::new(),
        ..photo("702", "")
    };
    assert_eq!(
        observer_outcome(&fixture, &anchorless).await,
        Outcome::Permanent
    );
    assert_eq!(
        observer_outcome(&fixture, &photo("703", "")).await,
        Outcome::Success
    );
    assert_eq!(fixture.requests().len(), 0);
    let follow = in_thread(message("704", "!질문 이 사진은?"), "7030");
    assert_eq!(asked(&fixture, follow).await, "7030");
    fixture.close().await;
}

fn context(id: &str) -> MessageContext {
    MessageContext::from_incoming(&message(id, "!질문 이미지 고양이"))
}

#[tokio::test]
async fn command_settlement_uses_the_recorded_stage_and_timeout_notice() {
    let fixture = started().await;
    let handle = &fixture.service.handle;
    let meta = context("801");
    let settle = |outcome| {
        Attribution::Job(CommandStage::default())
            .scope(handle.settle_command(&meta, "image", outcome))
    };
    assert_eq!(settle(JobOutcome::Success).await, Outcome::Success);
    assert_eq!(settle(JobOutcome::Timeout).await, Outcome::Permanent);
    assert_eq!(fixture.bodies(), vec![text("bot.errors.generation_failed")]);
    let stage = CommandStage::default();
    stage.mark_side_effect();
    let unknown = Attribution::Job(stage)
        .scope(handle.settle_command(&meta, "image", JobOutcome::Timeout))
        .await;
    assert_eq!(unknown, Outcome::Unknown);
    assert_eq!(settle(JobOutcome::Rejected).await, Outcome::Rejected);
    assert_eq!(
        super::counter(&fixture.metrics, "chat_bot_command_queue_full_total"),
        1
    );
    fixture.close().await;
}

#[tokio::test]
async fn runtime_notices_reach_the_room_and_draw_falls_back_without_a_controller() {
    let fixture = started().await;
    let handle = &fixture.service.handle;
    let meta = context("811");
    handle
        .notify_queue_full(
            &meta,
            "bot.errors.queue_full",
            "send_image_queue_full_message_failed",
        )
        .await;
    assert!(matches!(
        fixture
            .service
            .controllers
            .generation
            .has_previous_draw(&meta)
            .await,
        Ok(false)
    ));
    let command = draw::Command {
        prompt: "고양이".to_owned(),
        base: Base::Previous,
    };
    fixture
        .service
        .controllers
        .generation
        .draw(&Processing::default(), &meta, command)
        .await;
    assert_eq!(
        fixture.bodies(),
        vec![text("bot.errors.queue_full"), text("bot.draw.unavailable")]
    );
    let refused = handle
        .download_image("http://127.0.0.1/cat.png", DownloadLimit::DEFAULT)
        .await;
    assert!(matches!(
        refused,
        Err(DownloadError::Url(UrlError::NotHttps))
    ));
    let resolved = chatbot_commands::image::Runtime::resolve_session(handle, &meta)
        .await
        .expect("question session resolves");
    assert_ne!(resolved.active_session_id, "");
    fixture.close().await;
}

fn capability(kind: &str, index: i64, count: i64) -> ImageSource {
    ImageSource::capability(
        MediaRef::new(MediaRefParts {
            version: 1,
            message_id: "message-901".to_owned(),
            source_generation_id: 3,
            raw_source_log_id: 2,
            source_log_id: 901,
            chat_id: ROOM.to_owned(),
            chat_log_id: "9010".to_owned(),
            kind: kind.to_owned(),
            media_index: index,
            media_count: count,
        })
        .expect("media ref"),
    )
}

#[tokio::test]
async fn draw_bases_from_media_capabilities_load_through_the_broker() {
    let fixture = started().await;
    let handle = &fixture.service.handle;
    let meta = context("901");
    for kind in ["2", "18", "27"] {
        let loaded = draw::Runtime::load_image(handle, &meta, &capability(kind, 0, 1))
            .await
            .expect("capability loads");
        assert_eq!(loaded.data, gif(101));
        assert_eq!(loaded.mime_type, "image/gif");
    }
    let partial = draw::Runtime::load_image(handle, &meta, &capability("27", 0, 2))
        .await
        .expect_err("one item of a two-photo set is not a whole source set");
    assert!(
        Chain(&partial)
            .to_string()
            .starts_with("validate draw image source: ")
    );
    let kinds: Vec<String> = fixture
        .iris
        .chunks()
        .into_iter()
        .map(|chunk| chunk.kind().to_string())
        .collect();
    assert_eq!(kinds, ["2", "18", "27"]);
    fixture.close().await;
}

#[tokio::test]
async fn observed_lookups_ignore_other_rooms() {
    let fixture = started().await;
    let stored = photo("951", "");
    fixture
        .service
        .handle_incoming(&Processing::default(), stored)
        .await;
    let elsewhere = IncomingMessage {
        room_id: "506".to_owned(),
        ..in_thread(message("952", "!질문 이 사진 뭐야"), "9510")
    };
    fixture
        .service
        .handle_incoming(&Processing::default(), elsewhere)
        .await;
    assert_eq!(fixture.requests().len(), 0);
    assert_eq!(
        fixture.bodies(),
        vec![text("bot.errors.thread_reference_unavailable")]
    );
    fixture.close().await;
}

#[tokio::test]
async fn guard_failures_go_through_the_shared_escalation() {
    let fixture = started().await;
    let meta = context("821");
    fixture
        .service
        .handle
        .guard_failure(&meta, &CheckError::GuardUnavailable)
        .await;
    assert_eq!(fixture.bodies(), vec![text("bot.errors.template_failed")]);
    fixture.close().await;
}

fn image_settings() -> ImageSettings {
    ImageSettings {
        model: "image-model".to_owned(),
        edit_model: "image-edit-model".to_owned(),
        size: "1024x1536".to_owned(),
        aspect_ratio: String::new(),
        thinking_level: chatbot_provider::vertexai::ImageThinkingLevel::Medium,
        quality: "high".to_owned(),
        moderation: "low".to_owned(),
        grounding_timeout: Duration::from_secs(5),
    }
}

fn generated_image() -> Reply {
    let item =
        r#"{"type":"image_generation_call","status":"completed","result":"R0lGODlhAQABAAAAACw="}"#;
    let done = format!(r#"{{"type":"response.output_item.done","item":{item}}}"#);
    let completed = format!(
        r#"{{"type":"response.completed","response":{{"id":"r","status":"completed","model":"image-model","output":[{item}]}}}}"#
    );
    Reply::Full(provider::stream(&provider::events(&[
        ("response.output_item.done", &done),
        ("response.completed", &completed),
    ])))
}

async fn drawing() -> (Fixture, Server) {
    let provider::Fixture { server, client, .. } =
        provider::Fixture::new(provider::policy(1, None), vec![generated_image()]).await;
    let client = Arc::new(client);
    let creator = Creator::new(Arc::clone(&client), client, image_settings());
    let mut options = super::fixture::options();
    options.draw.enabled = true;
    let setup = Setup {
        options,
        creator: Some(creator),
        ..Setup::default()
    };
    (Fixture::start(setup).await, server)
}

#[tokio::test]
async fn draws_and_previous_draw_lookups_reach_the_draw_controller() {
    let (fixture, server) = drawing().await;
    let commands = &fixture.service.controllers.generation;
    let meta = MessageContext {
        thread_id: "8310".to_owned(),
        thread_scope: 2,
        ..context("831")
    };
    assert!(matches!(commands.has_previous_draw(&meta).await, Ok(false)));
    let state = ImageState {
        prompt: "고양이".to_owned(),
        image: ImageDownloadResult {
            data: gif(7).into(),
            mime_type: "image/gif".to_owned(),
        },
        edit_count: 0,
        stored_at: SystemTime::now(),
    };
    draw::StateStore::new(Arc::clone(&fixture.state.db))
        .store(state, &meta)
        .await
        .expect("previous draw stored");
    assert!(matches!(commands.has_previous_draw(&meta).await, Ok(true)));
    let fresh = context("832");
    let command = draw::Command {
        prompt: "보라색 고양이".to_owned(),
        base: Base::Previous,
    };
    commands.draw(&Processing::default(), &fresh, command).await;
    fixture
        .until(|fixture| {
            server.seen() > 0 && fixture.iris.sent().iter().any(|sent| sent.kind != "text")
        })
        .await;
    assert!(!fixture.bodies().contains(&text("bot.draw.unavailable")));
    fixture.close().await;
}

fn webhook(id: &str, fields: &str) -> Job {
    let body = format!(
        r#"{{"messageId":"message-{id}","sourceLogId":{id},"rawSourceLogId":2,"sourceGenerationId":3,"room":"505","sender":"보낸이","chatLogId":"{id}0","roomType":"DirectChat",{fields}}}"#
    );
    Job {
        message: iris_client::webhook::decode_message(body.as_bytes()).expect("webhook body"),
        message_id: format!("canonical-{id}"),
        timing: ProcessingTiming {
            admitted_at: SystemTime::UNIX_EPOCH,
            started_at: SystemTime::UNIX_EPOCH,
        },
        processing: Processing::default(),
    }
}

#[tokio::test]
async fn observer_route_jobs_remember_photos_for_later_primary_questions() {
    let fixture = started().await;
    let attachment = serde_json::to_string(
        r#"{"media":{"version":1,"type":"2","count":1,"items":[{"index":0}]}}"#,
    )
    .expect("attachment text");
    let observed = webhook(
        "41",
        &format!(
            r#""route":"chatbotrs-observer","userId":"7001","text":"","type":"2","attachment":{attachment}"#
        ),
    );
    let processing = observed.processing.clone();
    Box::pin(Dispatcher::dispatch(&fixture.service, observed)).await;
    assert_eq!(processing.reported(), Outcome::Success);
    assert_eq!(fixture.iris.chunks().len(), 0);
    let question = webhook(
        "42",
        r#""route":"chatbotrs","userId":"12345","text":"!질문 이 사진 뭐야","type":"1","threadId":"410","threadScope":2"#,
    );
    Box::pin(Dispatcher::dispatch(&fixture.service, question)).await;
    fixture
        .until(|fixture| fixture.bodies().iter().any(|body| body.contains(ANSWER)))
        .await;
    let fetched: Vec<String> = fixture
        .iris
        .chunks()
        .into_iter()
        .map(|chunk| chunk.chat_log_id().to_owned())
        .collect();
    assert_eq!(fetched, ["410"]);
    fixture.close().await;
}

#[tokio::test]
async fn oversized_attachments_parse_off_the_runtime_within_budget() {
    let nested = "[".repeat(1 << 20);
    let items: Vec<String> = (0..50_000)
        .map(|index| format!(r#"{{"index":{index}}}"#))
        .collect();
    let crowded = format!(
        r#"{{"media":{{"version":1,"type":"27","count":50000,"items":[{}]}}}}"#,
        items.join(",")
    );
    let referenced = format!(
        r#"{{"src_type":"27","srcLogId":"303","src_images":[{}]}}"#,
        vec![r#""https://example.invalid/a.jpg""#; 50_000].join(",")
    );
    for (kind, attachment) in [("2", nested), ("27", crowded), ("26", referenced)] {
        let message = IncomingMessage {
            message_type: kind.to_owned(),
            attachment,
            ..message("991", "!질문 이거 뭐야")
        };
        let started = std::time::Instant::now();
        let parsed = parse_off_runtime(&message, Attachment::parse)
            .await
            .expect("parse attachment");
        assert!(started.elapsed() < Duration::from_secs(10), "{kind}");
        drop(parsed);
    }
}
