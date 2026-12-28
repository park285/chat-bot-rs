use std::path::PathBuf;

use super::super::routes::{Route, Table};
use super::super::settings::Settings;
use super::cert::Identity;
use super::support;

fn settings() -> Settings {
    support::settings(&Identity {
        ca_file: PathBuf::new(),
        ca_pem: String::new(),
        cert_file: PathBuf::new(),
        key_file: PathBuf::new(),
    })
}

#[test]
fn paths_resolve_only_to_the_registered_pattern() {
    let table = Table::ingress(&settings(), false);
    for (path, route) in [
        ("/health", Route::Health),
        ("/ready", Route::Ready),
        ("/webhook/iris", Route::Webhook),
        ("/ready/runtime", Route::ReadyRuntime),
    ] {
        assert_eq!(table.resolve(path), Some(route), "{path}");
    }
    for path in [
        "/",
        "/health/",
        "//health",
        "/./health",
        "/x/../health",
        "/%68ealth",
        "/ready%2Fruntime",
        "/admin/status",
    ] {
        assert_eq!(table.resolve(path), None, "{path}");
    }
}

#[test]
fn admin_paths_share_one_route_except_metrics() {
    let table = Table::ingress(&settings(), true);
    assert_eq!(table.resolve("/admin/metrics"), Some(Route::AdminMetrics));
    for path in ["/admin/", "/admin/status", "/admin/%6detrics"] {
        assert_eq!(table.resolve(path), Some(Route::Admin), "{path}");
    }
    for path in ["/admin", "/Admin/status", "/admin%2Fstatus"] {
        assert_eq!(table.resolve(path), None, "{path}");
    }
}

#[test]
fn feature_flags_gate_ingress_routes() {
    let routed = |adjust: fn(&mut Settings), path: &str| {
        let mut settings = settings();
        adjust(&mut settings);
        Table::ingress(&settings, false).resolve(path)
    };
    assert_eq!(routed(|_| {}, "/metrics"), Some(Route::Metrics));
    assert_eq!(
        routed(|settings| settings.metrics.enabled = false, "/metrics"),
        None
    );
    assert_eq!(
        routed(|settings| settings.metrics.public = false, "/metrics"),
        None
    );
    assert_eq!(routed(|_| {}, "/ready/runtime"), Some(Route::ReadyRuntime));
    assert_eq!(
        routed(
            |settings| settings.ready.runtime_public = false,
            "/ready/runtime"
        ),
        None
    );
    assert_eq!(
        routed(
            |settings| settings.ready_runtime_withheld = true,
            "/ready/runtime"
        ),
        None
    );
    assert_eq!(routed(|_| {}, "/diagnostics/workers"), None);
}

#[test]
fn listener_serves_only_metrics_and_workers() {
    let table = Table::listener();
    assert_eq!(table.resolve("/metrics"), Some(Route::Metrics));
    assert_eq!(table.resolve("/diagnostics/workers"), Some(Route::Workers));
    assert_eq!(table.resolve("/health"), None);
}

#[test]
fn metrics_listener_requires_the_enabled_flag() {
    let mut settings = settings();
    settings.metrics.listen = Some("127.0.0.1:0".to_owned());
    assert_eq!(settings.metrics_listen(), Some("127.0.0.1:0"));
    settings.metrics.enabled = false;
    assert_eq!(settings.metrics_listen(), None);
}
