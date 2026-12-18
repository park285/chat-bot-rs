use super::Ownership;

fn ownership(expected_token: &str, allow_external: bool) -> Ownership {
    Ownership {
        expected_token: expected_token.to_owned(),
        allow_external,
    }
}

const MISSING: Result<Option<String>, String> = Ok(None);

#[test]
fn unproven_ownership_is_rejected() {
    let problem = ownership("", false)
        .validate(MISSING)
        .expect_err("rejected");
    assert!(problem.contains("unproven Valkey ownership"), "{problem}");
}

#[test]
fn an_explicitly_disposable_external_server_is_allowed() {
    assert_eq!(ownership("", true).validate(MISSING), Ok(()));
}

#[test]
fn the_matching_sentinel_proves_ownership() {
    let sentinel = Ok(Some("owner-token".to_owned()));
    assert_eq!(ownership("owner-token", false).validate(sentinel), Ok(()));
}

#[test]
fn a_missing_or_unreadable_sentinel_is_rejected() {
    for sentinel in [MISSING, Err("connection reset".to_owned())] {
        let problem = ownership("owner-token", false)
            .validate(sentinel)
            .expect_err("rejected");
        assert!(problem.contains("read ownership sentinel"), "{problem}");
    }
}

#[test]
fn another_runs_sentinel_is_rejected() {
    let problem = ownership("owner-token", true)
        .validate(Ok(Some("other-token".to_owned())))
        .expect_err("rejected");
    assert!(problem.contains("sentinel mismatch"), "{problem}");
}
