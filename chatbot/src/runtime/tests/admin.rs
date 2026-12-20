use std::collections::BTreeMap;
use std::time::Duration;

use chatbot_admin::{Denial, HEADER_ADMIN_TOKEN, HEADER_ADMIN_USER_ID, Role};
use chatbot_provider::config::{Admin, AdminRole, Secret};
use http::{HeaderMap, HeaderValue};

use super::super::admin::authorizer;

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
    let authorizer = authorizer(&admin);
    let mut headers = HeaderMap::new();
    headers.insert(HEADER_ADMIN_TOKEN, HeaderValue::from_static(""));
    headers.insert(HEADER_ADMIN_USER_ID, HeaderValue::from_static("admin-2"));
    assert_eq!(
        authorizer.authorize(&headers, Role::Viewer),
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
