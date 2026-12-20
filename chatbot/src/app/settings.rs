use std::time::Duration;

use chatbot_provider::config::{self, Config, Secret};

#[derive(Clone)]
pub struct Settings {
    pub metrics: Metrics,
    pub ready: config::Ready,
    pub ready_runtime_withheld: bool,
    pub http: config::HttpTimeouts,
    pub h3: config::H3Server,
    pub webhook_token: Secret,
    pub inbox: config::Inbox,
    pub session: config::Session,
    pub worker_shutdown: Duration,
}

#[derive(Clone)]
pub struct Metrics {
    pub enabled: bool,
    pub public: bool,
    pub listen: Option<String>,
    pub auth_token: Secret,
}

impl From<&Config> for Settings {
    fn from(config: &Config) -> Self {
        Self {
            metrics: Metrics {
                enabled: config.metrics.enabled,
                public: config.metrics.public,
                listen: config
                    .metrics
                    .listener
                    .as_ref()
                    .map(|listener| listener.addr.clone()),
                auth_token: config.metrics.auth_token.clone(),
            },
            ready: config.ready,
            ready_runtime_withheld: config.admin.enabled
                && !config.admin.token.expose().trim().is_empty(),
            http: config.http,
            h3: config.h3.clone(),
            webhook_token: config.iris.webhook_token.clone(),
            inbox: config.workers.inbox,
            session: config.session,
            worker_shutdown: config.workers.shutdown_timeout,
        }
    }
}

impl Settings {
    pub(super) fn metrics_listen(&self) -> Option<&str> {
        self.metrics
            .listen
            .as_deref()
            .filter(|_| self.metrics.enabled)
    }

    pub(super) fn close_budget(&self) -> Duration {
        self.http.shutdown * 2 + self.worker_shutdown * 3
    }
}

pub(super) const fn inbox_settings(inbox: &config::Inbox) -> chatbot_inbox::Settings {
    chatbot_inbox::Settings {
        workers: inbox.workers,
        queue_size: inbox.prefetch_capacity,
        job_timeout: inbox.attempt_timeout,
        max_queue_age: inbox.max_queue_age,
        cleanup_timeout: inbox.cleanup_timeout,
        finalize_concurrency: inbox.finalize_concurrency,
        finalize_capacity: inbox.finalize_capacity,
        poll_interval: inbox.poll_interval,
        claim_batch_size: inbox.claim_batch_size,
        retry_base_delay: inbox.retry_base_delay,
        max_attempts: inbox.max_attempts,
        prune_interval: inbox.prune_interval,
        prune_batch_size: inbox.prune_batch_size,
        prune_max_batches: inbox.prune_max_batches,
        admit_timeout: inbox.admit_timeout,
    }
}
