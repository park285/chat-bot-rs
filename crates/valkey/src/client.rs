use std::sync::Arc;

use chatbot_observability::health;
use redis::RedisError;
use redis::aio::ConnectionManager;

use super::sampler::InfoSource;

#[derive(Clone)]
pub struct Valkey {
    connection: ConnectionManager,
    endpoint: Arc<str>,
}

impl health::Dependency for Valkey {
    fn ping(&self) -> health::DependencyFuture<'_, Result<(), health::ProbeError>> {
        Box::pin(async move { Self::ping(self).await.map_err(health::ProbeError::from) })
    }

    fn close(&self) -> health::DependencyFuture<'_, ()> {
        Box::pin(async {})
    }
}

impl Valkey {
    pub(super) fn new(connection: ConnectionManager, endpoint: String) -> Self {
        Self {
            connection,
            endpoint: endpoint.into(),
        }
    }

    pub fn connection(&self) -> ConnectionManager {
        self.connection.clone()
    }

    pub async fn ping(&self) -> Result<(), RedisError> {
        redis::cmd("PING")
            .query_async::<()>(&mut self.connection.clone())
            .await
    }
}

impl InfoSource for Valkey {
    type Error = RedisError;

    fn endpoint(&self) -> &str {
        &self.endpoint
    }

    async fn info(&self) -> Result<String, RedisError> {
        redis::cmd("INFO")
            .arg("memory")
            .arg("stats")
            .arg("errorstats")
            .arg("persistence")
            .query_async(&mut self.connection.clone())
            .await
    }
}
