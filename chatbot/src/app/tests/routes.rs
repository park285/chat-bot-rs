use std::path::PathBuf;

use http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};

use super::super::response;
use super::super::routes::{Route, Table, Target};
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

fn resolve(table: &Table, method: &Method, target: &str) -> Target {
    table.resolve(method, &target.parse::<Uri>().expect("request target"))
}

fn redirect(location: &str) -> Target {
    Target::Redirect(location.to_owned())
}

#[test]
fn paths_resolve_to_the_registered_pattern() {
    let table = Table::ingress(&settings(), false);
    let cases = [
        ("/%68ealth", Target::Route(Route::Health)),
        ("/r%65%61dy", Target::Route(Route::Ready)),
        ("/webhook/%69ris", Target::Route(Route::Webhook)),
        ("/ready/%72untime", Target::Route(Route::ReadyRuntime)),
        ("/health%2F", Target::Missing),
        ("/%2Fhealth", Target::Missing),
        ("/ready%2Fruntime", Target::Missing),
        ("/health/", Target::Missing),
        ("/health{", Target::Missing),
        ("/health%zz", Target::Missing),
        ("//health", redirect("/health")),
        ("/./health", redirect("/health")),
        ("/x/../health", redirect("/health")),
        ("/../health", redirect("/health")),
        ("/health/.", redirect("/health")),
        ("/health//", redirect("/health/")),
        ("//health?a=b&c", redirect("/health?a=b&c")),
        ("//health?", redirect("/health")),
        ("//%68ealth", redirect("/%68ealth")),
        ("//a!b'c(d)*e", redirect("/a!b'c(d)*e")),
        ("//h%C3%A9", redirect("/h%C3%A9")),
        ("//h\u{e9}{", redirect("/h%C3%A9%7B")),
        ("/x{/..%2Fhealth", redirect("/health")),
        ("//health?q=\u{e9}", redirect("/health?q=\u{e9}")),
        ("//nope", redirect("/nope")),
    ];
    for (target, expected) in cases {
        assert_eq!(resolve(&table, &Method::GET, target), expected, "{target}");
    }
    assert_eq!(
        resolve(&table, &Method::CONNECT, "/x/../health"),
        Target::Missing
    );
}

#[test]
fn feature_flags_gate_ingress_routes() {
    let routed = |adjust: fn(&mut Settings), path: &str| {
        let mut settings = settings();
        adjust(&mut settings);
        resolve(&Table::ingress(&settings, false), &Method::GET, path)
    };
    assert_eq!(routed(|_| {}, "/metrics"), Target::Route(Route::Metrics));
    assert_eq!(
        routed(|settings| settings.metrics.enabled = false, "/metrics"),
        Target::Missing
    );
    assert_eq!(
        routed(|settings| settings.metrics.public = false, "/metrics"),
        Target::Missing
    );
    assert_eq!(
        routed(|_| {}, "/ready/runtime"),
        Target::Route(Route::ReadyRuntime)
    );
    assert_eq!(
        routed(
            |settings| settings.ready.runtime_public = false,
            "/ready/runtime"
        ),
        Target::Missing
    );
    assert_eq!(
        routed(
            |settings| settings.ready_runtime_withheld = true,
            "/ready/runtime"
        ),
        Target::Missing
    );
    assert_eq!(routed(|_| {}, "/diagnostics/workers"), Target::Missing);
}

#[test]
fn listener_serves_only_metrics_and_workers() {
    let table = Table::listener();
    assert_eq!(
        resolve(&table, &Method::GET, "/%6detrics"),
        Target::Route(Route::Metrics)
    );
    assert_eq!(
        resolve(&table, &Method::GET, "/diagnostics/%77orkers"),
        Target::Route(Route::Workers)
    );
    assert_eq!(
        resolve(&table, &Method::GET, "/./metrics?x"),
        redirect("/metrics?x")
    );
    assert_eq!(resolve(&table, &Method::GET, "/health"), Target::Missing);
}

#[test]
fn metrics_listener_requires_the_enabled_flag() {
    let mut settings = settings();
    settings.metrics.listen = Some("127.0.0.1:0".to_owned());
    assert_eq!(settings.metrics_listen(), Some("127.0.0.1:0"));
    settings.metrics.enabled = false;
    assert_eq!(settings.metrics_listen(), None);
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .map(|value| value.to_str().expect("ascii header"))
}

#[test]
fn get_redirect_answers_with_a_location() {
    let get = response::redirect(&Method::GET, "/health?a=b&c");
    assert_eq!(get.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(header(get.headers(), "location"), Some("/health?a=b&c"));
    assert_eq!(
        header(get.headers(), "content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(
        get.body().as_ref(),
        b"<a href=\"/health?a=b&amp;c\">Temporary Redirect</a>.\n\n"
    );
    let quoted = response::redirect(&Method::GET, "/a!b'c(d)*e");
    assert_eq!(
        quoted.body().as_ref(),
        b"<a href=\"/a!b&#39;c(d)*e\">Temporary Redirect</a>.\n\n"
    );
}

#[test]
fn redirect_location_hex_escapes_non_ascii_bytes() {
    let utf8 = response::redirect(&Method::GET, "/health?q=\u{e9}");
    assert_eq!(
        utf8.headers().get("location"),
        Some(&HeaderValue::from_static("/health?q=%c3%a9"))
    );
    assert_eq!(
        utf8.body().as_ref(),
        "<a href=\"/health?q=\u{e9}\">Temporary Redirect</a>.\n\n".as_bytes()
    );
}

#[test]
fn head_and_post_redirects_carry_no_body() {
    let head = response::redirect(&Method::HEAD, "/health");
    assert_eq!(
        header(head.headers(), "content-type"),
        Some("text/html; charset=utf-8")
    );
    assert!(head.body().is_empty());
    let post = response::redirect(&Method::POST, "/webhook/iris");
    assert_eq!(post.status(), StatusCode::TEMPORARY_REDIRECT);
    assert_eq!(header(post.headers(), "location"), Some("/webhook/iris"));
    assert_eq!(header(post.headers(), "content-type"), None);
    assert!(post.body().is_empty());
}
