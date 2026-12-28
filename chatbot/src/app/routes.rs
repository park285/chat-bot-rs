use iris_client::webhook::PATH_WEBHOOK;

use super::settings::Settings;

const ADMIN_TREE: &str = "/admin/";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Webhook,
    Health,
    Ready,
    ReadyRuntime,
    ReadyRuntimeAdmin,
    Metrics,
    AdminMetrics,
    Admin,
    Workers,
}

pub(super) struct Table {
    entries: Vec<(&'static str, Route)>,
}

impl Table {
    pub(super) fn ingress(settings: &Settings, admin: bool) -> Self {
        let mut entries = vec![(PATH_WEBHOOK, Route::Webhook)];
        if settings.metrics.enabled && settings.metrics.public {
            entries.push(("/metrics", Route::Metrics));
        }
        if !settings.ready_runtime_withheld && settings.ready.runtime_public {
            entries.push(("/ready/runtime", Route::ReadyRuntime));
        }
        if admin {
            if settings.ready_runtime_withheld {
                entries.push(("/ready/runtime", Route::ReadyRuntimeAdmin));
            }
            if settings.metrics.enabled {
                entries.push(("/admin/metrics", Route::AdminMetrics));
            }
            entries.push((ADMIN_TREE, Route::Admin));
        }
        entries.extend([("/health", Route::Health), ("/ready", Route::Ready)]);
        Self { entries }
    }

    pub(super) fn listener() -> Self {
        Self {
            entries: vec![
                ("/metrics", Route::Metrics),
                ("/diagnostics/workers", Route::Workers),
            ],
        }
    }

    pub(super) fn resolve(&self, path: &str) -> Option<Route> {
        let exact = self.entries.iter().find(|(pattern, _)| *pattern == path);
        let tree = || {
            self.entries
                .iter()
                .find(|(pattern, _)| pattern.ends_with('/') && path.starts_with(pattern))
        };
        exact.or_else(tree).map(|(_, route)| *route)
    }
}
