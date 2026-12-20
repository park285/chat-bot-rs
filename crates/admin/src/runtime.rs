use chatbot_observability::DrawCounters;
use chatbot_observability::health::{DependencySnapshot, DependencyStatus};
use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerProfileSummary {
    pub contract_version: u32,
    pub profile_id: String,
    pub profile_hash: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawPoolSummary {
    pub workers_configured: usize,
    pub queue_size: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DrawCountersSummary {
    pub accepted_count: u64,
    pub queue_full_count: u64,
}

impl From<DrawCounters> for DrawCountersSummary {
    fn from(counters: DrawCounters) -> Self {
        Self {
            accepted_count: counters.accepted,
            queue_full_count: counters.queue_full,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeSummary {
    pub metrics_enabled: bool,
    pub guard_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack_worker_profile: Option<WorkerProfileSummary>,
    pub handler_timeout: String,
    pub shutdown_timeout: String,
    pub worker_shutdown_timeout: String,
    pub transport: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draw_pool: Option<DrawPoolSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draw_counters: Option<DrawCountersSummary>,
}

impl RuntimeSummary {
    #[must_use]
    pub fn with_draw_counters(mut self, counters: DrawCounters) -> Self {
        if self.draw_counters.is_some() {
            self.draw_counters = Some(counters.into());
        }
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusResponse {
    pub status: &'static str,
    pub started_at: String,
    pub uptime_seconds: u64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub admin_user_id: String,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub admin_role: &'static str,
    pub dependencies: DependencyStatus,
    pub runtime: RuntimeSummary,
}

impl StatusResponse {
    pub fn new(snapshot: &DependencySnapshot, runtime: RuntimeSummary) -> Self {
        Self {
            status: snapshot.status_text(),
            dependencies: snapshot.dependencies,
            runtime,
            ..Self::default()
        }
    }
}
