mod help;

use crate::staged::Outgoing;
use std::assert_matches;
use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, SystemTime};

use chatbot_commands::question::{self, Dashboard, Layout, StatusSnapshot};
use chatbot_features::abuse;
use chatbot_features::artifact::{Format, Request, prepare};
use chatbot_features::irisreply::client_request_id;
use chatbot_features::questionhelp::Help;
use chatbot_features::types::IncomingMessage;
use chatbot_features::types::{JobOutcome, MessageContext};
use chatbot_guard::promptguard::{Blocked, BlockedError, CheckError, Decision, Evaluation, Source};
use chatbot_inbox::{Job, Outcome, Processing, ProcessingTiming};
use chatbot_market::stock::{
    AmbiguousError, DataError, Failure, GenerateError, ResolveError, SnapshotError,
};
use chatbot_media::FetchError;
use chatbot_media::longtext::{EventReader, PREVIEW_UNITS, Resolver};
use chatbot_observability::{Metrics, Moment, Scrape};
use chatbot_quota::usage::{self, Answer, Content, Reply, Tokens};
use chatbot_state::storage::userprefs::Store;
use chatbot_state::testsupport::logs::Logs;
use chatbot_state::testsupport::{TempState, guard};
use iris_client::webhook::decode_message;

use crate::command::{CommandStage, Settlement};
use crate::commands::help::{CardGate, HelpCards, QuestionHelp};
use crate::commands::longtext::{CommandShape, LongText, Restored};
use crate::commands::persona::{persona_set, persona_status};
use crate::commands::preferences::{ImageQuota, Preferences, StatusBoard};
use crate::commands::stock::{StockCards, StockJob};
use crate::escalation::{Escalation, Tracker};
use crate::routing::{Feed, Routed, observe_feed, route_job};
use crate::scope::Attribution;
use crate::staged::deliverable_file;
use iris_client::webhook::SignatureVersionDiagnostics;
use iris_client::{RoomEventRecord, RoomEventsQuery};

use super::{Transport, bodies, counter, meta, replies, sent};

struct Cards;

impl StockCards for Cards {
    fn generate(
        &self,
        _query: &str,
    ) -> impl Future<Output = Result<Vec<u8>, GenerateError>> + Send {
        ready(Ok(b"card".to_vec()))
    }
}

#[tokio::test]
async fn stock_card_permanent_rejection_remains_permanent_during_settlement() {
    let replies = replies(Transport::default());
    let stage = CommandStage::default();
    let job = StockJob {
        replies: &replies,
        cards: &Cards,
    };
    assert_eq!(job.run(&meta(), "삼성전자", &stage).await, Outcome::Success);
    assert_eq!(stage.reported(), Outcome::Success);
    assert_eq!(sent(&replies)[0].kind, "image");
    let failing = super::replies(Transport::failing([true]));
    let stage = CommandStage::default();
    let job = StockJob {
        replies: &failing,
        cards: &Cards,
    };
    assert_eq!(
        job.run(&meta(), "삼성전자", &stage).await,
        Outcome::Permanent
    );
    assert_eq!(
        stage.settle(JobOutcome::Timeout),
        Settlement::Settled(Outcome::Permanent)
    );
}

struct FailingCards(fn() -> SnapshotError);

impl StockCards for FailingCards {
    fn generate(
        &self,
        _query: &str,
    ) -> impl Future<Output = Result<Vec<u8>, GenerateError>> + Send {
        ready(Err(GenerateError::Snapshot(self.0())))
    }
}

async fn stock_failure_logs(query: &str, failure: fn() -> SnapshotError) -> Logs {
    let (logs, _guard) = Logs::capture();
    let replies = replies(Transport::default());
    let job = StockJob {
        replies: &replies,
        cards: &FailingCards(failure),
    };
    assert_eq!(
        job.run(&meta(), query, &CommandStage::default()).await,
        Outcome::Success
    );
    assert_eq!(logs.count("stock_cards_failed"), 1);
    logs
}

fn stock_unavailable() -> SnapshotError {
    SnapshotError::Stock(DataError {
        failure: Failure::Unavailable,
        source: "decode stocks response".into(),
    })
}

#[tokio::test]
async fn stock_generation_notice_preserves_delivery_on_the_explicit_stage() {
    for (transport, expected) in super::commands::stock_notice_failures() {
        let replies = replies(transport);
        let stage = CommandStage::default();
        let job = StockJob {
            replies: &replies,
            cards: &FailingCards(stock_unavailable),
        };
        assert_eq!(job.run(&meta(), "삼성전자", &stage).await, expected);
        assert_eq!(stage.reported(), expected);
        assert_eq!(
            bodies(&replies),
            [replies.message(Failure::Unavailable.message_key(), &[])]
        );
    }
}

#[tokio::test]
async fn interrupted_stock_notice_marks_only_the_explicit_stage_unknown() {
    let replies = replies(Transport::hanging());
    let stage = CommandStage::default();
    let ambient = CommandStage::default();
    let job = StockJob {
        replies: &replies,
        cards: &FailingCards(stock_unavailable),
    };
    let context = meta();
    tokio::select! {
        biased;
        _ = Attribution::Job(ambient.clone()).scope(job.run(&context, "삼성전자", &stage)) => panic!("Iris is blocked"),
        () = ready(()) => {}
    }
    assert_eq!(sent(&replies).len(), 1);
    assert_eq!(
        stage.settle(JobOutcome::Timeout),
        Settlement::Settled(Outcome::Unknown)
    );
    assert_eq!(
        ambient.settle(JobOutcome::Timeout),
        Settlement::FailedBeforeWork
    );
}

#[tokio::test]
async fn a_stock_provider_failure_logs_its_cause() {
    let logs = stock_failure_logs("삼성전자", stock_unavailable).await;
    assert_eq!(
        logs.field("stock_cards_failed", "error_class"),
        "provider_unavailable"
    );
    let error = logs.field("stock_cards_failed", "error");
    assert!(error.contains("decode stocks response"), "{error:?}");
}

#[tokio::test]
async fn an_ambiguous_stock_query_is_not_logged() {
    const QUERY: &str = "모호한 종목";
    let logs = stock_failure_logs(QUERY, || {
        SnapshotError::Resolve(ResolveError::Ambiguous(AmbiguousError {
            query: QUERY.to_owned(),
            candidates: Vec::new(),
            total: 2,
        }))
    })
    .await;
    let failed = logs.lines("stock_cards_failed").remove(0);
    assert_eq!(failed.field("error_class"), "ambiguous");
    assert!(!failed.fields.contains_key("error"), "{failed:?}");
    logs.assert_absent(&[QUERY]);
}

fn usage_replies(state: &TempState) -> question::Replies {
    let repository = usage::Repository::new(Arc::clone(&state.db));
    question::Replies::new(repository, Duration::from_secs(5))
}

fn preferences(state: &TempState) -> Preferences {
    Preferences::new(Store::new(Arc::clone(&state.db)), Duration::from_secs(5))
}

#[tokio::test]
async fn persona_choice_is_stored_only_when_it_resolves() {
    let state = TempState::open().await;
    let preferences = preferences(&state);
    let replies = replies(Transport::default());
    let mut meta = meta();
    assert_eq!(
        persona_set(&replies, &preferences, &mut meta, "없는 페르소나").await,
        Outcome::Success
    );
    let stored = Store::new(Arc::clone(&state.db))
        .preferences("12345")
        .await
        .expect("row");
    assert_eq!(
        stored.persona_id,
        chatbot_features::persona::PersonaId::default().stored()
    );
    let target = chatbot_features::persona::PersonaId::ALL
        [chatbot_features::persona::PersonaId::ALL.len() - 1];
    assert_eq!(
        persona_set(&replies, &preferences, &mut meta, target.display_name()).await,
        Outcome::Success
    );
    let stored = Store::new(Arc::clone(&state.db))
        .preferences("12345")
        .await
        .expect("row");
    assert_eq!(stored.persona_id, target.stored());
    assert_eq!(meta.persona_id.as_deref(), Some(target.stored()));
    let mut fresh = super::meta();
    assert!(persona_status(&replies, &preferences, &mut fresh).await);
    assert_eq!(fresh.persona_id.as_deref(), Some(target.stored()));
    assert!(
        bodies(&replies)
            .last()
            .is_some_and(|body| body.contains(target.display_name()))
    );
    state.close().await;
}

#[tokio::test]
async fn thread_reply_toggle_writes_the_preference_row() {
    let state = TempState::open().await;
    let preferences = preferences(&state);
    let replies = replies(Transport::default());
    let mut meta = meta();
    assert_eq!(
        preferences
            .toggle_thread_replies(&replies, &mut meta, false)
            .await,
        Outcome::Success
    );
    let stored = Store::new(Arc::clone(&state.db))
        .preferences("12345")
        .await
        .expect("row");
    assert!(!stored.thread_replies_enabled);
    assert_eq!(meta.thread_replies, Some(false));
    assert_eq!(
        bodies(&replies),
        [replies.message("bot.thread.disabled", &[])]
    );
    state.close().await;
}

struct Gate(bool);

impl CardGate for Gate {
    type Error = std::convert::Infallible;

    fn allow(
        &self,
        _room_id: &str,
        _user_id: &str,
    ) -> impl Future<Output = Result<bool, std::convert::Infallible>> + Send {
        ready(Ok(self.0))
    }
}

async fn ask_usage(
    transport: Transport,
    gate: Option<&Gate>,
    text_only: bool,
) -> (Outcome, Vec<super::Sent>, u64) {
    let state = TempState::open().await;
    let replies = replies(transport);
    let outcome = deliver_help(&state, &replies, gate, &mut meta(), text_only).await;
    let sent = sent(&replies);
    let counted = counter(replies.metrics(), "chat_bot_bot_usage_replies_total");
    state.close().await;
    (outcome, sent, counted)
}

async fn deliver_help(
    state: &TempState,
    replies: &super::Replies<Transport>,
    gate: Option<&impl CardGate>,
    meta: &mut MessageContext,
    text_only: bool,
) -> Outcome {
    let preferences = preferences(state);
    let help = Help::embedded().expect("embedded help");
    let catalog = super::catalog();
    let usage = usage_replies(state);
    let help_flow = QuestionHelp {
        replies,
        board: StatusBoard {
            preferences: &preferences,
            usage: &usage,
            dashboard: Dashboard::new(&catalog, help.plaintext()),
            quota: ImageQuota {
                enforcer: None,
                exempt: false,
            },
        },
        cards: gate.map(|gate| HelpCards {
            cards: help.cards(),
            gate,
        }),
    };
    help_flow.ask_usage(meta, text_only).await
}

#[tokio::test]
async fn usage_help_sends_status_then_cards_or_falls_back_to_text() {
    let catalog = super::catalog();
    let help = Help::embedded().expect("embedded help");
    let dashboard = Dashboard::new(&catalog, help.plaintext());
    let status = StatusSnapshot {
        thread: "ON".to_owned(),
        image: "비활성".to_owned(),
        usage: "0 토큰".to_owned(),
    };
    let (outcome, sent, counted) = ask_usage(Transport::default(), Some(&Gate(true)), false).await;
    assert_eq!((outcome, counted), (Outcome::Success, 1));
    assert_eq!(
        sent[0].body,
        dashboard.render("보낸이", Layout::Compact, &status)
    );
    assert!(sent[1..].iter().all(|sent| sent.kind == "image"));
    assert!(sent.len() >= 2);
    let (outcome, sent, counted) = ask_usage(Transport::default(), Some(&Gate(false)), false).await;
    assert_eq!((outcome, counted), (Outcome::Success, 1));
    assert_eq!(
        sent.iter().map(|sent| sent.kind).collect::<Vec<_>>(),
        ["message"]
    );
    assert_eq!(
        sent[0].body,
        dashboard.render("보낸이", Layout::WithHelp, &status)
    );
    let (_, sent, counted) = ask_usage(Transport::default(), Some(&Gate(true)), true).await;
    assert_eq!((sent.len(), counted), (1, 1));
    let (_, sent, counted) = ask_usage(Transport::default(), None, false).await;
    assert_eq!((sent.len(), counted), (1, 1));
}

#[tokio::test]
async fn usage_reply_is_not_counted_until_the_whole_help_is_delivered() {
    for (failures, gate, attempts) in [
        (vec![true], None, 1),
        (vec![true], Some(&Gate(true)), 1),
        (vec![false, true], Some(&Gate(true)), 2),
    ] {
        let (outcome, sent, counted) =
            ask_usage(Transport::failing(failures.clone()), gate, false).await;
        assert_eq!(
            (outcome, sent.len(), counted),
            (Outcome::Permanent, attempts, 0),
            "{failures:?}"
        );
    }
}

fn staged(content: Content, text: &str) -> Reply {
    Reply {
        canonical_message_id: "msg-1".to_owned(),
        user_id: "12345".to_owned(),
        room_id: "505".to_owned(),
        thread_id: String::new(),
        thread_scope: 0,
        client_request_id: "staged-id".to_owned(),
        rich_text: false,
        reply_text: text.to_owned(),
        content,
    }
}

fn answer(artifact: Option<chatbot_features::artifact::Prepared>) -> Content {
    Content::Answer(Box::new(Answer {
        storage_text: String::new(),
        artifact,
        tokens: Tokens::default(),
        model: String::new(),
        active_session_id: String::new(),
        session_thread_id: String::new(),
        persona: String::new(),
        image_prompt: false,
    }))
}

#[tokio::test]
async fn artifact_is_sent_as_a_file_with_a_summary_companion() {
    let artifact = prepare(&Request {
        format: Format::Code,
        file_name: "script.py",
        language: "python",
        content: "print(1)",
    })
    .expect("prepared artifact");
    let replies = replies(Transport::default());
    let delivery = replies
        .deliver_staged(
            &meta(),
            &staged(answer(Some(artifact)), "요약"),
            Outgoing::default(),
        )
        .await;
    assert!(delivery.is_ok());
    let sent = sent(&replies);
    assert_eq!(
        sent.iter().map(|sent| sent.kind).collect::<Vec<_>>(),
        ["file", "message"]
    );
    let seed = MessageContext {
        canonical_message_id: "msg-1".to_owned(),
        ..MessageContext::default()
    };
    assert_eq!(
        Some(sent[1].request_id.as_str()),
        client_request_id(&seed, "artifact-summary", 0).as_deref()
    );
    assert_eq!(
        counter(replies.metrics(), "chat_bot_answer_artifact_delivery_total"),
        1
    );
    let scrape = Scrape {
        signatures: SignatureVersionDiagnostics::default(),
        inbox: None,
        workers: None,
        at: Moment::now(),
    };
    let rendered = String::from_utf8(replies.metrics().render(&scrape)).expect("utf-8 metrics");
    assert!(
        rendered
            .contains(r#"chat_bot_answer_artifact_delivery_total{format="code",status="fresh"} 1"#)
    );
}

#[test]
fn executable_artifact_names_are_delivered_as_plain_text() {
    assert_eq!(
        deliverable_file("tool.PY", "text/x-python"),
        ("tool.PY.txt".to_owned(), "text/plain".to_owned())
    );
    assert_eq!(
        deliverable_file("report.csv", "text/csv"),
        ("report.csv".to_owned(), "text/csv".to_owned())
    );
}

#[tokio::test]
async fn only_the_first_answer_part_carries_the_mention() {
    let replies = replies(Transport::default());
    let text = format!("@보낸이\n\n{}\n{}", "가".repeat(7_000), "나".repeat(7_000));
    let delivery = replies
        .deliver_staged(
            &meta(),
            &staged(answer(None), &text),
            Outgoing {
                mention: true,
                latency: None,
            },
        )
        .await;
    assert!(delivery.is_ok());
    let mentions: Vec<usize> = sent(&replies).iter().map(|sent| sent.mentions).collect();
    assert_eq!(mentions, [1, 0]);
}

fn job(body: &str, message_id: &str) -> Job {
    Job {
        message: decode_message(body.as_bytes()).expect("webhook body"),
        message_id: message_id.to_owned(),
        timing: ProcessingTiming {
            admitted_at: SystemTime::UNIX_EPOCH,
            started_at: SystemTime::UNIX_EPOCH,
        },
        processing: Processing::default(),
    }
}

#[test]
fn jobs_route_by_role_and_require_identity() {
    let metrics = Metrics::default();
    let body = r#"{"messageId":"m-1","room":"505","sender":"보낸이","userId":"12345","text":"hi","route":"chatbotrs"}"#;
    assert_matches!(
        route_job(&metrics, &job(body, "m-1")),
        Routed::Primary(message) if message.canonical_message_id == "m-1",
    );
    assert_matches!(
        route_job(&metrics, &job(body, " ")),
        Routed::Rejected(Outcome::Permanent)
    );
    let unknown = body.replace("chatbotrs", "elsewhere");
    assert_matches!(
        route_job(&metrics, &job(&unknown, "m-1")),
        Routed::Rejected(_)
    );
}

#[test]
fn feed_events_are_observed_without_reaching_commands() {
    let metrics = Metrics::default();
    let feed = r#"{"messageId":"m-2","room":"505","sender":"iris-system","userId":"0","text":"{}","type":"0","eventPayload":{"type":"kakao_feed","feedType":4,"schemaVersion":1,"status":"unknown"}}"#;
    let message = decode_message(feed.as_bytes()).expect("feed body");
    assert_ne!(observe_feed(&metrics, &message), Feed::NotFeed);
    let chat = r#"{"messageId":"m-3","room":"505","sender":"보낸이","userId":"12345","text":"hi","type":"1"}"#;
    let message = decode_message(chat.as_bytes()).expect("chat body");
    assert_eq!(observe_feed(&metrics, &message), Feed::NotFeed);
}

struct Recording {
    records: AtomicUsize,
}

impl Tracker for &Recording {
    type Error = std::convert::Infallible;

    fn muted(
        &self,
        _key: &str,
    ) -> impl Future<Output = Result<bool, std::convert::Infallible>> + Send {
        ready(Ok(false))
    }

    fn record(
        &self,
        _key: &str,
    ) -> impl Future<Output = Result<Option<abuse::Outcome>, std::convert::Infallible>> + Send {
        self.records.fetch_add(1, Ordering::SeqCst);
        ready(Ok(Some(abuse::Outcome::Counted)))
    }
}

fn blocked(source: Source) -> CheckError {
    CheckError::Blocked(Box::new(Blocked {
        evaluation: Evaluation::default(),
        error: BlockedError {
            score: 9.0,
            threshold: 5.0,
            families: vec!["override".to_owned()],
            rules: vec!["rule".to_owned()],
            source,
            decision: Decision::Block,
        },
    }))
}

async fn guard_failure(error: &CheckError, meta: &MessageContext) -> (usize, Vec<String>) {
    let recording = Recording {
        records: AtomicUsize::new(0),
    };
    let escalation = Escalation::new(&recording, guard(true, None), Arc::default());
    let replies = replies(Transport::default());
    escalation.handle_guard_failure(&replies, meta, error).await;
    (recording.records.load(Ordering::SeqCst), bodies(&replies))
}

#[tokio::test]
async fn guard_blocks_are_attributed_only_to_the_asking_user() {
    let (_logs, _guard) = Logs::capture();
    let safety = replies(Transport::default()).message("bot.errors.safety_blocked", &[]);
    assert_eq!(
        guard_failure(&blocked(Source::UserPrompt), &meta()).await,
        (1, vec![safety.clone()])
    );
    assert_eq!(
        guard_failure(&blocked(Source::ImagePrompt), &meta())
            .await
            .0,
        1
    );
    assert_eq!(
        guard_failure(&blocked(Source::PromptBundle), &meta())
            .await
            .0,
        0
    );
    let quoted = MessageContext {
        thread_quote_prompt: true,
        own_question_prompt: Some("오늘 날씨 알려줘".to_owned()),
        ..meta()
    };
    assert_eq!(
        guard_failure(&blocked(Source::UserPrompt), &quoted).await.0,
        0
    );
    let template = replies(Transport::default()).message("bot.errors.template_failed", &[]);
    assert_eq!(
        guard_failure(&CheckError::GuardUnavailable, &meta()).await,
        (0, vec![template])
    );
}

struct Unreachable;

impl EventReader for Unreachable {
    fn room_events(
        &self,
        _query: &RoomEventsQuery,
    ) -> impl Future<Output = Result<Vec<RoomEventRecord>, FetchError>> + Send {
        ready(Err(FetchError::from("event store unreachable")))
    }
}

#[tokio::test]
async fn long_text_that_cannot_be_restored_is_answered_once_and_not_retried() {
    let state = TempState::open().await;
    let preferences = preferences(&state);
    let replies = replies(Transport::default());
    let resolver = Resolver::new(Unreachable).expect("resolver");
    let ledger = usage::Repository::new(Arc::clone(&state.db));
    let restore = LongText {
        replies: &replies,
        resolver: &resolver,
        ledger: &ledger,
        preferences: &preferences,
    };
    let shape = CommandShape {
        question: true,
        thread_preference: false,
    };
    let short = IncomingMessage {
        message_type: "1".to_owned(),
        text: "짧은 질문".to_owned(),
        ..IncomingMessage::default()
    };
    assert_matches!(
        restore.restore(&short, &mut meta(), shape).await,
        Restored::Unchanged
    );
    let long = IncomingMessage {
        message_type: "1".to_owned(),
        text: "가".repeat(PREVIEW_UNITS + 1),
        ..IncomingMessage::default()
    };
    let shape = CommandShape {
        question: true,
        thread_preference: false,
    };
    assert_matches!(
        restore.restore(&long, &mut meta(), shape).await,
        Restored::Failed(Outcome::Permanent),
    );
    assert_eq!(
        bodies(&replies),
        [replies.message("bot.errors.long_text_unavailable", &[])]
    );
    state.close().await;
}

#[tokio::test]
async fn stock_command_turned_away_by_the_queue_is_announced() {
    let setup = super::fixture::Setup {
        stock: true,
        ..super::fixture::Setup::default()
    };
    let fixture = super::fixture::Fixture::start(setup).await;
    let stock = crate::jobs::STOCK;
    fixture.service.handle.pools.for_kind(stock).shut();
    let message = super::fixture::message("901", "!주식 삼성전자");
    fixture
        .service
        .handle_incoming(&Processing::default(), message)
        .await;
    assert_eq!(
        fixture.bodies(),
        [super::catalog().get("bot.errors.queue_full", &[])]
    );
}

struct Recovering {
    available: Arc<AtomicBool>,
    calls: Arc<AtomicUsize>,
    event: RoomEventRecord,
}

impl EventReader for Recovering {
    fn room_events(
        &self,
        _: &RoomEventsQuery,
    ) -> impl Future<Output = Result<Vec<RoomEventRecord>, FetchError>> + Send {
        self.calls.fetch_add(1, Ordering::SeqCst);
        ready(if self.available.load(Ordering::SeqCst) {
            Ok(vec![self.event.clone()])
        } else {
            Err("temporarily unavailable".into())
        })
    }
}

fn recovering_source() -> (IncomingMessage, Recovering) {
    let message = IncomingMessage {
        room_id: "505".into(),
        user_id: "12345".into(),
        message_type: "1".into(),
        chat_log_id: "log-100".into(),
        source_log_id: Some(100),
        raw_source_log_id: Some(50),
        source_generation_id: Some(3),
        text: format!("!질문 {}", "가".repeat(PREVIEW_UNITS)),
        ..IncomingMessage::default()
    };
    let mut event = RoomEventRecord::default();
    event.id = 100;
    event.chat_id = 505;
    event.user_id = 12345;
    event.event_type = "1".into();
    event.payload = serde_json::json!({"sourceLogId":100,"rawSourceLogId":50,"sourceGenerationId":3,"chatLogId":"log-100","text":message.text,"type":"1","attachment":""}).to_string();
    (
        message,
        Recovering {
            available: Arc::new(AtomicBool::new(false)),
            calls: Arc::new(AtomicUsize::new(0)),
            event,
        },
    )
}

fn notice_retry_receipts(replies: &super::Replies<Transport>) {
    let sent = sent(replies);
    assert_eq!(sent.len(), 8);
    assert!(sent.iter().all(|attempt| attempt.request_id == sent[0].request_id && attempt.body == sent[0].body));
    assert_eq!(
        Some(sent[0].request_id.as_str()),
        client_request_id(&meta(), "long-text-error", 0).as_deref()
    );
}

#[tokio::test]
async fn failed_long_text_notice_retries_only_the_stored_notice_after_the_resolver_recovers() {
    let state = TempState::open().await;
    let preferences = preferences(&state);
    let transport = Transport::default();
    transport
        .script()
        .responses
        .extend((0..7).map(|_| Err(super::commands::not_sent())));
    let replies = replies(transport);
    let (message, source) = recovering_source();
    let available = Arc::clone(&source.available);
    let calls = Arc::clone(&source.calls);
    let resolver = Resolver::new(source).expect("resolver");
    let ledger = usage::Repository::new(Arc::clone(&state.db));
    let restore = LongText {
        replies: &replies,
        resolver: &resolver,
        ledger: &ledger,
        preferences: &preferences,
    };
    let shape = CommandShape {
        question: true,
        thread_preference: false,
    };
    assert_eq!(
        restore.restore(&message, &mut meta(), shape).await,
        Restored::Failed(Outcome::Failed)
    );
    available.store(true, Ordering::SeqCst);
    assert_eq!(
        resolver.resolve(&message).await.expect("source recovered"),
        message.text
    );
    let queried = calls.load(Ordering::SeqCst);
    for _ in 0..2 {
        assert_eq!(
            restore.restore(&message, &mut meta(), shape).await,
            Restored::Failed(Outcome::Permanent)
        );
    }
    assert_eq!(calls.load(Ordering::SeqCst), queried);
    notice_retry_receipts(&replies);
    let stored = ledger
        .load_reply(&meta().canonical_message_id)
        .await
        .expect("lookup")
        .expect("notice");
    assert_eq!(stored.state, usage::ReplyState::Finalized);
    state.close().await;
}
