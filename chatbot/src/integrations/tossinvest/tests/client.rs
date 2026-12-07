use std::time::Duration;

use super::responder::{CLIENT_ID, CLIENT_KEY, Reply, Responder};
use crate::integrations::tossinvest::{
    Client, ClientError, ClientOptions, Error, ErrorKind, TokenError,
};

fn options(base_url: &str, timeout: Duration) -> ClientOptions {
    ClientOptions {
        base_url: Some(base_url.to_owned()),
        timeout: Some(timeout),
    }
}

fn rejection(id: &str, key: &str, options: &ClientOptions) -> Option<ClientError> {
    Client::new(id, key, options).err()
}

#[test]
fn construction_requires_both_credentials() {
    let valid = options("http://127.0.0.1:1", Duration::from_secs(1));
    assert!(matches!(
        rejection(" ", CLIENT_KEY, &valid),
        Some(ClientError::MissingCredentials)
    ));
    assert!(matches!(
        rejection(CLIENT_ID, "", &valid),
        Some(ClientError::MissingCredentials)
    ));
}

#[test]
fn construction_rejects_non_http_base_urls_and_zero_timeout() {
    for base in ["ftp://127.0.0.1", "not a url", "http://"] {
        let invalid = options(base, Duration::from_secs(1));
        assert!(
            matches!(
                rejection(CLIENT_ID, CLIENT_KEY, &invalid),
                Some(ClientError::InvalidBaseUrl)
            ),
            "{base}"
        );
    }
    let zero = options("http://127.0.0.1:1", Duration::ZERO);
    assert!(matches!(
        rejection(CLIENT_ID, CLIENT_KEY, &zero),
        Some(ClientError::Timeout)
    ));
}

#[tokio::test]
async fn oauth_failure_never_reveals_credentials() {
    let rejection = Reply::json(
        401,
        r#"{"error":"invalid_client","error_description":"rejected"}"#,
    );
    let responder = Responder::start(vec![rejection], Vec::new()).await;
    let client = responder.client();
    let error = client
        .stocks(&["005930"])
        .await
        .expect_err("token request is rejected");
    let api = error.api_error().expect("oauth rejection is an api error");
    assert_eq!(
        (api.operation, api.kind, api.code.as_deref()),
        (
            "oauth2_token",
            ErrorKind::Unauthorized,
            Some("invalid_client")
        )
    );
    for rendered in [
        error.to_string(),
        format!("{error:?}"),
        format!("{client:?}"),
    ] {
        assert!(
            !rendered.contains(CLIENT_KEY) && !rendered.contains(CLIENT_ID),
            "{rendered}"
        );
    }
}

#[tokio::test]
async fn long_cooldown_fails_fast_without_another_request() {
    let limited =
        Reply::json(429, r#"{"error":{"code":"too_many"}}"#).with_header("Retry-After", "120");
    let responder = Responder::start(Vec::new(), vec![limited]).await;
    let client = responder.client();
    let first = client
        .stocks(&["005930"])
        .await
        .expect_err("provider rate limits the call");
    let api = first.api_error().expect("rate limit is an api error");
    assert_eq!(
        (api.kind, api.retry_after),
        (ErrorKind::RateLimited, Duration::from_secs(120))
    );
    let second = client
        .stocks(&["005930"])
        .await
        .expect_err("cooldown exceeds the wait budget");
    assert_eq!(
        second
            .throttled()
            .map(|throttled| throttled.wait > Duration::from_secs(60)),
        Some(true)
    );
    let api_calls = responder
        .requests()
        .iter()
        .filter(|request| !request.is_token())
        .count();
    assert_eq!(api_calls, 1);
}

#[tokio::test]
async fn invalid_header_access_token_is_rejected_and_not_cached() {
    let invalid = Reply::json(
        200,
        r#"{"access_token":"bad\ntoken","token_type":"Bearer","expires_in":3600}"#,
    );
    let valid = Reply::json(
        200,
        r#"{"access_token":"good-token","token_type":"Bearer","expires_in":3600}"#,
    );
    let responder = Responder::start(
        vec![invalid, valid],
        vec![Reply::json(200, r#"{"result":[]}"#)],
    )
    .await;
    let client = responder.client();
    let error = client
        .stocks(&["005930"])
        .await
        .expect_err("control char token is rejected");
    assert!(
        matches!(
            error,
            Error::Token {
                source: TokenError::Invalid(_),
                ..
            }
        ),
        "{error:?}"
    );
    let recovered = client
        .stocks(&["005930"])
        .await
        .expect("fresh valid token succeeds because invalid token was not cached");
    assert_eq!(recovered.len(), 0);
}
