use chatbot_admin::{
    Authorizer, DrawCountersSummary, DrawPoolSummary, RateLimiter, Role, RuntimeSummary,
    WorkerProfileSummary,
};
use chatbot_provider::config::{Admin, AdminRole, Config};

const fn role(role: AdminRole) -> Role {
    match role {
        AdminRole::Viewer => Role::Viewer,
        AdminRole::Operator => Role::Operator,
        AdminRole::Admin => Role::Admin,
    }
}

pub(super) fn authorizer(admin: &Admin) -> Authorizer {
    let admins = admin.user_ids.iter().map(|id| (id.clone(), Role::Admin));
    let overrides = admin
        .user_roles
        .iter()
        .map(|(id, value)| (id.clone(), role(*value)));
    let limiter = RateLimiter::new(admin.rate_limit, admin.rate_window);
    Authorizer::new(admin.token.expose(), admins.chain(overrides), limiter)
}

pub(super) fn summary(config: &Config) -> RuntimeSummary {
    let workers = &config.workers;
    let profile = &workers.profile;
    let draw = &workers.draw.pool;
    RuntimeSummary {
        metrics_enabled: config.metrics.enabled,
        guard_enabled: config.guard.enabled,
        stack_worker_profile: Some(WorkerProfileSummary {
            contract_version: workercontract::CONTRACT_VERSION,
            profile_id: profile.profile().profile_id.clone(),
            profile_hash: profile.hash().to_owned(),
        }),
        handler_timeout: chatbot_platform::duration::format(workers.inbox.attempt_timeout),
        shutdown_timeout: chatbot_platform::duration::format(config.http.shutdown),
        worker_shutdown_timeout: chatbot_platform::duration::format(workers.shutdown_timeout),
        transport: config.iris.client.transport.as_str().to_owned(),
        draw_pool: (draw.workers != 0 || draw.queue_capacity != 0).then_some(DrawPoolSummary {
            workers_configured: draw.workers,
            queue_size: draw.queue_capacity,
        }),
        draw_counters: Some(DrawCountersSummary::default()),
    }
}
