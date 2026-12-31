use std::assert_matches;
use std::collections::VecDeque;
use std::error::Error;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::KeySize;
use aws_lc_rs::signature::{
    KeyPair as _, RSA_PKCS1_2048_8192_SHA256, RsaKeyPair, UnparsedPublicKey,
};
use base64ct::{Base64, Base64UrlUnpadded, Encoding};
use chatbot_observability::analytics::Outcome;
use chatbot_platform::errorchain::Chain;
use google_cloud_auth::credentials::{
    CacheableResource, Credentials as SdkCredentials, CredentialsProvider, EntityTag,
};
use google_cloud_auth::errors::CredentialsError as SdkCredentialsError;
use http::Extensions;
use http::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    ACCESS, OK_CHUNK, Setup, ask, events, token_reply, vertex, vertex_with_policy,
    vertex_with_tokens,
};
use crate::{CompleteFailure, Credentials, CredentialsError, ProviderError, TokenError, Tokens};
use chatbot_provider::ai::exchange::fixture::{Reply, Stub, deadline, policy};
use chatbot_provider::ai::{provider_status, provider_transport};

const SECRET_CANARY: &str = "vertex-secret-canary";

type SdkOutcome = Result<CacheableResource<HeaderMap>, SdkCredentialsError>;

#[derive(Debug)]
struct MockProvider {
    outcomes: Mutex<VecDeque<SdkOutcome>>,
}

impl MockProvider {
    fn from_results(outcomes: Vec<SdkOutcome>) -> Self {
        Self {
            outcomes: Mutex::new(outcomes.into()),
        }
    }
}

impl CredentialsProvider for MockProvider {
    fn headers(&self, _extensions: Extensions) -> impl Future<Output = SdkOutcome> + Send {
        std::future::ready(
            self.outcomes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .pop_front()
                .unwrap_or_else(|| Err(SdkCredentialsError::from_msg(false, SECRET_CANARY))),
        )
    }

    fn universe_domain(&self) -> impl Future<Output = Option<String>> + Send {
        std::future::ready(None)
    }
}

#[derive(Debug)]
struct HangingThenValid {
    calls: Mutex<usize>,
}

impl CredentialsProvider for HangingThenValid {
    async fn headers(
        &self,
        _extensions: Extensions,
    ) -> Result<CacheableResource<HeaderMap>, SdkCredentialsError> {
        let index = {
            let mut count = self.calls.lock().unwrap_or_else(PoisonError::into_inner);
            let current = *count;
            *count += 1;
            current
        };
        if index == 0 {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, HeaderValue::from_static("Bearer recovered"));
        Ok(CacheableResource::New {
            entity_tag: EntityTag::new(),
            data: headers,
        })
    }

    fn universe_domain(&self) -> impl Future<Output = Option<String>> + Send {
        std::future::ready(None)
    }
}

fn generate_pkcs8_pem() -> (RsaKeyPair, String) {
    let key = RsaKeyPair::generate(KeySize::Rsa2048).expect("rsa key");
    let pkcs8: Pkcs8V1Der<'_> = key.as_der().expect("pkcs8");
    let label = "PRIVATE KEY";
    let pem = format!(
        "-----BEGIN {label}-----\n{}\n-----END {label}-----\n",
        Base64::encode_string(pkcs8.as_ref())
    );
    (key, pem)
}

fn decoded_jwt_segment(segment: &str) -> Value {
    serde_json::from_slice(&Base64UrlUnpadded::decode_vec(segment).expect("base64url"))
        .expect("json")
}

async fn complete_twice(expires_in: u64) -> (Stub, Stub) {
    let token = Stub::start(vec![token_reply(expires_in)]).await;
    let stub = Stub::start(vec![events(&[OK_CHUNK])]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 1,
        hedge: None,
    };
    let (client, _) = vertex(&setup, "");
    for _ in 0..2 {
        client
            .complete(&ask("q"), deadline(), None)
            .await
            .expect("complete");
    }
    (token, stub)
}

#[tokio::test]
async fn tokens_are_cached_within_lifetime() {
    let (token, stub) = complete_twice(3599).await;
    assert_eq!(token.captured().len(), 1);
    let expected = format!("Bearer {ACCESS}");
    for request in stub.captured() {
        assert_eq!(request.header("authorization"), Some(expected.as_str()));
    }
}

#[tokio::test]
async fn concurrent_attempts_share_one_token_fetch() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![events(&[OK_CHUNK])]).await;
    let setup = Setup {
        base: &stub.url,
        token_url: &token.url,
        attempts: 1,
        hedge: None,
    };
    let (client, _) = vertex(&setup, "");
    let request = ask("q");
    let results = <[_; 3]>::from(tokio::join!(
        client.complete(&request, deadline(), None),
        client.complete(&request, deadline(), None),
        client.complete(&request, deadline(), None),
    ));
    for result in results {
        assert_eq!(result.expect("complete").text, "ok");
    }
    assert_eq!(token.captured().len(), 1);
    assert_eq!(stub.captured().len(), 3);
}

#[tokio::test]
async fn service_account_signs_self_issued_jwt_and_sets_quota_project() {
    let (key, pem) = generate_pkcs8_pem();
    let stub = Stub::start(vec![events(&[OK_CHUNK])]).await;
    let raw = json!({
        "type": "service_account",
        "client_email": "bot@test-project.iam.gserviceaccount.com",
        "private_key_id": "key-1",
        "private_key": pem,
        "project_id": "test-project",
        "quota_project_id": "quota-sa",
    });
    let credentials = Credentials::from_json(raw.to_string().as_bytes()).expect("service account");
    let tokens = Arc::new(Tokens::new(credentials));
    let (client, _) = vertex_with_tokens(&stub.url, "", policy(1, None), tokens);
    client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("complete");
    let calls = stub.captured();
    assert_eq!(calls[0].header("x-goog-user-project"), Some("quota-sa"));
    let auth = calls[0].header("authorization").expect("authorization");
    let jwt = auth.strip_prefix("Bearer ").expect("bearer token");
    let parts: Vec<&str> = jwt.split('.').collect();
    let [header, claims, sig] = parts[..] else {
        panic!("expected three JWT segments");
    };
    assert_eq!(decoded_jwt_segment(header)["kid"], "key-1");
    assert_eq!(
        decoded_jwt_segment(claims)["scope"],
        "https://www.googleapis.com/auth/cloud-platform"
    );
    let sig_bytes = Base64UrlUnpadded::decode_vec(sig).expect("signature base64url");
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, key.public_key().as_ref())
        .verify(format!("{header}.{claims}").as_bytes(), &sig_bytes)
        .expect("valid RS256 signature");
}

#[tokio::test]
async fn authorized_users_refresh_their_token_and_name_the_quota_project() {
    let token = Stub::start(vec![token_reply(3599)]).await;
    let stub = Stub::start(vec![events(&[OK_CHUNK])]).await;
    let raw = json!({
        "type": "authorized_user",
        "client_id": "id+1",
        "client_secret": "s&2",
        "refresh_token": "r=3",
        "token_uri": format!("{}/token", token.url),
        "quota_project_id": "quota-1",
    });
    let credentials = Credentials::from_json(raw.to_string().as_bytes()).expect("authorized user");
    let tokens = Arc::new(Tokens::new(credentials));
    let (client, _) = vertex_with_tokens(&stub.url, "", policy(1, None), tokens);
    client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("complete");
    assert_eq!(token.captured().len(), 1);
    let calls = stub.captured();
    let expected = format!("Bearer {ACCESS}");
    assert_eq!(calls[0].header("authorization"), Some(expected.as_str()));
    assert_eq!(calls[0].header("x-goog-user-project"), Some("quota-1"));
}

#[tokio::test]
async fn authorized_user_trims_or_drops_whitespace_quota_project() {
    let token = Stub::start(vec![token_reply(3599), token_reply(3599)]).await;
    let padded = json!({
        "type": "authorized_user",
        "client_id": "id+1",
        "client_secret": "s&2",
        "refresh_token": "r=3",
        "token_uri": format!("{}/token", token.url),
        "quota_project_id": "  quota-1  ",
    });
    let padded_creds = Credentials::from_json(padded.to_string().as_bytes()).expect("padded user");
    let padded_headers = Tokens::new(padded_creds)
        .headers()
        .await
        .expect("padded headers");
    assert_eq!(
        padded_headers
            .get("x-goog-user-project")
            .and_then(|v| v.to_str().ok()),
        Some("quota-1")
    );

    let blank = json!({
        "type": "authorized_user",
        "client_id": "id+1",
        "client_secret": "s&2",
        "refresh_token": "r=3",
        "token_uri": format!("{}/token", token.url),
        "quota_project_id": "   ",
    });
    let blank_creds = Credentials::from_json(blank.to_string().as_bytes()).expect("blank user");
    let blank_headers = Tokens::new(blank_creds)
        .headers()
        .await
        .expect("blank headers");
    assert!(blank_headers.get("x-goog-user-project").is_none());
}

#[test]
fn credentials_reject_invalid_json_missing_fields_and_unsupported_types() {
    let failure = |raw: &str| Credentials::from_json(raw.as_bytes()).err();
    assert_eq!(failure("nope"), Some(CredentialsError::Json));
    assert_eq!(
        failure(r#"{"type":"external_account"}"#),
        Some(CredentialsError::Type)
    );
    assert_eq!(
        failure(r#"{"type":"service_account"}"#),
        Some(CredentialsError::Email)
    );
    assert_eq!(
        failure(
            r#"{"type":"service_account","client_email":"a@b.example","private_key":"-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n"}"#
        ),
        Some(CredentialsError::PrivateKey)
    );
    assert_eq!(
        failure(r#"{"type":"authorized_user","client_id":"a","client_secret":"b"}"#),
        Some(CredentialsError::RefreshToken)
    );
    assert_eq!(
        failure(
            r#"{"type":"authorized_user","client_id":"a","client_secret":"b","refresh_token":"c","quota_project_id":"bad\nvalue"}"#
        ),
        Some(CredentialsError::QuotaProject)
    );
}

#[test]
fn credentials_are_read_only_from_a_bounded_protected_file() {
    let dir = tempfile::tempdir().expect("directory");
    let path = dir.path().join("adc.json");
    let user =
        r#"{"type":"authorized_user","client_id":"a","client_secret":"b","refresh_token":"c"}"#;
    let padded = |size: usize| format!("{user}{}", " ".repeat(size - user.len()));
    let read = |text: &str| {
        std::fs::write(&path, text).expect("write");
        Credentials::read(&path).err()
    };
    let chmod = |mode| {
        std::fs::set_permissions(&path, Permissions::from_mode(mode)).expect("chmod");
    };
    read(user);
    for mode in [0o644, 0o660, 0o604] {
        chmod(mode);
        assert_eq!(read(user), Some(CredentialsError::Access), "{mode:o}");
    }
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&path, &link).expect("symlink");
    chmod(0o600);
    assert_eq!(
        Credentials::read(&link).err(),
        Some(CredentialsError::Access)
    );
    assert_eq!(read(user), None);
    chmod(0o640);
    assert_eq!(read(user), None);
    assert_eq!(read(&padded(64 * 1024)), None);
    assert_eq!(read(&padded(64 * 1024 + 1)), Some(CredentialsError::File));
    assert_eq!(
        Credentials::read(dir.path()).err(),
        Some(CredentialsError::File)
    );
    assert_eq!(
        Credentials::read(&dir.path().join("missing")).err(),
        Some(CredentialsError::Read)
    );
}

#[tokio::test]
async fn a_hanging_token_fetch_times_out_and_leaves_subsequent_calls_usable() {
    let stub = Stub::start(vec![events(&[OK_CHUNK])]).await;
    let provider = HangingThenValid {
        calls: Mutex::new(0),
    };
    let tokens = Tokens::from_sdk(SdkCredentials::from(provider))
        .with_fetch_timeout(Duration::from_millis(80));
    let (client, recorded) = vertex_with_tokens(&stub.url, "", policy(2, None), Arc::new(tokens));
    let started = Instant::now();
    client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("complete after timeout retry");
    assert!(started.elapsed() < policy(2, None).header_timeout);
    assert_eq!(stub.captured().len(), 1);
    assert_eq!(recorded.outcomes(), [Outcome::Failed, Outcome::Succeeded]);
}

#[tokio::test]
async fn transient_and_permanent_sdk_errors_follow_retry_and_redaction_contracts() {
    let mut valid_headers = HeaderMap::new();
    valid_headers.insert(
        AUTHORIZATION,
        HeaderValue::from_static("Bearer ok-after-retry"),
    );
    let transient_provider = MockProvider::from_results(vec![
        Err(SdkCredentialsError::from_msg(true, SECRET_CANARY)),
        Ok(CacheableResource::New {
            entity_tag: EntityTag::new(),
            data: valid_headers,
        }),
    ]);
    let stub = Stub::start(vec![events(&[OK_CHUNK])]).await;
    let tokens = Arc::new(Tokens::from_sdk(SdkCredentials::from(transient_provider)));
    let (client, recorded) = vertex_with_tokens(&stub.url, "", policy(2, None), tokens);
    let result = client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect("transient error retried");
    assert_eq!(result.text, "ok");
    assert_eq!(recorded.outcomes(), [Outcome::Failed, Outcome::Succeeded]);

    let permanent_provider = MockProvider::from_results(vec![Err(SdkCredentialsError::from_msg(
        false,
        SECRET_CANARY,
    ))]);
    let permanent_tokens = Arc::new(Tokens::from_sdk(SdkCredentials::from(permanent_provider)));
    let (perm_client, perm_recorded) =
        vertex_with_tokens(&stub.url, "", policy(3, None), permanent_tokens);
    let error = perm_client
        .complete(&ask("q"), deadline(), None)
        .await
        .expect_err("permanent failure");
    let err_ref: &(dyn Error + 'static) = &error;
    assert!(provider_status(err_ref).is_none());
    assert!(provider_transport(err_ref).is_none());
    assert!(!Chain(&error).to_string().contains(SECRET_CANARY));
    assert_eq!(perm_recorded.outcomes(), [Outcome::Failed]);
}

#[tokio::test]
async fn missing_or_empty_authorization_header_fails_with_token_missing() {
    let empty_headers = HeaderMap::new();
    let mut blank_bearer = HeaderMap::new();
    blank_bearer.insert(AUTHORIZATION, HeaderValue::from_static("Bearer "));
    for outcome in [
        Ok(CacheableResource::New {
            entity_tag: EntityTag::new(),
            data: empty_headers,
        }),
        Ok(CacheableResource::New {
            entity_tag: EntityTag::new(),
            data: blank_bearer,
        }),
        Ok(CacheableResource::NotModified),
    ] {
        let tokens = Tokens::from_sdk(SdkCredentials::from(MockProvider::from_results(vec![
            outcome,
        ])));
        assert_matches!(tokens.headers().await, Err(TokenError::Missing));
    }
}

#[tokio::test]
async fn unusable_token_responses_fail_without_echoing_the_body() {
    let oversized = format!(r#"{{"access_token":"{}"}}"#, "a".repeat(70_000));
    for reply in [
        Reply::json(200, "not json"),
        Reply::json(200, r#"{"access_token":"","expires_in":3599}"#),
        Reply::json(200, &oversized),
        Reply::json(
            401,
            r#"{"error":"invalid_grant","error_description":"private detail"}"#,
        ),
    ] {
        let token = Stub::start(vec![reply]).await;
        let stub = Stub::start(vec![events(&[OK_CHUNK])]).await;
        let setup = Setup {
            base: &stub.url,
            token_url: &token.url,
            attempts: 1,
            hedge: None,
        };
        let (client, _) = vertex_with_policy(&setup, "", policy(1, None));
        let error = client
            .complete(&ask("q"), deadline(), None)
            .await
            .expect_err("token failure");
        assert_matches!(
            error.failure,
            CompleteFailure::Stream(ProviderError::Token(_))
        );
        let rendered = Chain(&error).to_string();
        assert!(!rendered.contains("private detail"), "{rendered}");
        assert!(!rendered.contains("aaaa"), "{rendered}");
        assert_eq!(stub.captured().len(), 0);
    }
}
