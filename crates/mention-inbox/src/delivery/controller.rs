use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::SystemTime;

use chatbot_media::profile::Lookup;
use tokio::sync::Semaphore;

use super::ports::{DigestSender, Store};
use super::retry::{prepare_expired, retry_expired};
use super::validation::{
    ReturnTarget, deliverable, return_candidate, validate_envelope, validate_items, validate_ready,
};
use crate::lock::ClaimLocks;
use crate::{
    Claim, Item,
    error::Error,
    identity::{client_request_id, short_claim_id},
    policy::AccessPolicy,
    render::render_digest,
    repository::Digest,
};
use chatbot_features::irisreply::{DeliveryError, TextReply};
use chatbot_features::types::{IncomingMessage, MarkdownReplyCommand, MessageContext};
use chatbot_platform::mention_digest::{ClaimState, DeliveryMetrics, PolicyPhase, SendResult};

pub const MAX_CLAIM_RELOADS: usize = 8;
pub const MAX_CONCURRENT_RENDERS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disposition {
    Continue,
    RetryLater,
}

pub struct Deps<S, R, L> {
    pub store: S,
    pub sender: R,
    pub lookup: Option<L>,
    pub metrics: Arc<dyn DeliveryMetrics>,
    pub access: AccessPolicy,
    pub banned_user_ids: HashSet<String>,
    pub banned_room_ids: HashSet<String>,
}

pub struct Controller<S, R, L> {
    pub(super) deps: Deps<S, R, L>,
    pub(super) locks: ClaimLocks,
    pub(super) renders: Arc<Semaphore>,
}

#[derive(Debug)]
enum Failure {
    Store(Box<Error>),
    Rejected,
    Render,
    RetryExpired,
    Oversized,
    RenderAborted,
    Send(Box<DeliveryError>),
    Conflict,
}

impl Failure {
    fn store(error: Error) -> Self {
        Self::Store(Box::new(error))
    }

    const fn is_permanent(&self) -> bool {
        match self {
            Self::Store(error) => error.is_permanent() || matches!(**error, Error::ClaimNotReady),
            Self::Send(error) => error.is_permanent(),
            Self::RenderAborted => false,
            Self::Rejected
            | Self::Render
            | Self::RetryExpired
            | Self::Oversized
            | Self::Conflict => true,
        }
    }
}

type Stage = (Failure, &'static str);

impl<S: Store, R: DigestSender, L: Lookup> Controller<S, R, L> {
    pub fn new(deps: Deps<S, R, L>) -> Self {
        Self {
            locks: deps.store.claim_locks(),
            deps,
            renders: Arc::new(Semaphore::new(MAX_CONCURRENT_RENDERS)),
        }
    }

    pub async fn handle_return(
        &self,
        message: &IncomingMessage,
        meta: Option<&MessageContext>,
    ) -> Disposition {
        let Some(target) = return_candidate(message, meta).filter(|target| !self.blocked(target))
        else {
            return Disposition::Continue;
        };
        for _ in 0..MAX_CLAIM_RELOADS {
            let loaded = self
                .deps
                .store
                .load_active_claim(&target.room_id, &target.user_id)
                .await;
            let claim_id = match loaded {
                Ok(Some(claim)) => claim.id,
                Ok(None) => return Disposition::Continue,
                Err(error) => {
                    return self
                        .fail("", &Failure::store(error), "mention_digest_load_failed")
                        .await;
                }
            };
            if let Some(disposition) = self.handle_locked(&claim_id, &target).await {
                return disposition;
            }
        }
        self.observe("mention_digest_reload_exhausted", "", SendResult::Retryable);
        Disposition::RetryLater
    }

    fn blocked(&self, target: &ReturnTarget) -> bool {
        if let Some(scope) = self
            .deps
            .access
            .blocked_scope(&target.room_id, &target.user_id)
        {
            self.deps
                .metrics
                .observe_mention_inbox_policy_block(PolicyPhase::Delivery, scope, 1);
            return true;
        }
        self.deps.banned_room_ids.contains(target.room_id.trim())
            || self.deps.banned_user_ids.contains(target.user_id.trim())
    }

    async fn handle_locked(&self, claim_id: &str, target: &ReturnTarget) -> Option<Disposition> {
        let _guard = self.locks.lock(claim_id).await;
        let reloaded = self
            .deps
            .store
            .load_active_claim(&target.room_id, &target.user_id)
            .await;
        match reloaded {
            Err(error) => Some(
                self.fail(
                    claim_id,
                    &Failure::store(error),
                    "mention_digest_load_failed",
                )
                .await,
            ),
            Ok(None) => Some(Disposition::Continue),
            Ok(Some(claim)) if claim.id != claim_id => None,
            Ok(Some(claim)) => Some(self.handle_claim(claim, target).await),
        }
    }

    async fn handle_claim(&self, claim: Claim, target: &ReturnTarget) -> Disposition {
        if validate_envelope(&claim, &target.room_id, &target.user_id).is_err() {
            return self
                .fail(
                    &claim.id,
                    &Failure::Rejected,
                    "mention_digest_claim_invalid",
                )
                .await;
        }
        if retry_expired(&claim, SystemTime::now()) {
            return self
                .fail(
                    &claim.id,
                    &Failure::RetryExpired,
                    "mention_digest_retry_window_expired",
                )
                .await;
        }
        match self.prepared(claim, target.open_chat).await {
            Ok(claim) => self.deliver(claim, target.open_chat).await,
            Err((claim_id, failure)) => {
                self.fail(&claim_id, &failure, "mention_digest_prepare_failed")
                    .await
            }
        }
    }

    async fn prepared(&self, claim: Claim, open_chat: bool) -> Result<Claim, (String, Failure)> {
        if claim.state != ClaimState::Preparing {
            return Ok(claim);
        }
        self.prepare(&claim, open_chat).await.map_err(|failure| {
            let failure = if prepare_expired(&claim, SystemTime::now()) {
                Failure::RetryExpired
            } else {
                failure
            };
            (claim.id.clone(), failure)
        })
    }

    async fn prepare(&self, claim: &Claim, open_chat: bool) -> Result<Claim, Failure> {
        let items = self
            .deps
            .store
            .list_claim_items(&claim.id)
            .await
            .map_err(Failure::store)?;
        validate_items(claim, &items).map_err(|_| Failure::Rejected)?;
        let names = self.sender_names(&claim.room_id, &items).await;
        let markdown_body = render_digest(claim, &items, &names).map_err(|_| Failure::Render)?;
        let digest = Digest {
            markdown_body,
            rich_text: open_chat,
        };
        let prepared = self
            .deps
            .store
            .prepare_claim(&claim.id, digest)
            .await
            .map_err(Failure::store)?;
        self.deps.metrics.observe_mention_digest_items(items.len());
        Ok(prepared)
    }

    async fn sender_names(&self, room_id: &str, items: &[Item]) -> HashMap<String, String> {
        let Some(lookup) = self.deps.lookup.as_ref() else {
            return HashMap::new();
        };
        let mut requested = HashSet::new();
        let user_ids: Vec<String> = items
            .iter()
            .map(|item| item.sender_user_id.trim())
            .filter(|user_id| !user_id.is_empty() && requested.insert(*user_id))
            .map(str::to_owned)
            .collect();
        if user_ids.is_empty() {
            return HashMap::new();
        }
        let Ok(members) = lookup.members_by_user_id(room_id, &user_ids).await else {
            tracing::warn!(
                sender_count = user_ids.len(),
                "mention_digest_profile_lookup_failed"
            );
            return HashMap::new();
        };
        members
            .iter()
            .map(|member| (member.user_id.trim(), member.nickname.trim()))
            .filter(|(user_id, nickname)| !nickname.is_empty() && requested.contains(user_id))
            .map(|(user_id, nickname)| (user_id.to_owned(), nickname.to_owned()))
            .collect()
    }

    async fn deliver(&self, claim: Claim, open_chat: bool) -> Disposition {
        let reply = match self.ready_reply(&claim, open_chat).await {
            Ok(Some(reply)) => reply,
            Ok(None) => return Disposition::Continue,
            Err((failure, event)) => return self.fail(&claim.id, &failure, event).await,
        };
        let started = self
            .deps
            .store
            .record_delivery_start(&claim.id, SystemTime::now())
            .await;
        match started {
            Ok(true) => self.transmit(&claim, &reply).await,
            Ok(false) => Disposition::Continue,
            Err(error) => {
                self.fail(
                    &claim.id,
                    &Failure::store(error),
                    "mention_digest_delivery_start_failed",
                )
                .await
            }
        }
    }

    async fn transmit(&self, claim: &Claim, reply: &TextReply) -> Disposition {
        if retry_expired(claim, SystemTime::now()) {
            return self
                .fail(
                    &claim.id,
                    &Failure::RetryExpired,
                    "mention_digest_retry_window_expired",
                )
                .await;
        }
        match self.send(reply).await {
            Ok(()) => self.complete(claim).await,
            Err(failure) => self.send_failed(&claim.id, failure).await,
        }
    }

    async fn ready_reply(
        &self,
        claim: &Claim,
        open_chat: bool,
    ) -> Result<Option<TextReply>, Stage> {
        match deliverable(claim.state) {
            Some(true) => {}
            Some(false) => return Ok(None),
            None => {
                return Err((
                    Failure::store(Error::ClaimNotReady),
                    "mention_digest_state_invalid",
                ));
            }
        }
        validate_ready(claim)
            .map_err(|_| (Failure::Rejected, "mention_digest_ready_claim_invalid"))?;
        let reply = self
            .render(claim, open_chat)
            .await
            .map_err(|failure| (failure, "mention_digest_render_failed"))?;
        if retry_expired(claim, SystemTime::now()) {
            return Err((Failure::RetryExpired, "mention_digest_retry_window_expired"));
        }
        Ok(Some(reply))
    }

    async fn render(&self, claim: &Claim, open_chat: bool) -> Result<TextReply, Failure> {
        let command = MarkdownReplyCommand {
            room_id: claim.room_id.clone(),
            markdown: claim.markdown_body.clone(),
            client_request_id: client_request_id(&claim.id),
            thread_id: claim.reply_thread_id.clone(),
            mention: None,
            open_chat,
            plaintext: !claim.rich_text,
        };
        let permit = Arc::clone(&self.renders)
            .acquire_owned()
            .await
            .map_err(|_| Failure::RenderAborted)?;
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            TextReply::render_markdown(&command)
        })
        .await
        .map_err(|_| Failure::RenderAborted)?
        .map_err(|_| Failure::Oversized)
    }

    async fn send(&self, reply: &TextReply) -> Result<(), Failure> {
        match self.deps.sender.send_digest(reply).await {
            Ok(outcome) if outcome.is_confirmed() => Ok(()),
            Ok(_) => Err(Failure::Conflict),
            Err(error) => Err(Failure::Send(Box::new(error))),
        }
    }

    async fn complete(&self, claim: &Claim) -> Disposition {
        let completed = self
            .deps
            .store
            .complete_claim(&claim.id, SystemTime::now())
            .await;
        if let Err(error) = completed {
            return self
                .fail(
                    &claim.id,
                    &Failure::store(error),
                    "mention_digest_complete_failed",
                )
                .await;
        }
        self.deps
            .metrics
            .observe_mention_digest_send(SendResult::Success);
        tracing::info!(claim = %short_claim_id(&claim.id), attempt = claim.attempts + 1, "mention_digest_delivered");
        Disposition::Continue
    }

    async fn send_failed(&self, claim_id: &str, failure: Failure) -> Disposition {
        if failure.is_permanent() {
            return self
                .fail(claim_id, &failure, "mention_digest_send_failed")
                .await;
        }
        let recorded = self
            .deps
            .store
            .record_send_failure(claim_id, SystemTime::now())
            .await;
        match recorded {
            Ok(Some(failure)) if failure.state == ClaimState::Failed => self.observe(
                "mention_digest_attempt_limit_reached",
                claim_id,
                SendResult::Permanent,
            ),
            Ok(Some(_)) => self.observe(
                "mention_digest_send_failed",
                claim_id,
                SendResult::Retryable,
            ),
            Ok(None) => {}
            Err(error) => {
                self.observe(
                    "mention_digest_send_failed",
                    claim_id,
                    SendResult::Retryable,
                );
                tracing::error!(claim = %short_claim_id(claim_id), error = &error as &(dyn std::error::Error + 'static), "mention_digest_send_failure_record_failed");
            }
        }
        Disposition::Continue
    }

    async fn fail(&self, claim_id: &str, failure: &Failure, event: &'static str) -> Disposition {
        let claim_id = claim_id.trim();
        if !failure.is_permanent() || claim_id.is_empty() {
            self.observe(event, claim_id, SendResult::Retryable);
            return Disposition::RetryLater;
        }
        match self
            .deps
            .store
            .fail_claim(claim_id, SystemTime::now())
            .await
        {
            Ok(()) | Err(Error::ClaimNotFound) => {
                self.observe(event, claim_id, SendResult::Permanent);
                Disposition::Continue
            }
            Err(_) => {
                self.observe(
                    "mention_digest_failure_resolution_failed",
                    claim_id,
                    SendResult::Retryable,
                );
                Disposition::RetryLater
            }
        }
    }

    fn observe(&self, event: &'static str, claim_id: &str, result: SendResult) {
        self.deps.metrics.observe_mention_digest_send(result);
        tracing::warn!(claim = %short_claim_id(claim_id), result = result.into_str(), "{event}");
    }
}
