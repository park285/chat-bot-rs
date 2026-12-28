use std::future::pending;
use std::pin::Pin;
use std::time::Duration;

use chatbot_commands::answer::progress::Notices;
use chatbot_features::irisreply::{FailureClass, TransportError};
use chatbot_features::types::{Handoff, HandoffGuard, MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_inbox::{Outcome, Processing};
use chatbot_provider::ai::{CompletionRequest, Generator};
use chatbot_state::storage::webhook_inbox::{CommandEffect, DeadReason, Settlement, Transition};
use iris_client::{Error, HttpError};
use tokio::sync::Notify;
use tokio::time::{Instant, timeout_at};

use super::{Fixture, QUESTION, admit, paused, unsent};
use crate::reply::reply_command;
use crate::scope::Attribution;

struct PendingRetry<'a> {
    fixture: &'a Fixture,
    context: &'a MessageContext,
    attempts: usize,
    reject: &'a Notify,
}

impl HandoffGuard for PendingRetry<'_> {
    fn permits(&self) -> Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async {
            if self.fixture.iris.0.transport.script().sent.len() == self.attempts {
                self.reject.notify_one();
                return pending().await;
            }
            self.context.permits().await
        })
    }
}

impl PolicyReplier for PendingRetry<'_> {
    async fn send_reply_with_policy(
        &self,
        context: &MessageContext,
        message: &str,
        policy: ReplyPolicy,
    ) -> bool {
        let replies = &self.fixture.service.handle.replies;
        let command = reply_command(context, message);
        let result = replies
            .send_command(Handoff {
                command: &command,
                guard: Some(self),
            })
            .await;
        replies.settle(result, context, policy)
    }
}

fn reissue() -> TransportError {
    TransportError::new(
        FailureClass {
            conflict: Some(iris_client::ReplyConflict::FailedBeforeHandoff),
            permanent: true,
            ..FailureClass::default()
        },
        "reissue",
    )
}

fn limited() -> TransportError {
    Error::http(HttpError::new(429, "https://iris.test/reply", "")).into()
}

#[tokio::test]
async fn rejection_while_retry_authorization_is_pending_keeps_only_prior_uncertainty() {
    for (prior, refusal, expected) in [
        (None, unsent(), DeadReason::Permanent),
        (Some(limited()), unsent(), DeadReason::OutcomeUnknown),
        (None, reissue(), DeadReason::Permanent),
        (Some(limited()), reissue(), DeadReason::OutcomeUnknown),
    ] {
        let (f, generator) = paused(true).await;
        let (repo, incoming) = admit(&f, QUESTION).await;
        let item = repo.claim(1).await.expect("claim").items.remove(0);
        let mut context = MessageContext::from_incoming(&incoming);
        context.inbox_claim = Some(repo.effect_claim(&item));
        assert!(context.begin_effect(CommandEffect::Generation, None).await);
        let owner = PendingRetry {
            fixture: &f,
            context: &context,
            attempts: 1 + usize::from(prior.is_some()),
            reject: &generator.resume,
        };
        f.iris
            .0
            .transport
            .script()
            .responses
            .extend(prior.into_iter().chain([refusal]).map(Err));
        let deadline = Instant::now() + Duration::from_secs(10);
        let notices = Notices {
            replier: &owner,
            context: &context,
            messages: f.service.handle.replies.messages(),
            metrics: &f.metrics,
            first: Duration::ZERO,
            second: Duration::from_secs(30),
            deadline,
        };
        let processing = Processing::default();
        let request = CompletionRequest::default();
        let work = f.generator.generate(&request, deadline, None);
        let scope = Attribution::Message(processing.clone()).scope(notices.around(work));
        let error = timeout_at(deadline, scope)
            .await
            .expect("retry authorization reached")
            .expect_err("provider rejection");
        assert!(error.rejected());
        assert_eq!(f.requests().len(), 1);
        assert_eq!(f.iris.sent().len(), owner.attempts);
        context.record_generation_rejection().await;
        let outcome = processing.settled().await;
        let settlement = match outcome {
            Outcome::Success => Settlement::Succeeded,
            Outcome::Unknown => Settlement::Retry {
                detail: outcome.as_str(),
                available_at: item.eligible_at,
                max_attempts: 1,
                terminal: outcome.dead_reason(),
            },
            other => panic!("unexpected notice outcome: {other:?}"),
        };
        assert_eq!(
            repo.settle(&item, settlement, None).await.expect("settle"),
            Transition::Dead(expected)
        );
        f.close().await;
    }
}

#[tokio::test]
async fn timeout_before_generation_preserves_only_unresolved_progress() {
    use crate::command::{CommandStage, Settlement as JobSettlement};
    use chatbot_features::types::JobOutcome;

    for (refusal, expected) in [
        (unsent(), JobSettlement::FailedBeforeWork),
        (reissue(), JobSettlement::FailedBeforeWork),
        (limited(), JobSettlement::Settled(Outcome::Unknown)),
    ] {
        let (f, generator) = paused(false).await;
        let (repo, incoming) = admit(&f, QUESTION).await;
        let item = repo.claim(1).await.expect("claim").items.remove(0);
        let mut context = MessageContext::from_incoming(&incoming);
        context.inbox_claim = Some(repo.effect_claim(&item));
        let owner = PendingRetry {
            fixture: &f,
            context: &context,
            attempts: 1,
            reject: &generator.resume,
        };
        f.iris
            .0
            .transport
            .script()
            .responses
            .push_back(Err(refusal));
        let deadline = Instant::now() + Duration::from_secs(10);
        let notices = Notices {
            replier: &owner,
            context: &context,
            messages: f.service.handle.replies.messages(),
            metrics: &f.metrics,
            first: Duration::ZERO,
            second: Duration::from_secs(30),
            deadline,
        };
        let stage = CommandStage::default();
        let scope =
            Attribution::Job(stage.clone()).scope(notices.around(generator.resume.notified()));
        timeout_at(deadline, scope).await.expect("pending retry");
        assert_eq!(stage.settle(JobOutcome::Timeout), expected);
        assert_eq!(f.requests().len(), 0);
        assert_eq!(f.iris.sent().len(), 1);
        f.close().await;
    }
}
