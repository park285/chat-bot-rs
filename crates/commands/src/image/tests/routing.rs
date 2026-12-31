use std::assert_matches;
use std::sync::atomic::Ordering;

use chatbot_draw::Base;
use chatbot_features::types::{JobOutcome, LockScope, MessageContext};
use chatbot_inbox::Outcome;
use chatbot_media::ImageSource;

use super::support::{
    ALREADY_PROCESSING, BLOCKED, DEFAULT_IMAGE, DEFAULT_MIME, Fake, Gallery, Harness, Previous,
    SAFETY_BLOCKED, USER, context, locked, source,
};
use crate::answer::{ImagePreparation, PreparedImage};
use crate::image::{Origin, QUEUE_FULL_KEY};

const ASK: &str = "!질문 이 사진 설명해줘";
const ASK_IMAGE: &str = "!질문 사진 이 사진 설명해줘";
const DRAW: &str = "!그림 귀여운 고양이";
const IMAGE_URL: &str = "https://example.test/image.jpg";

fn url(raw: &str) -> ImageSource {
    ImageSource::url(raw).expect("url source")
}

fn ready(data: &[u8], mime: &str) -> ImagePreparation {
    ImagePreparation::Ready(vec![PreparedImage {
        data: data.to_vec(),
        mime_type: mime.to_owned(),
    }])
}

#[tokio::test]
async fn usage_replies_follow_the_user_gate() {
    let harness = Harness::new().await;
    harness.controller.ask_without_image(&context(USER)).await;
    harness.controller.ask_without_image(&context("")).await;
    harness.controller.tip(&context("")).await;
    assert_eq!(harness.replies(), ["bot.image.usage", "bot.image.usage"]);
    assert_eq!(harness.ignored(), 1);
    assert_eq!(harness.accepted(), 0);
    assert_eq!(
        locked(&harness.fake().failure_logs).as_slice(),
        ["send_image_usage_message_failed"; 2]
    );
    harness.close().await;
}

#[tokio::test]
async fn attached_questions_answer_with_the_message_identity() {
    for text in [ASK, ASK_IMAGE] {
        let harness = Harness::new().await;
        let meta = MessageContext {
            canonical_message_id: "message:attached".to_owned(),
            sender_name: "홍길동".to_owned(),
            ..context(USER)
        };
        let sources = [url(IMAGE_URL)];
        assert!(
            harness
                .handle(&meta, text, Origin::Attached(&sources))
                .await
        );
        assert_eq!(harness.accepted(), 1);
        harness.drain().await;
        let asks = harness.asks();
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].prompt, "이 사진 설명해줘");
        assert_eq!(asks[0].context.canonical_message_id, "message:attached");
        assert_eq!(asks[0].context.sender_name, "홍길동");
        assert_eq!(asks[0].prepared, ready(DEFAULT_IMAGE, DEFAULT_MIME));
        assert_eq!(
            locked(&harness.fake().settled).as_slice(),
            [JobOutcome::Success]
        );
        harness.close().await;
    }
}

#[tokio::test]
async fn resolved_session_reaches_the_answer() {
    let fake = Fake::default();
    *locked(&fake.session) = Some("SID-IMAGE".to_owned());
    let harness = Harness::with(Gallery::images(1), fake).await;
    let sources = [url(IMAGE_URL)];
    assert!(
        harness
            .handle(&context(USER), ASK, Origin::Attached(&sources))
            .await
    );
    harness.drain().await;
    let asked = &harness.asks()[0];
    assert_eq!(asked.context.active_session_id, "SID-IMAGE");
    assert!(asked.deadline > tokio::time::Instant::now() + std::time::Duration::from_secs(60));
    harness.close().await;
}

#[tokio::test]
async fn unresolved_sessions_consume_without_work() {
    let fake = Fake::default();
    fake.unresolved.store(true, Ordering::SeqCst);
    let harness = Harness::with(Gallery::images(1), fake).await;
    let sources = [url(IMAGE_URL)];
    assert!(
        harness
            .handle(&context(USER), ASK, Origin::Attached(&sources))
            .await
    );
    assert_eq!(harness.take_jobs().len(), 0);
    assert_eq!(harness.replies(), Vec::<String>::new());
    assert_eq!(harness.accepted(), 0);
    harness.close().await;
}

#[tokio::test]
async fn commands_without_an_image_intent_are_declined() {
    let harness = Harness::new().await;
    let sources = [url(IMAGE_URL)];
    for text in ["안녕", "!질문", "!질문 사진", "!그림", "!프로필 홍길동"] {
        for origin in [
            Origin::Attached(&sources),
            Origin::Referenced {
                sources: &sources,
                thread: true,
            },
            Origin::Unavailable {
                message_type: "26",
                attachment_present: false,
            },
            Origin::Observed,
        ] {
            assert!(
                !harness.handle(&context(USER), text, origin).await,
                "{text}"
            );
        }
    }
    assert_eq!(harness.replies(), Vec::<String>::new());
    assert_eq!(harness.ignored(), 0);
    harness.close().await;
}

#[tokio::test]
async fn anonymous_questions_are_consumed_and_ignored() {
    let harness = Harness::new().await;
    let sources = [url(IMAGE_URL)];
    let anonymous = MessageContext {
        user_id: " ".to_owned(),
        ..context(USER)
    };
    assert!(
        harness
            .handle(&anonymous, ASK, Origin::Attached(&sources))
            .await
    );
    assert_eq!(harness.ignored(), 1);
    assert_eq!(harness.replies(), Vec::<String>::new());
    assert_eq!(harness.take_jobs().len(), 0);
    harness.close().await;
}

#[tokio::test]
async fn draw_sources_map_to_the_draw_base() {
    let harness = Harness::new().await;
    let sources = [url(IMAGE_URL)];
    let origins = [
        Origin::Attached(&sources),
        Origin::Referenced {
            sources: &sources,
            thread: false,
        },
        Origin::Referenced {
            sources: &sources,
            thread: true,
        },
    ];
    for origin in origins {
        assert!(harness.handle(&context(USER), DRAW, origin).await);
    }
    let bases: Vec<Base> = harness
        .draws()
        .into_iter()
        .map(|(_, command)| command.base)
        .collect();
    assert_eq!(
        bases,
        [
            Base::Upload(url(IMAGE_URL)),
            Base::Upload(url(IMAGE_URL)),
            Base::Reference(url(IMAGE_URL)),
        ]
    );
    assert!(
        harness
            .draws()
            .iter()
            .all(|(_, command)| command.prompt == "귀여운 고양이")
    );
    assert_eq!(harness.accepted(), 0);
    assert_eq!(locked(&harness.fake().downloads).len(), 0);
    harness.close().await;
}

#[tokio::test]
async fn multiple_referenced_images_refuse_to_draw() {
    let harness = Harness::new().await;
    let sources = [
        url("https://example.test/a.jpg"),
        url("https://example.test/b.jpg"),
    ];
    let origin = Origin::Referenced {
        sources: &sources,
        thread: false,
    };
    assert!(harness.handle(&context(USER), DRAW, origin).await);
    assert!(harness.handle(&context(""), DRAW, origin).await);
    assert_eq!(
        harness.replies(),
        ["bot.draw.multiple_references_unsupported"]
    );
    assert_eq!(harness.ignored(), 1);
    assert_eq!(harness.draws().len(), 0);
    harness.close().await;
}

#[tokio::test]
async fn attached_multi_image_draws_are_unavailable() {
    let harness = Harness::new().await;
    let sources: Vec<ImageSource> = ["multi:0/2", "multi:1/2"]
        .into_iter()
        .filter_map(source)
        .collect();
    assert!(
        harness
            .handle(&context(USER), DRAW, Origin::Attached(&sources))
            .await
    );
    assert!(
        harness
            .handle(&context(USER), ASK, Origin::Attached(&[]))
            .await
    );
    assert_eq!(harness.replies(), ["bot.image.download_failed"; 2]);
    assert_eq!(
        locked(&harness.fake().failure_logs).as_slice(),
        ["send_image_download_failure_message_failed"; 2]
    );
    harness.close().await;
}

#[tokio::test]
async fn queue_rejection_sends_the_queue_full_notice() {
    let fake = Fake::default();
    fake.reject.store(true, Ordering::SeqCst);
    let harness = Harness::with(Gallery::images(1), fake).await;
    let sources = [url(IMAGE_URL)];
    assert!(
        harness
            .handle(&context(USER), ASK, Origin::Attached(&sources))
            .await
    );
    assert_eq!(harness.replies(), [QUEUE_FULL_KEY]);
    assert_eq!(harness.accepted(), 0);
    assert_eq!(locked(&harness.fake().held).len(), 0);
    harness.close().await;
}

#[tokio::test]
async fn lock_contention_skips_the_answer() {
    for scope in [LockScope::Ask, LockScope::Image] {
        let fake = Fake::default();
        locked(&fake.busy).insert(scope);
        let harness = Harness::with(Gallery::images(1), fake).await;
        let sources = [url(IMAGE_URL)];
        assert!(
            harness
                .handle(&context(USER), ASK, Origin::Attached(&sources))
                .await
        );
        assert_eq!(harness.replies(), [ALREADY_PROCESSING]);
        assert_eq!(harness.take_jobs().len(), 0);
        assert_eq!(locked(&harness.fake().held).len(), 0);
        harness.close().await;
    }
}

#[tokio::test]
async fn queued_image_job_holds_both_locks_until_settled() {
    let harness = Harness::new().await;
    let first = [url("https://example.test/first.png")];
    let second = [url("https://example.test/second.png")];
    assert!(
        harness
            .handle(&context(USER), ASK, Origin::Attached(&first))
            .await
    );
    assert_eq!(locked(&harness.fake().held).len(), 2);
    assert!(
        harness
            .handle(&context(USER), ASK, Origin::Attached(&second))
            .await
    );
    assert_eq!(harness.replies(), [ALREADY_PROCESSING]);
    assert_eq!(harness.drain().await, [Outcome::Success]);
    assert_eq!(locked(&harness.fake().held).len(), 0);
    assert_eq!(harness.asks().len(), 1);
    harness.close().await;
}

#[tokio::test]
async fn interrupted_jobs_settle_through_the_runtime_and_release_locks() {
    let harness = Harness::new().await;
    let sources = [url(IMAGE_URL)];
    assert!(
        harness
            .handle(&context(USER), ASK, Origin::Attached(&sources))
            .await
    );
    let (meta, job) = harness.take_jobs().pop().expect("queued job");
    assert_eq!(job.kind, "image");
    assert_eq!(
        (job.settle)(meta, JobOutcome::Timeout).await,
        Outcome::Timeout
    );
    assert_eq!(
        locked(&harness.fake().settled).as_slice(),
        [JobOutcome::Timeout]
    );
    assert_eq!(locked(&harness.fake().held).len(), 0);
    assert_eq!(harness.asks().len(), 0);
    harness.close().await;
}

#[tokio::test]
async fn unavailable_references_reply_by_intent() {
    let harness = Harness::new().await;
    let unavailable = Origin::Unavailable {
        message_type: "26",
        attachment_present: false,
    };
    assert!(harness.handle(&context(USER), DRAW, unavailable).await);
    assert!(harness.handle(&context(USER), ASK, unavailable).await);
    assert!(harness.handle(&context(""), DRAW, unavailable).await);
    let referenced = Origin::Referenced {
        sources: &[],
        thread: false,
    };
    assert!(harness.handle(&context(USER), ASK, referenced).await);
    assert_eq!(
        harness.replies(),
        [
            "bot.draw.reference_unavailable",
            "bot.image.reference_unavailable",
            "bot.image.reference_unavailable",
        ]
    );
    assert_eq!(harness.ignored(), 1);
    assert_eq!(harness.draws().len(), 0);
    harness.close().await;
}

#[tokio::test]
async fn observed_draws_reuse_previous_state_or_upload_once() {
    let cases = [
        (Previous::Present, Some(Base::Previous)),
        (Previous::Missing, Some(Base::Upload(url(IMAGE_URL)))),
        (Previous::Broken, None),
    ];
    for (previous, expected) in cases {
        let fake = Fake::default();
        *locked(&fake.previous) = previous;
        let harness = Harness::with(Gallery::images(1), fake).await;
        let root = MessageContext {
            chat_log_id: "anchor".to_owned(),
            ..context(USER)
        };
        harness
            .controller
            .remember(&root, &[url(IMAGE_URL)])
            .await
            .expect("remember");
        let asked = MessageContext {
            observed_thread_id: "anchor".to_owned(),
            ..context(USER)
        };
        assert!(harness.handle(&asked, DRAW, Origin::Observed).await);
        let bases: Vec<Base> = harness
            .draws()
            .into_iter()
            .map(|(_, command)| command.base)
            .collect();
        assert_eq!(bases, expected.into_iter().collect::<Vec<_>>());
        let notices = usize::from(previous == Previous::Broken);
        assert_eq!(harness.replies().len(), notices);
        harness.close().await;
    }
}

#[tokio::test(start_paused = true)]
async fn stalled_draw_state_lookup_is_bounded() {
    let fake = Fake::default();
    *locked(&fake.previous) = Previous::Stalled;
    let harness = Harness::with(Gallery::images(1), fake).await;
    let root = MessageContext {
        chat_log_id: "anchor".to_owned(),
        ..context(USER)
    };
    harness
        .controller
        .remember(&root, &[url(IMAGE_URL)])
        .await
        .expect("remember");
    let asked = MessageContext {
        observed_thread_id: "anchor".to_owned(),
        ..context(USER)
    };
    assert!(harness.handle(&asked, DRAW, Origin::Observed).await);
    assert_eq!(harness.replies(), ["bot.image.download_failed"]);
    assert_eq!(harness.draws().len(), 0);
    harness.close().await;
}

#[tokio::test]
async fn observed_follow_ups_answer_with_the_root_image() {
    let harness = Harness::new().await;
    let root = MessageContext {
        chat_log_id: "image-chat-log-1".to_owned(),
        room_type: "OD".to_owned(),
        room_link_id: Some("open-chat-1".to_owned()),
        ..context(USER)
    };
    let stored = [url("https://example.test/thread-root.png")];
    harness
        .controller
        .remember(&root, &stored)
        .await
        .expect("remember");
    let asked = MessageContext {
        chat_log_id: "ask-chat-log-1".to_owned(),
        thread_id: "image-chat-log-1".to_owned(),
        observed_thread_id: "image-chat-log-1".to_owned(),
        thread_scope: 3,
        canonical_message_id: "message:observed".to_owned(),
        ..context(USER)
    };
    assert!(
        harness
            .handle(&asked, "!질문 해당이미지를 분석해줘", Origin::Observed)
            .await
    );
    assert!(!harness.handle(&context(USER), ASK, Origin::Observed).await);
    harness.drain().await;
    let asks = harness.asks();
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].context.canonical_message_id, "message:observed");
    assert_eq!(
        locked(&harness.fake().downloads)[0].0,
        "https://example.test/thread-root.png"
    );
    assert_eq!(harness.accepted(), 1);
    harness.close().await;
}

#[tokio::test]
async fn capability_draws_never_download_by_url() {
    let photo = source("photo").expect("photo");
    let sources = [photo.clone()];
    for origin in [
        Origin::Attached(&sources),
        Origin::Referenced {
            sources: &sources,
            thread: false,
        },
        Origin::Referenced {
            sources: &sources,
            thread: true,
        },
    ] {
        let harness = Harness::new().await;
        assert!(harness.handle(&context(USER), DRAW, origin).await);
        let (_, command) = harness.draws().pop().expect("draw");
        assert_matches!(
            command.base,
            Base::Upload(ref base) | Base::Reference(ref base) if *base == photo,
        );
        assert_eq!(locked(&harness.fake().downloads).len(), 0);
        harness.close().await;
    }
}

#[tokio::test]
async fn blocked_image_prompts_stop_before_any_download() {
    let harness = Harness::new().await;
    let sources = [url(IMAGE_URL)];
    let text = format!("!질문 {BLOCKED}");
    assert!(
        harness
            .handle(&context(USER), &text, Origin::Attached(&sources))
            .await
    );
    assert_eq!(harness.drain().await, [Outcome::Success]);
    assert_eq!(harness.replies(), [SAFETY_BLOCKED]);
    assert_eq!(harness.fake().guard_failures.load(Ordering::SeqCst), 1);
    assert_eq!(locked(&harness.fake().downloads).len(), 0);
    assert_eq!(harness.asks().len(), 0);
    harness.close().await;
}
