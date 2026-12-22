use std::future::Future;
use std::sync::Arc;

use chatbot_session::{Exchange, PreGeneration, Session, SessionError, Store, StoreError};
use chatbot_state::storage::webhook_inbox::EffectClaim;
use tokio::time::Instant;

pub trait Memory: Send + Sync + 'static {
    fn load(&self, session_id: &str) -> impl Future<Output = Result<Session, StoreError>> + Send;

    fn apply_turn(
        &self,
        exchange: &Exchange<'_>,
        deadline: Instant,
        claim: Option<Arc<EffectClaim>>,
    ) -> impl Future<Output = Result<(), SessionError>> + Send;

    fn compact(
        &self,
        request: PreGeneration<'_>,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send;

    fn admission_limit(&self, model: &str) -> i64;
}

impl Memory for Store {
    async fn load(&self, session_id: &str) -> Result<Session, StoreError> {
        self.load(session_id).await
    }

    async fn apply_turn(
        &self,
        exchange: &Exchange<'_>,
        deadline: Instant,
        claim: Option<Arc<EffectClaim>>,
    ) -> Result<(), SessionError> {
        self.commit_turn(exchange, deadline, move |tx, id| match claim {
            None => Ok(()),
            Some(claim) => claim
                .current_id(tx, id, tx.now_ms())
                .map_err(|error| SessionError::sql(&error))?
                .map(drop)
                .ok_or(SessionError::PublicationBlocked),
        })
        .await
    }

    async fn compact(&self, request: PreGeneration<'_>) -> Result<bool, StoreError> {
        self.compact_before_generation(request).await
    }

    fn admission_limit(&self, model: &str) -> i64 {
        self.input_admission_limit(model)
    }
}
