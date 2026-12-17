use std::collections::BTreeMap;
use std::time::Duration;

use chatbot_provider::config::{Admin, AdminRole, Secret};
use http::{HeaderMap, HeaderValue, StatusCode};

use super::super::{
    Authorizer, Denial, HEADER_ADMIN_TOKEN, HEADER_ADMIN_USER_ID, RateLimiter, Role,
};

fn headers(token: &str, user: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(
        HEADER_ADMIN_TOKEN,
        HeaderValue::from_str(token).expect("token header"),
    );
    headers.insert(
        HEADER_ADMIN_USER_ID,
        HeaderValue::from_str(user).expect("user header"),
    );
    headers
}

fn roles() -> Authorizer {
    let users = [
        ("viewer-1", Role::Admin),
        ("operator-1", Role::Admin),
        ("admin-1", Role::Admin),
        ("viewer-1", Role::Viewer),
        ("operator-1", Role::Operator),
    ];
    let limiter = RateLimiter::new(10, Duration::from_mins(1));
    Authorizer::new(
        "secret",
        users.map(|(id, role)| (id.to_owned(), role)),
        limiter,
    )
}

#[test]
fn role_overrides_decide_operator_routes() {
    let authorizer = roles();
    let viewer = authorizer.authorize(&headers("secret", "viewer-1"), Role::Operator);
    assert_eq!(viewer, Err(Denial::Forbidden));
    let operator = authorizer
        .authorize(&headers("secret", "operator-1"), Role::Operator)
        .expect("operator admitted");
    assert_eq!(operator.role, Role::Operator);
    let admin = authorizer
        .authorize(&headers("secret", "admin-1"), Role::Admin)
        .expect("admin admitted");
    assert_eq!(admin.role, Role::Admin);
}

#[test]
fn token_and_user_failures_are_unauthenticated() {
    let authorizer = roles();
    for (token, user) in [
        ("wrong", "admin-1"),
        ("secre", "admin-1"),
        ("secret", "ghost"),
        ("secret", ""),
    ] {
        assert_eq!(
            authorizer.authorize(&headers(token, user), Role::Viewer),
            Err(Denial::Unauthenticated),
            "{token}/{user}"
        );
    }
    let blank = Authorizer::new("  ", [("admin-1".to_owned(), Role::Admin)], None);
    assert_eq!(
        blank.authorize(&headers("", "admin-1"), Role::Viewer),
        Err(Denial::Unauthenticated)
    );
    assert_eq!(
        roles().authorize(&HeaderMap::new(), Role::Viewer),
        Err(Denial::Unauthenticated)
    );
}

#[test]
fn parse_role_accepts_known_names_only() {
    for (raw, role) in [
        ("viewer", Some(Role::Viewer)),
        ("operator", Some(Role::Operator)),
        (" ADMIN ", Some(Role::Admin)),
        ("unknown", None),
    ] {
        assert_eq!(Role::parse(raw), role, "{raw}");
    }
}

#[test]
fn authorize_user_denies_missing_users_as_forbidden() {
    let authorizer = roles();
    let viewer = authorizer
        .authorize_user(" viewer-1 ", Role::Viewer)
        .expect("viewer");
    assert_eq!(viewer.user_id, "viewer-1");
    assert_eq!(
        authorizer.authorize_user("viewer-1", Role::Operator),
        Err(Denial::Forbidden)
    );
    assert_eq!(
        authorizer.authorize_user("missing", Role::Viewer),
        Err(Denial::Forbidden)
    );
}

#[test]
fn viewer_user_id_picks_smallest_identifier() {
    let users = [
        ("user-b", Role::Admin),
        (" ", Role::Admin),
        ("user-a", Role::Viewer),
    ];
    let authorizer = Authorizer::new(
        "secret",
        users.map(|(id, role)| (id.to_owned(), role)),
        None,
    );
    assert_eq!(authorizer.viewer_user_id(), Some("user-a"));
    assert_eq!(Authorizer::new("secret", [], None).viewer_user_id(), None);
}

#[test]
fn config_admins_default_to_admin_and_roles_override() {
    let admin = Admin {
        enabled: true,
        token: Secret::default(),
        user_ids: vec!["admin-1".to_owned(), "admin-2".to_owned()],
        user_roles: BTreeMap::from([("admin-1".to_owned(), AdminRole::Viewer)]),
        room_ids: Vec::new(),
        rate_limit: 1,
        rate_window: Duration::from_mins(1),
        audit_max_entries: 10,
        audit_retention: Duration::from_hours(1),
    };
    let authorizer = Authorizer::from_config(&admin);
    assert_eq!(
        authorizer.authorize(&headers("", "admin-2"), Role::Viewer),
        Err(Denial::Unauthenticated)
    );
    let viewer = authorizer
        .authorize_user("admin-1", Role::Viewer)
        .expect("viewer");
    assert_eq!(viewer.role, Role::Viewer);
    let admitted = authorizer
        .authorize_user("admin-2", Role::Admin)
        .map(|principal| principal.role);
    assert_eq!(admitted, Ok(Role::Admin));
    assert_eq!(
        authorizer.authorize_user("admin-2", Role::Admin),
        Err(Denial::RateLimited)
    );
}

#[test]
fn denied_responses_carry_json_and_retry_after() {
    let authorizer = Authorizer::new(
        "secret",
        [],
        RateLimiter::new(1, Duration::from_millis(90_500)),
    );
    let limited = authorizer.denied(Denial::RateLimited);
    assert_eq!(limited.status(), StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.headers()["retry-after"], "91");
    assert_eq!(
        limited.body().as_ref(),
        br#"{"status":"error","error":"Too Many Requests"}"#
    );
    let unauthorized = authorizer.denied(Denial::Unauthenticated);
    assert_eq!(
        unauthorized.body().as_ref(),
        br#"{"status":"error","error":"Unauthorized"}"#
    );
    assert!(!unauthorized.headers().contains_key("retry-after"));
}
