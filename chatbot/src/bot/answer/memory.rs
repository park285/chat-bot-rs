use std::future::Future;
use std::sync::Arc;

use tokio::time::Instant;

use crate::session::{Exchange, PreGeneration, Session, SessionError, Store, StoreError};

pub trait Memory: Send + Sync + 'static {
    fn load(&self, session_id: &str) -> impl Future<Output = Result<Session, StoreError>> + Send;

    fn apply_turn(
        &self,
        exchange: &Exchange<'_>,
        deadline: Instant,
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
    ) -> Result<(), SessionError> {
        self.commit_turn(exchange, deadline).await
    }

    async fn compact(&self, request: PreGeneration<'_>) -> Result<bool, StoreError> {
        self.compact_before_generation(request).await
    }

    fn admission_limit(&self, model: &str) -> i64 {
        self.input_admission_limit(model)
    }
}

impl<M: Memory> Memory for Arc<M> {
    fn load(&self, session_id: &str) -> impl Future<Output = Result<Session, StoreError>> + Send {
        M::load(self, session_id)
    }

    fn apply_turn(
        &self,
        exchange: &Exchange<'_>,
        deadline: Instant,
    ) -> impl Future<Output = Result<(), SessionError>> + Send {
        M::apply_turn(self, exchange, deadline)
    }

    fn compact(
        &self,
        request: PreGeneration<'_>,
    ) -> impl Future<Output = Result<bool, StoreError>> + Send {
        M::compact(self, request)
    }

    fn admission_limit(&self, model: &str) -> i64 {
        M::admission_limit(self, model)
    }
}
