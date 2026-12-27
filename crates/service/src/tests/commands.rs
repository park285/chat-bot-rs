use std::future::{Future, ready};

use chatbot_features::irisreply::client_request_id;
use chatbot_features::persona::PersonaId;
use chatbot_inbox::Outcome;
use chatbot_market::integrations::tossinvest::Market;
use chatbot_market::stock::Resolution;
use chatbot_state::testsupport::logs::Logs;

use crate::commands::hangang::{HangangReport, hangang};
use crate::commands::help::help_client_request_id;
use crate::commands::persona::{choice_list, display_name};
use crate::commands::stock::{admit_stock, format_candidates, stock_context};

use super::{Transport, bodies, meta, replies};

struct Report(Result<&'static str, &'static str>);

impl HangangReport for Report {
    type Error = std::io::Error;

    fn report(&self) -> impl Future<Output = Result<String, std::io::Error>> + Send {
        ready(self.0.map(str::to_owned).map_err(std::io::Error::other))
    }
}

#[tokio::test]
async fn hangang_reports_or_replies_the_error_message() {
    let (logs, _guard) = Logs::capture();
    let replies = replies(Transport::default());
    assert!(hangang(&replies, Some(&Report(Ok("수온 15도"))), &meta()).await);
    assert!(hangang(&replies, Some(&Report(Err("upstream down"))), &meta()).await);
    assert!(hangang::<_, Report>(&replies, None, &meta()).await);
    let error = replies.message("bot.hangang.error", &[]);
    assert_eq!(
        bodies(&replies),
        ["수온 15도".to_owned(), error.clone(), error]
    );
    assert_eq!(logs.count("hangang_report_failed"), 2);
}

#[test]
fn stock_candidates_are_bounded_and_replies_stay_in_the_room() {
    let candidates: Vec<Resolution> = (0..8)
        .map(|index| Resolution {
            symbol: format!("{index:06}"),
            name: format!("종목{index}"),
            market: Market::Kospi,
        })
        .collect();
    let listed = format_candidates(&candidates);
    let market = Market::Kospi.as_str();
    assert_eq!(
        listed,
        format!(
            "종목0 · 000000 ({market})\n종목1 · 000001 ({market})\n종목2 · 000002 ({market})\n종목3 · 000003 ({market})\n종목4 · 000004 ({market})"
        )
    );
    assert_eq!(format_candidates(&[]), "");
    assert_eq!(stock_context(&meta()).thread_replies, Some(false));
}

#[tokio::test]
async fn stock_admission_refuses_blank_and_disabled_requests() {
    let replies = replies(Transport::default());
    assert_eq!(
        admit_stock(&replies, true, &meta(), "  ").await,
        Err(Outcome::Success)
    );
    assert_eq!(
        admit_stock(&replies, false, &meta(), "삼성전자").await,
        Err(Outcome::Success)
    );
    assert_eq!(
        admit_stock(&replies, true, &meta(), " 삼성전자 ").await,
        Ok("삼성전자".to_owned())
    );
    assert_eq!(
        bodies(&replies),
        [
            replies.message("bot.stock.usage", &[]),
            replies.message("bot.stock.disabled", &[])
        ]
    );
}

pub(super) fn stock_notice_failures() -> [(Transport, Outcome); 3] {
    use chatbot_features::irisreply::{FailureClass, TransportError};

    let lost = Transport::default();
    lost.script().responses.push_back(Err(TransportError::new(
        FailureClass::default(),
        "response lost",
    )));
    let refused = Transport::default();
    refused
        .script()
        .responses
        .push_back(Ok(iris_client::ReplyAcceptedResponse::default()));
    [
        (Transport::failing([true]), Outcome::Permanent),
        (lost, Outcome::Unknown),
        (refused, Outcome::Failed),
    ]
}

#[tokio::test]
async fn stock_refusal_preserves_the_notice_delivery_outcome() {
    for (transport, expected) in stock_notice_failures() {
        let replies = replies(transport);
        assert_eq!(
            admit_stock(&replies, true, &meta(), " ").await,
            Err(expected)
        );
        assert_eq!(bodies(&replies), [replies.message("bot.stock.usage", &[])]);
    }
}

#[test]
fn persona_names_and_help_identities_are_stable() {
    assert_eq!(
        display_name("unknown persona"),
        PersonaId::default().display_name()
    );
    assert_eq!(
        choice_list(),
        PersonaId::ALL.map(PersonaId::display_name).join(" / ")
    );
    assert_eq!(
        Some(help_client_request_id(&meta(), "status").as_str()),
        client_request_id(&meta(), "question-help-status", 0).as_deref()
    );
}

pub(super) fn not_sent() -> chatbot_features::irisreply::TransportError {
    use iris_client::{Error, ErrorKind};
    chatbot_features::irisreply::TransportError::from(Error::from_kind(ErrorKind::NotSent {
        message: "connect refused".into(),
        cause: Some(Box::new(Error::from_kind(ErrorKind::Retryable))),
    }))
}

async fn hangang_pipeline(error: chatbot_features::irisreply::TransportError) -> Outcome {
    use chatbot_inbox::Processing;

    use crate::scope::Attribution;
    let fixture = super::fixture::Fixture::start(super::fixture::Setup::default()).await;
    fixture
        .iris
        .0
        .transport
        .script()
        .responses
        .extend(std::iter::repeat_n(Err(error), 7));
    let processing = Processing::default();
    Box::pin(
        Attribution::Message(processing.clone()).scope(
            fixture
                .service
                .handle_incoming(&processing, super::fixture::message("hangang", "!한강")),
        ),
    )
    .await;
    let outcome = processing.settled().await;
    assert_eq!(fixture.requests().len(), 0);
    fixture.close().await;
    outcome
}

async fn hangang_job(
    error: chatbot_features::irisreply::TransportError,
) -> crate::command::Settlement {
    use crate::command::CommandStage;
    use crate::scope::Attribution;
    let transport = Transport::default();
    transport
        .script()
        .responses
        .extend(std::iter::repeat_n(Err(error), 7));
    let replies = replies(transport);
    let stage = CommandStage::default();
    Attribution::Job(stage.clone())
        .scope(hangang(&replies, Some(&Report(Ok("수온 15도"))), &meta()))
        .await;
    stage.settle(chatbot_features::types::JobOutcome::Success)
}

#[tokio::test]
async fn hangang_delivery_failures_reach_the_processing_and_async_job_outcomes() {
    use chatbot_features::irisreply::{FailureClass, TransportError};

    use crate::command::Settlement;
    for (error, expected) in [
        (not_sent(), Outcome::Failed),
        (
            TransportError::new(
                FailureClass {
                    permanent: true,
                    ..FailureClass::default()
                },
                "rejected",
            ),
            Outcome::Permanent,
        ),
        (
            TransportError::new(FailureClass::default(), "response lost"),
            Outcome::Unknown,
        ),
    ] {
        assert_eq!(hangang_pipeline(error.clone()).await, expected);
        assert_eq!(hangang_job(error).await, Settlement::Settled(expected));
    }
}

#[test]
fn accepted_status_failure_and_nonretryable_closed_admission_remain_unknown() {
    use chatbot_features::irisreply::{DeliveryError, ReplyKind, TransportError};

    use crate::reply::delivery_outcome;
    assert_eq!(
        delivery_outcome(&DeliveryError::StatusTimeout(ReplyKind::Message)),
        Outcome::Unknown
    );
    assert_eq!(
        delivery_outcome(&DeliveryError::Status(not_sent())),
        Outcome::Unknown
    );
    let closed = iris_client::Error::from_kind(iris_client::ErrorKind::Closed { cause: None });
    let closed_not_sent = iris_client::Error::from_kind(iris_client::ErrorKind::NotSent {
        message: "closed".into(),
        cause: Some(Box::new(closed)),
    });
    assert_eq!(
        delivery_outcome(&DeliveryError::Admission(TransportError::from(
            closed_not_sent
        ))),
        Outcome::Unknown
    );
}

#[tokio::test]
async fn duplicate_hangang_delivery_completes_and_an_interrupted_send_is_unknown() {
    use chatbot_features::types::PolicyReplier;
    use chatbot_inbox::Processing;

    use crate::scope::Attribution;
    let transport = Transport::default();
    let mut accepted = iris_client::ReplyAcceptedResponse::default();
    accepted.success = true;
    accepted.delivery = "handoff_completed".into();
    accepted.duplicate = Some(true);
    transport.script().responses.push_back(Ok(accepted));
    let replies = replies(transport);
    let processing = Processing::default();
    Attribution::Message(processing.clone())
        .scope(hangang(&replies, Some(&Report(Ok("수온 15도"))), &meta()))
        .await;
    assert_eq!(processing.settled().await, Outcome::Success);
    let replies = super::replies(Transport::hanging());
    let processing = Processing::default();
    let target = meta();
    let send = Attribution::Message(processing.clone()).scope(replies.send_reply_with_policy(
        &target,
        "수온",
        chatbot_features::types::ReplyPolicy::new("send_failed"),
    ));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(1), send)
            .await
            .is_err()
    );
    assert_eq!(processing.settled().await, Outcome::Unknown);
}

async fn send_incoming(fixture: &super::fixture::Fixture, id: &str, text: &str) {
    deliver(fixture, super::fixture::message(id, text)).await;
}

async fn deliver(
    fixture: &super::fixture::Fixture,
    incoming: chatbot_features::types::IncomingMessage,
) {
    use chatbot_inbox::Processing;

    use crate::scope::Attribution;
    let processing = Processing::default();
    Box::pin(
        Attribution::Message(processing.clone())
            .scope(fixture.service.handle_incoming(&processing, incoming)),
    )
    .await;
    assert_eq!(processing.settled().await, Outcome::Success);
    fixture.until(super::fixture::Fixture::idle).await;
}

#[tokio::test]
async fn ask_auto_prunes_unpinned_sessions_and_reports_max_count_when_all_are_pinned() {
    let mut setup = super::fixture::Setup::default();
    setup.options.sessions.max_count = 1;
    let fixture = super::fixture::Fixture::start(setup).await;
    send_incoming(&fixture, "101", "!질문 첫 번째 질문").await;
    send_incoming(&fixture, "102", "!질문 두 번째 질문").await;
    send_incoming(&fixture, "103", "!세션 핀 2").await;
    let replies_before = fixture.bodies().len();
    send_incoming(&fixture, "104", "!질문 세 번째 질문").await;
    assert_eq!(fixture.requests().len(), 2);
    let expected = super::catalog().get("bot.session.errors.max_count", &[("Max", &1_usize)]);
    assert_eq!(fixture.bodies()[replies_before..], [expected]);
    fixture.close().await;
}

#[tokio::test]
async fn concurrent_ask_while_ask_lock_held_does_not_prune_or_switch_active_session() {
    use chatbot_features::types::{LockScope, MessageContext};

    use super::fixture::{ROOM, USER};
    use crate::userlock::owner_lock_key;

    let mut setup = super::fixture::Setup::default();
    setup.options.sessions.max_count = 1;
    let fixture = super::fixture::Fixture::start(setup).await;
    send_incoming(&fixture, "201", "!질문 첫 번째 질문").await;
    let probe = MessageContext {
        room_id: ROOM.to_owned(),
        user_id: USER.to_owned(),
        ..MessageContext::default()
    };
    let before = fixture
        .service
        .handle
        .sessions
        .snapshot_target(&probe)
        .await
        .expect("snapshot before")
        .active_session_id;
    assert_ne!(before, "");
    let key = owner_lock_key(ROOM, USER, LockScope::Ask).expect("lock key");
    let guard = fixture
        .service
        .handle
        .locker
        .acquire(&key, std::time::Duration::ZERO)
        .expect("lock")
        .expect("held");
    let replies_before = fixture.bodies().len();
    send_incoming(&fixture, "202", "!질문 두 번째 질문").await;
    let after = fixture
        .service
        .handle
        .sessions
        .snapshot_target(&probe)
        .await
        .expect("snapshot after")
        .active_session_id;
    assert_eq!(after, before);
    let busy = super::catalog().get("bot.errors.already_processing", &[]);
    assert_eq!(fixture.bodies()[replies_before..], [busy]);
    drop(guard);
    fixture.close().await;
}

#[tokio::test]
async fn commands_without_an_argument_answer_with_their_usage_and_are_not_ignored() {
    let fixture = super::fixture::Fixture::start(super::fixture::Setup::default()).await;
    for (id, text, usage) in [
        ("301", "!프로필", "bot.profile.usage"),
        ("302", "!누구", "bot.who.usage"),
        ("303", "!닉검색", "bot.nicksearch.usage"),
        ("304", "!그림", "bot.draw.usage"),
        ("305", "!질문 이미지", "bot.image.usage"),
        ("306", "!주식", "bot.stock.usage"),
    ] {
        let replies_before = fixture.bodies().len();
        send_incoming(&fixture, id, text).await;
        let expected = super::catalog().get(usage, &[]);
        assert_eq!(fixture.bodies()[replies_before..], [expected], "{text}");
    }
    let ignored = super::counter(&fixture.metrics, "chat_bot_bot_ignored_total");
    assert_eq!(ignored, 0);
    fixture.close().await;
}

#[tokio::test]
async fn thread_reply_commands_store_the_preference_they_name() {
    use chatbot_state::storage::userprefs::Store;

    let fixture = super::fixture::Fixture::start(super::fixture::Setup::default()).await;
    let store = Store::new(std::sync::Arc::clone(&fixture.state.db));
    for (id, text, enabled, confirmation) in [
        ("401", "!질문 스레드 끄기", false, "bot.thread.disabled"),
        ("402", "!질문 스레드 켜기", true, "bot.thread.enabled"),
    ] {
        let replies_before = fixture.bodies().len();
        send_incoming(&fixture, id, text).await;
        let stored = store
            .preferences(super::fixture::USER)
            .await
            .expect("stored preferences");
        assert_eq!(stored.thread_replies_enabled, enabled, "{text}");
        let expected = super::catalog().get(confirmation, &[]);
        assert_eq!(fixture.bodies()[replies_before..], [expected], "{text}");
    }
    fixture.close().await;
}

#[tokio::test]
async fn text_help_sends_only_plaintext_while_plain_help_sends_the_allowed_cards() {
    use chatbot_features::questionhelp::Help;

    let help = Help::embedded().expect("embedded help");
    let plaintext = help.plaintext().to_owned();
    let setup = super::fixture::Setup {
        help: Some(help),
        ..super::fixture::Setup::default()
    };
    let fixture = super::fixture::Fixture::start(setup).await;
    for (id, text, kinds, has_plaintext) in [
        ("501", "!질문", ["message", "image"].as_slice(), false),
        ("502", "!도움 질문 텍스트", &["message"], true),
    ] {
        let sent_before = fixture.iris.sent().len();
        send_incoming(&fixture, id, text).await;
        let sent = &fixture.iris.sent()[sent_before..];
        let sent_kinds: Vec<_> = sent.iter().map(|sent| sent.kind).collect();
        assert_eq!(sent_kinds, kinds, "{text}");
        assert_eq!(sent[0].body.contains(&plaintext), has_plaintext, "{text}");
    }
    fixture.close().await;
}

async fn assert_replies(setup: super::fixture::Setup, cases: &[(&str, String)]) {
    use chatbot_features::types::IncomingMentionTarget;

    let fixture = super::fixture::Fixture::start(setup).await;
    for (index, (text, expected)) in cases.iter().enumerate() {
        let mut incoming = super::fixture::message(&format!("6{index:02}"), text);
        incoming.mentions = vec![IncomingMentionTarget {
            user_id: "777".to_owned(),
            nickname: "민수".to_owned(),
            len: 2,
            ..IncomingMentionTarget::default()
        }];
        let replies_before = fixture.bodies().len();
        deliver(&fixture, incoming).await;
        assert_eq!(
            fixture.bodies()[replies_before..],
            [expected.as_str()],
            "{text}"
        );
    }
    fixture.close().await;
}

#[tokio::test]
async fn identity_persona_chat_and_admin_commands_reach_the_handler_they_name() {
    use std::sync::Arc;

    use chatbot_admin::{Authorizer, Role, RuntimeSummary};
    use chatbot_commands::adminchat::Chat;

    use super::fixture::{ROOM, USER};

    let reply = |key: &str| super::catalog().get(key, &[]);
    let choices = choice_list();
    let current = PersonaId::default().display_name();
    let chosen = PersonaId::Miku.display_name();
    let status = [
        ("Current", &current as &dyn std::fmt::Display),
        ("Choices", &choices),
    ];
    let authorizer = Authorizer::new("", [(USER.to_owned(), Role::Viewer)], None);
    let setup = super::fixture::Setup {
        admin_chat: Chat::new(
            &[ROOM.to_owned()],
            Some(Arc::new(authorizer)),
            RuntimeSummary::default(),
        ),
        ..super::fixture::Setup::default()
    };
    let cases = [
        ("!룸아이디", ROOM.to_owned()),
        ("!내아이디", USER.to_owned()),
        (
            "!질문 페르소나",
            super::catalog().get("bot.persona.status", &status),
        ),
        (
            "!질문 페르소나 미쿠",
            super::catalog().get("bot.persona.changed", &[("Current", &chosen)]),
        ),
        ("!채팅량", reply("bot.errors.generation_failed")),
        ("!채팅 민수", "사용법: !채팅 @닉네임".to_owned()),
        ("!관리자", reply("bot.admin.usage")),
    ];
    assert_replies(setup, &cases).await;
}

#[tokio::test]
async fn profile_commands_reach_the_handler_they_name() {
    use std::collections::BTreeMap;

    use chatbot_media::profile::Roster;

    use super::fixture::ROOM;

    let designated = BTreeMap::from([(format!("{ROOM}/777"), "고정이".to_owned())]);
    let setup = super::fixture::Setup {
        roster: Roster::from_room_scoped(&designated, &BTreeMap::new()),
        ..super::fixture::Setup::default()
    };
    let reply = |key: &str| super::catalog().get(key, &[]);
    let cases = [
        ("!프로필 @민수", reply("bot.profile.lookup_failed")),
        ("!누구 @민수", reply("bot.who.lookup_failed")),
        ("!닉검색 민수", reply("bot.nicksearch.lookup_failed")),
        ("!고정닉", "고정닉 목록 — 1명\n• 고정이".to_owned()),
        ("!고정닉 민수", reply("bot.designated.not_found")),
    ];
    assert_replies(setup, &cases).await;
}

#[tokio::test]
async fn session_commands_reach_the_handler_they_name() {
    let reply = |key: &str| super::catalog().get(key, &[]);
    let first = |key: &str| super::catalog().get(key, &[("Seq", &1_i64)]);
    let cases = [
        ("!세션", reply("bot.session.list_empty")),
        ("!세션 새로", first("bot.session.new_done")),
        ("!세션 1", first("bot.session.load_done")),
        ("!세션 핀 1", first("bot.session.pin_done")),
        ("!세션 핀해제 1", first("bot.session.unpin_done")),
        ("!세션 삭제 1", first("bot.session.delete_done")),
        ("!리셋", reply("bot.reset.done")),
    ];
    assert_replies(super::fixture::Setup::default(), &cases).await;
}
