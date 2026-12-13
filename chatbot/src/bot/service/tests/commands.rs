use std::future::{Future, ready};

use crate::bot::irisreply::client_request_id;
use crate::bot::persona::PersonaId;
use crate::bot::service::commands::hangang::{HangangReport, hangang};
use crate::bot::service::commands::help::help_client_request_id;
use crate::bot::service::commands::persona::{choice_list, display_name};
use crate::bot::service::commands::stock::{admit_stock, format_candidates, stock_context};
use crate::bot::stock::Resolution;
use crate::inbox::Outcome;
use crate::integrations::tossinvest::Market;
use crate::tests::support::logs::Logs;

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
    assert_eq!(listed.lines().count(), 5);
    assert!(listed.starts_with(&format!("종목0 · 000000 ({})", Market::Kospi.as_str())));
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

pub(super) fn not_sent() -> crate::bot::irisreply::TransportError {
    use iris_client::{Error, ErrorKind};
    crate::bot::irisreply::TransportError::from(Error::from_kind(ErrorKind::NotSent {
        message: "connect refused".into(),
        cause: Some(Box::new(Error::from_kind(ErrorKind::Retryable))),
    }))
}

async fn hangang_pipeline(error: crate::bot::irisreply::TransportError) -> Outcome {
    use crate::bot::service::scope::Attribution;
    use crate::inbox::Processing;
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
    error: crate::bot::irisreply::TransportError,
) -> crate::bot::service::command::Settlement {
    use crate::bot::service::command::CommandStage;
    use crate::bot::service::scope::Attribution;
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
    stage.settle(crate::bot::types::JobOutcome::Success)
}

#[tokio::test]
async fn hangang_delivery_failures_reach_the_processing_and_async_job_outcomes() {
    use crate::bot::irisreply::{FailureClass, TransportError};
    use crate::bot::service::command::Settlement;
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
    use crate::bot::irisreply::{DeliveryError, ReplyKind, TransportError};
    use crate::bot::service::reply::delivery_outcome;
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
    use crate::bot::service::scope::Attribution;
    use crate::bot::types::PolicyReplier;
    use crate::inbox::Processing;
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
        crate::bot::types::ReplyPolicy::new("send_failed"),
    ));
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(1), send)
            .await
            .is_err()
    );
    assert_eq!(processing.settled().await, Outcome::Unknown);
}

async fn send_incoming(fixture: &super::fixture::Fixture, id: &str, text: &str) {
    use crate::bot::service::scope::Attribution;
    use crate::inbox::Processing;
    let processing = Processing::default();
    Box::pin(
        Attribution::Message(processing.clone()).scope(
            fixture
                .service
                .handle_incoming(&processing, super::fixture::message(id, text)),
        ),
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
    use super::fixture::{ROOM, USER};
    use crate::bot::service::userlock::owner_lock_key;
    use crate::bot::types::{LockScope, MessageContext};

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
