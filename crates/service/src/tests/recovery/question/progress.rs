mod authorization;

use std::sync::Arc;
use std::time::Duration;

use chatbot_features::irisreply::TransportError;
use chatbot_features::types::MessageContext;
use chatbot_inbox::Outcome;
use chatbot_provider::ai::{
    CompletionRequest, CompletionResult, Generation, GenerationError, Generator, StatusError,
};
use chatbot_quota::usage::ReplyState;
use iris_client::{Error, ErrorKind, HttpError};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::super::{
    Fixture, QUESTION, Setup, admit, assert_value, consume, message, receipt, reply_state, run,
};

struct PausedGeneration {
    resume: Notify,
    reject: bool,
}

impl Generator for PausedGeneration {
    fn generate<'a>(
        &'a self,
        _request: &'a CompletionRequest,
        _deadline: Instant,
        _operation: Option<&'a str>,
    ) -> Generation<'a> {
        Box::pin(async {
            self.resume.notified().await;
            if self.reject {
                return Err(GenerationError::new(
                    CompletionResult::default(),
                    StatusError::new("generate", 400),
                ));
            }
            Ok(CompletionResult {
                text: r#"{"response_mode":"answer","answer_body":"답변입니다"}"#.to_owned(),
                model: "fixture-model".to_owned(),
                ..CompletionResult::default()
            })
        })
    }
}

async fn paused(reject: bool) -> (Fixture, Arc<PausedGeneration>) {
    let mut setup = Setup::default();
    setup.options.answer.first_notice_delay = Duration::from_millis(1);
    let f = Fixture::start(setup).await;
    let generator = Arc::new(PausedGeneration {
        resume: Notify::new(),
        reject,
    });
    assert!(f.generator.upstream.set(generator.clone()).is_ok());
    (f, generator)
}

#[tokio::test]
async fn only_the_staged_answer_can_be_retried_after_progress_is_canceled() {
    for state in ["handoff_completed", "failed", "outcome_unknown"] {
        let (f, generator) = paused(false).await;
        let (repo, incoming) = admit(&f, QUESTION).await;
        let transport = &f.iris.0.transport;
        let pause = transport.pause_send(1);
        transport
            .script()
            .responses
            .extend([Ok(receipt("handoff_completed")), Ok(receipt(state))]);
        let finish = async {
            f.until(|f| !f.iris.sent().is_empty()).await;
            generator.resume.notify_one();
        };
        tokio::join!(consume(&f, repo), finish);
        assert!(pause.is_closed());
        assert_eq!(f.requests().len(), 1);
        let sent = f.iris.sent();
        assert_eq!(sent.len(), 2 + usize::from(state == "failed"));
        assert_ne!(sent[0].request_id, sent[1].request_id);
        if state == "failed" {
            assert_eq!(sent[1].request_id, sent[2].request_id);
            assert_eq!(sent[1].body, sent[2].body);
        }
        let context = MessageContext::from_incoming(&incoming);
        if state == "outcome_unknown" {
            assert_eq!(reply_state(&f, &context).await, ReplyState::Staged);
            assert_value(&f, "SELECT attempts FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='outcome_unknown'", 1).await;
        } else {
            assert_eq!(reply_state(&f, &context).await, ReplyState::Finalized);
            assert_value(
                &f,
                "SELECT attempts FROM iris_webhook_inbox WHERE status='completed'",
                1 + i64::from(state == "failed"),
            )
            .await;
        }
        f.close().await;
    }
}

#[tokio::test]
async fn an_ambiguous_progress_response_never_masks_the_final_handoff() {
    for shutdown in [false, true] {
        let (f, generator) = paused(false).await;
        let transport = &f.iris.0.transport;
        transport
            .script()
            .responses
            .push_back(Ok(receipt("outcome_unknown")));
        let pause = shutdown.then(|| transport.pause_send(2));
        let finish = async {
            f.until(|f| !f.iris.sent().is_empty()).await;
            generator.resume.notify_one();
            if shutdown {
                f.until(|f| f.iris.sent().len() == 2).await;
                f.service.handle.pools.for_kind(crate::jobs::ASK).shut();
            }
        };
        let (outcome, ()) = tokio::join!(run(&f, message("79039", QUESTION)), finish);
        if let Some(pause) = pause {
            assert!(pause.is_closed());
            assert_eq!(outcome, Outcome::Unknown);
        } else {
            assert_eq!(outcome, Outcome::Success);
        }
        assert_eq!(f.requests().len(), 1);
        assert_eq!(f.iris.sent().len(), 2);
        f.close().await;
    }
}

fn unsent() -> TransportError {
    TransportError::from(Error::from_kind(ErrorKind::NotSent {
        message: "connect refused".into(),
        cause: Some(Box::new(Error::from_kind(ErrorKind::Retryable))),
    }))
}

#[tokio::test]
async fn rejection_during_progress_retry_preserves_only_unresolved_handoffs() {
    const PERMANENT: &str = "SELECT attempts FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='permanent'";
    const UNKNOWN: &str = "SELECT attempts FROM iris_webhook_inbox WHERE status='manual_review' AND terminal_reason='outcome_unknown'";
    let limited = Error::http(HttpError::new(429, "https://iris.test/reply", ""));
    for (prior, in_flight, expected) in [
        (None, false, PERMANENT),
        (Some(TransportError::from(limited)), false, UNKNOWN),
        (None, true, UNKNOWN),
    ] {
        let (f, generator) = paused(true).await;
        let (repo, _) = admit(&f, QUESTION).await;
        let transport = &f.iris.0.transport;
        let attempts = 1 + usize::from(prior.is_some() || in_flight);
        transport
            .script()
            .responses
            .extend(prior.into_iter().chain([unsent()]).map(Err));
        let first = transport.pause_send(1);
        let reject = async {
            f.until(|f| !f.iris.sent().is_empty() && !f.requests().is_empty())
                .await;
            tokio::time::pause();
            let retry = in_flight.then(|| transport.pause_send(2));
            first.send(()).expect("release first progress send");
            tokio::time::sleep(Duration::from_millis(1)).await;
            f.until(|f| f.iris.sent().len() == attempts).await;
            generator.resume.notify_one();
            tokio::time::resume();
            retry
        };
        let ((), retry) = tokio::join!(consume(&f, repo), reject);
        if let Some(retry) = retry {
            assert!(retry.is_closed());
        }
        assert_eq!(f.requests().len(), 1);
        let sent = f.iris.sent();
        assert_eq!(sent.len(), attempts + 1);
        if attempts == 2 {
            assert_eq!(sent[0].request_id, sent[1].request_id);
        }
        assert_ne!(sent[0].request_id, sent[attempts].request_id);
        assert_value(&f, "SELECT count(*) FROM chatbot_webhook_inbox_metadata WHERE command_effect='provider_rejected'", 1).await;
        assert_value(&f, expected, 1).await;
        f.close().await;
    }
}

#[tokio::test]
async fn progress_uncertainty_survives_shutdown_or_rejection_before_staging() {
    for shutdown in [false, true] {
        let (f, generator) = paused(true).await;
        let pause = f.iris.0.transport.pause_send(1);
        let interrupt = async {
            f.until(|f| !f.iris.sent().is_empty() && !f.requests().is_empty())
                .await;
            if shutdown {
                f.service.handle.pools.for_kind(crate::jobs::ASK).shut();
            } else {
                generator.resume.notify_one();
            }
        };
        let (outcome, ()) = tokio::join!(run(&f, message("79038", QUESTION)), interrupt);
        assert_eq!(outcome, Outcome::Unknown);
        assert!(pause.is_closed());
        assert_eq!(f.requests().len(), 1);
        assert_eq!(f.iris.sent().len(), 1 + usize::from(!shutdown));
        assert_value(&f, "SELECT count(*) FROM question_reply_outbox", 0).await;
        f.close().await;
    }
}

#[tokio::test]
async fn interrupted_staging_waits_for_the_owned_answer_before_resolving_progress() {
    use crate::command::{CommandStage, Settlement as JobSettlement};
    use crate::scope::Attribution;
    use chatbot_commands::answer::{Runtime, Staging, progress::Notices};
    use chatbot_features::types::JobOutcome;
    use chatbot_quota::usage::{Answer, Content};
    use chatbot_state::storage::webhook_inbox::{Settlement, Transition};

    for replaced in [false, true] {
        let f = Fixture::start(Setup::default()).await;
        let (repo, incoming) = admit(&f, QUESTION).await;
        let item = repo.claim(1).await.expect("claim").items.remove(0);
        let handle = &f.service.handle;
        let mut context = handle
            .resolve_question_session(&MessageContext::from_incoming(&incoming))
            .await
            .expect("session");
        context.inbox_claim = Some(repo.effect_claim(&item));
        let stage = CommandStage::default();
        let release = Attribution::Job(stage.clone())
            .scope(async {
                let deadline = Instant::now() + Duration::from_secs(10);
                assert!(handle.begin_generation(&context, deadline).await);
                let pause = f.iris.0.transport.pause_send(1);
                Notices {
                    replier: handle,
                    context: &context,
                    messages: handle.replies.messages(),
                    metrics: &f.metrics,
                    first: Duration::ZERO,
                    second: Duration::from_secs(30),
                    deadline,
                }
                .around(f.until(|f| !f.iris.sent().is_empty()))
                .await;
                assert!(pause.is_closed());
                if replaced {
                    f.state
                        .exec(
                            "UPDATE iris_webhook_inbox SET claim_token='replacement'",
                            vec![],
                        )
                        .await
                        .expect("replace");
                }
                let release = f.state.hold_writer().await;
                let staging = Staging {
                    reply_text: "저장한 응답".into(),
                    content: Content::Answer(Box::new(Answer {
                        storage_text: "저장한 응답".into(),
                        model: "fixture-model".into(),
                        ..Answer::default()
                    })),
                };
                tokio::select! {
                    biased;
                    _ = handle.stage_reply(&context, staging) => panic!("writer is held"),
                    () = std::future::ready(()) => {}
                }
                release
            })
            .await;
        let receipts = stage.join_receipts();
        tokio::pin!(receipts);
        tokio::select! {
            biased;
            () = &mut receipts => panic!("stage receipt missing"),
            () = std::future::ready(()) => {}
        }
        release.send(()).expect("release writer");
        receipts.await;
        let outcome = stage.settle(JobOutcome::Timeout);
        if replaced {
            assert_eq!(outcome, JobSettlement::Settled(Outcome::Unknown));
            assert_value(&f, "SELECT count(*) FROM question_reply_outbox", 0).await;
        } else {
            assert_eq!(outcome, JobSettlement::Settled(Outcome::Timeout));
            assert_eq!(reply_state(&f, &context).await, ReplyState::Staged);
            let retry = Settlement::Retry {
                detail: Outcome::Timeout.as_str(),
                available_at: item.eligible_at,
                max_attempts: 3,
                terminal: None,
            };
            assert_eq!(
                repo.settle(&item, retry, None).await.expect("retry"),
                Transition::Retry
            );
            consume(&f, repo).await;
            assert_eq!(reply_state(&f, &context).await, ReplyState::Finalized);
            assert_eq!(f.iris.sent().len(), 2);
            assert_eq!(f.requests().len(), 0);
        }
        f.close().await;
    }
}
