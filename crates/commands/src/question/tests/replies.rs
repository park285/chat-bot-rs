use std::assert_matches;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chatbot_features::artifact::{self, Format, Request};
use chatbot_features::irisreply::{answer_client_request_id, artifact_client_request_id};
use chatbot_features::types::MessageContext;
use chatbot_platform::digest::log_ref;
use chatbot_quota::usage::{
    self, Answer, Content, QuestionSettlement, ReplyState, Repository, Tokens,
    begin_session_deletion, complete_session_deletion,
};
use chatbot_state::testsupport::logs::Logs;
use chatbot_state::testsupport::{TempState, text};
use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::types::Value;
use tokio::time::Instant;

use crate::question::{Draft, Error, Replies, SettlementFailed};

const SEED_SESSION: &str = "INSERT INTO session_metadata(session_id,room_id,user_id,thread_id,seq,created_at,updated_at) VALUES(?1,?2,?3,?4,?5,0,0)";

struct Fixture {
    state: TempState,
    repository: Repository,
    replies: Replies,
}

impl Fixture {
    async fn open(write_timeout: Duration) -> Self {
        let state = TempState::open().await;
        let repository = Repository::new(Arc::clone(&state.db));
        let replies = Replies::new(repository.clone(), write_timeout);
        Self {
            state,
            repository,
            replies,
        }
    }

    async fn stage(
        &self,
        meta: &MessageContext,
        content: Content,
    ) -> Result<usage::StoredReply, Error> {
        let draft = Draft {
            rich_text: false,
            reply_text: "답변".to_owned(),
            content,
        };
        self.replies.stage_reply(meta, draft, || {}).await
    }

    async fn delete_session(&self, session: &str) {
        let seed = vec![
            text(session),
            text("room-1"),
            text("user-1"),
            text(""),
            Value::Integer(1),
        ];
        self.state
            .exec(SEED_SESSION, seed)
            .await
            .expect("seed session");
        let session = session.to_owned();
        self.state
            .db
            .write(WriteOptions::default(), move |tx| {
                begin_session_deletion(tx, &session)?;
                complete_session_deletion(tx, &session)
            })
            .await
            .expect("delete session");
    }
}

async fn settle(
    replies: &Replies,
    meta: &MessageContext,
    settlement: QuestionSettlement,
) -> Result<(), SettlementFailed> {
    replies
        .settle(meta.into(), settlement, replies.write_deadline())
        .await
}

fn meta(id: &str) -> MessageContext {
    MessageContext {
        canonical_message_id: id.to_owned(),
        user_id: "user-1".to_owned(),
        room_id: "room-1".to_owned(),
        thread_id: " thread-7 ".to_owned(),
        thread_scope: 2,
        ..MessageContext::default()
    }
}

fn answer(total: u64) -> Content {
    Content::Answer(Box::new(Answer {
        storage_text: "stored".to_owned(),
        tokens: Tokens {
            total,
            ..Tokens::default()
        },
        active_session_id: "ignored".to_owned(),
        session_thread_id: "ignored".to_owned(),
        ..Answer::default()
    }))
}

#[tokio::test]
async fn staging_derives_identity_from_the_message() {
    let fixture = Fixture::open(Duration::from_secs(5)).await;
    let notice = fixture
        .stage(&meta("message:notice"), Content::Notice)
        .await
        .expect("stage notice");
    assert_eq!(
        notice.reply.client_request_id,
        "chatbotrs:v1:message:notice:reply:0"
    );
    assert_eq!(
        (notice.reply.thread_id.as_str(), notice.reply.thread_scope),
        ("thread-7", 2)
    );
    let mut grafted = MessageContext {
        thread_replies: Some(false),
        thread_from_chat_log_graft: true,
        ..meta("message:answer")
    };
    grafted.active_session_id.clear();
    let stored = fixture
        .stage(&grafted, answer(9))
        .await
        .expect("stage answer");
    assert_eq!(
        stored.reply.client_request_id,
        "chatbotrs:v1:message:answer:answer:0"
    );
    assert_eq!(
        (stored.reply.thread_id.as_str(), stored.reply.thread_scope),
        ("", 0)
    );
    let stored_answer = stored.reply.content.answer().expect("answer");
    assert_eq!(
        (
            stored_answer.active_session_id.as_str(),
            stored_answer.session_thread_id.as_str()
        ),
        ("", "")
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn artifact_answers_use_the_artifact_request_identity() {
    let fixture = Fixture::open(Duration::from_secs(5)).await;
    let request = Request {
        format: Format::Txt,
        file_name: "answer.txt",
        language: "",
        content: "artifact body",
    };
    let prepared = artifact::prepare(&request).expect("prepare artifact");
    let message = meta("message:artifact");
    let content = Content::Answer(Box::new(Answer {
        artifact: Some(prepared.clone()),
        ..Answer::default()
    }));
    let stored = fixture.stage(&message, content).await.expect("stage");
    assert_eq!(
        Some(stored.reply.client_request_id.as_str()),
        artifact_client_request_id(&message, &prepared).as_deref()
    );
    assert_ne!(
        Some(stored.reply.client_request_id.as_str()),
        answer_client_request_id(&message).as_deref()
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn staging_without_identity_writes_nothing_and_never_announces_a_write() {
    let fixture = Fixture::open(Duration::from_secs(5)).await;
    let writes = AtomicUsize::new(0);
    for blank in [
        MessageContext {
            user_id: " ".to_owned(),
            ..meta("message:1")
        },
        MessageContext {
            room_id: String::new(),
            ..meta("message:1")
        },
        meta("  "),
    ] {
        let draft = Draft {
            rich_text: false,
            reply_text: "x".to_owned(),
            content: Content::Notice,
        };
        let staged = fixture
            .replies
            .stage_reply(&blank, draft, || {
                writes.fetch_add(1, Ordering::Relaxed);
            })
            .await;
        assert_matches!(staged, Err(Error::IdentityRequired), "{staged:?}");
    }
    assert_eq!(writes.into_inner(), 0);
    assert_eq!(
        fixture
            .repository
            .load_reply("message:1")
            .await
            .expect("load"),
        None
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn a_write_is_announced_once_even_when_it_fails() {
    let fixture = Fixture::open(Duration::from_secs(5)).await;
    let writes = AtomicUsize::new(0);
    let message = MessageContext {
        active_session_id: "session-missing".to_owned(),
        ..meta("message:bound")
    };
    let draft = Draft {
        rich_text: false,
        reply_text: "x".to_owned(),
        content: answer(1),
    };
    let (logs, _guard) = Logs::capture();
    let staged = fixture
        .replies
        .stage_reply(&message, draft, || {
            writes.fetch_add(1, Ordering::Relaxed);
        })
        .await;
    assert!(staged.is_err());
    assert_eq!(writes.into_inner(), 1);
    let logged = logs.count("question_usage_record_failed");
    let permanent = staged
        .as_ref()
        .is_err_and(Error::is_thread_binding_permanent);
    assert_eq!(logged, usize::from(!permanent));
    fixture.state.close().await;
}

#[tokio::test]
async fn a_write_is_announced_before_the_writer_admits_it() {
    let fixture = Fixture::open(Duration::from_secs(5)).await;
    let writes = AtomicUsize::new(0);
    let message = meta("message:held-write");
    let draft = Draft {
        rich_text: false,
        reply_text: "x".to_owned(),
        content: Content::Notice,
    };
    let release = fixture.state.hold_writer().await;
    tokio::select! {
        biased;
        _ = fixture.replies.stage_reply(&message, draft, || {
            writes.fetch_add(1, Ordering::Relaxed);
        }) => panic!("the writer is held"),
        () = std::future::ready(()) => {}
    }
    assert_eq!(writes.into_inner(), 1);
    release.send(()).expect("release writer");
    fixture.state.close().await;
}

#[tokio::test]
async fn loading_guards_answers_but_not_notices_behind_a_deleted_session() {
    let fixture = Fixture::open(Duration::from_secs(5)).await;
    fixture
        .stage(&meta("message:a"), answer(3))
        .await
        .expect("stage answer");
    fixture
        .stage(&meta("message:n"), Content::Notice)
        .await
        .expect("stage notice");
    fixture.delete_session("session-gone").await;
    let in_deleted = |id: &str| MessageContext {
        active_session_id: "session-gone".to_owned(),
        ..meta(id)
    };
    let notice = fixture
        .replies
        .load_reply(&in_deleted("message:n"))
        .await
        .expect("notice loads");
    assert_eq!(
        notice.map(|stored| stored.reply.content),
        Some(Content::Notice)
    );
    let guarded = fixture.replies.load_reply(&in_deleted("message:a")).await;
    assert_matches!(
        guarded,
        Err(Error::Usage(usage::Error::SessionDeleted)),
        "{guarded:?}"
    );
    let missing = fixture
        .replies
        .load_reply(&in_deleted("message:none"))
        .await;
    assert!(
        missing.is_err(),
        "the session guard also covers replies not yet staged"
    );
    assert_eq!(
        fixture
            .replies
            .load_reply(&meta("  "))
            .await
            .expect("blank id"),
        None
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn existence_check_covers_notices_and_answers_without_restoring_content() {
    let fixture = Fixture::open(Duration::from_secs(5)).await;
    for (id, content) in [("message:a", answer(3)), ("message:n", Content::Notice)] {
        let meta = meta(id);
        assert!(!fixture.replies.has_reply(&meta).await.expect("before"));
        fixture.stage(&meta, content).await.expect("stage");
        assert!(fixture.replies.has_reply(&meta).await.expect("after"));
    }
    fixture.state.close().await;
}

#[tokio::test]
async fn settlement_behind_a_held_writer_fails_within_the_write_timeout() {
    let fixture = Fixture::open(Duration::from_secs(5)).await;
    let impatient = Replies::new(fixture.repository.clone(), Duration::from_millis(100));
    let message = meta("message:held-writer");
    fixture.stage(&message, answer(7)).await.expect("stage");
    let release = fixture.state.hold_writer().await;
    let started = Instant::now();
    for settlement in [QuestionSettlement::Delivered, QuestionSettlement::Cleared] {
        assert_eq!(
            settle(&impatient, &message, settlement).await,
            Err(SettlementFailed)
        );
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    release.send(()).expect("release writer");
    settle(&fixture.replies, &message, QuestionSettlement::Delivered)
        .await
        .expect("deliver");
    settle(&fixture.replies, &message, QuestionSettlement::Cleared)
        .await
        .expect("clear");
    let stored = fixture
        .repository
        .load_reply(&message.canonical_message_id)
        .await
        .expect("load");
    assert_eq!(
        stored.map(|stored| stored.state),
        Some(ReplyState::Finalized)
    );
    fixture.state.close().await;
}

#[tokio::test]
async fn settlement_logs_each_failure_once_without_raw_user_ids() {
    let fixture = Fixture::open(Duration::from_secs(5)).await;
    let message = meta("message:conflict");
    fixture.stage(&message, answer(2)).await.expect("stage");
    let (logs, _guard) = Logs::capture();
    settle(&fixture.replies, &message, QuestionSettlement::Blocked)
        .await
        .expect("block");
    assert_eq!(logs.count("question_reply_delivery_conflict"), 1);
    assert_eq!(
        logs.field("question_reply_delivery_conflict", "user_id"),
        log_ref("user-1")
    );
    let missing = meta("message:missing");
    assert_eq!(
        settle(&fixture.replies, &missing, QuestionSettlement::Delivered).await,
        Err(SettlementFailed)
    );
    assert_eq!(logs.count("question_usage_record_failed"), 1);
    logs.assert_absent(&["user-1"]);
    fixture.state.close().await;
}

#[tokio::test]
async fn usage_status_reports_tokens_or_unavailable() {
    let fixture = Fixture::open(Duration::from_secs(5)).await;
    let deadline = Instant::now() + Duration::from_secs(5);
    assert_eq!(
        fixture.replies.usage_status("user-1", deadline).await,
        "0 토큰"
    );
    assert_eq!(
        fixture.replies.usage_status(" ", deadline).await,
        "확인 불가"
    );
    fixture.state.close().await;
}
