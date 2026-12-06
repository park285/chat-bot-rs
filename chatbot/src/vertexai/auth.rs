use std::fmt;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use google_cloud_auth::credentials::service_account::{
    AccessSpecifier, Builder as ServiceAccountBuilder,
};
use google_cloud_auth::credentials::user_account::Builder as UserAccountBuilder;
use google_cloud_auth::credentials::{CacheableResource, Credentials as SdkCredentials};
use http::Extensions;
use http::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde_json::Value;
use tokio::time::timeout;

use crate::ai::TransportError;

const SCOPE: &str = "https://www.googleapis.com/auth/cloud-platform";
const TOKEN_OPERATION: &str = "vertex ai token";
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);
const BEGIN_PKCS8: &str = "-----BEGIN PRIVATE KEY-----";
const END_PKCS8: &str = "-----END PRIVATE KEY-----";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CredentialsError {
    Read,
    Json,
    Type,
    Email,
    PrivateKey,
    ClientId,
    ClientSecret,
    RefreshToken,
    QuotaProject,
    Invalid,
}

impl fmt::Display for CredentialsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Read => "read vertex ai credentials",
            Self::Json => "parse vertex ai credentials",
            Self::Type => "vertex ai credentials must be a service account or an authorized user",
            Self::Email => "vertex ai service account client_email is missing",
            Self::PrivateKey => "vertex ai service account private_key is invalid",
            Self::ClientId => "vertex ai authorized_user client_id is missing",
            Self::ClientSecret => "vertex ai authorized_user client_secret is missing",
            Self::RefreshToken => "vertex ai authorized_user refresh_token is missing",
            Self::QuotaProject => "vertex ai quota project is not a valid header value",
            Self::Invalid => "vertex ai credentials are invalid",
        })
    }
}

impl std::error::Error for CredentialsError {}

#[derive(Clone)]
pub struct Credentials {
    inner: SdkCredentials,
}

impl Credentials {
    pub fn read(path: &Path) -> Result<Self, CredentialsError> {
        let raw = fs::read(path).map_err(|_| CredentialsError::Read)?;
        Self::from_json(&raw)
    }

    pub fn from_json(raw: &[u8]) -> Result<Self, CredentialsError> {
        let value: Value = serde_json::from_slice(raw).map_err(|_| CredentialsError::Json)?;
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or(CredentialsError::Type)?;
        match kind {
            "service_account" => build_service_account(value),
            "authorized_user" => build_authorized_user(value),
            _ => Err(CredentialsError::Type),
        }
    }

    fn into_sdk(self) -> SdkCredentials {
        self.inner
    }
}

fn build_service_account(value: Value) -> Result<Credentials, CredentialsError> {
    required_field(&value, "client_email", CredentialsError::Email)?;
    let pem = value
        .get("private_key")
        .and_then(Value::as_str)
        .ok_or(CredentialsError::PrivateKey)?;
    if !has_pkcs8_pem(pem) {
        return Err(CredentialsError::PrivateKey);
    }
    let quota_project = optional_quota_project(&value)?;
    let mut builder = ServiceAccountBuilder::new(value)
        .with_access_specifier(AccessSpecifier::from_scopes([SCOPE]));
    if let Some(project) = quota_project {
        builder = builder.with_quota_project_id(project);
    }
    let inner = builder.build().map_err(|_| CredentialsError::Invalid)?;
    Ok(Credentials { inner })
}

fn build_authorized_user(mut value: Value) -> Result<Credentials, CredentialsError> {
    required_field(&value, "client_id", CredentialsError::ClientId)?;
    required_field(&value, "client_secret", CredentialsError::ClientSecret)?;
    required_field(&value, "refresh_token", CredentialsError::RefreshToken)?;
    let quota_project = optional_quota_project(&value)?;
    if quota_project.is_none()
        && let Some(object) = value.as_object_mut()
    {
        object.remove("quota_project_id");
    }
    let mut builder = UserAccountBuilder::new(value);
    if let Some(project) = quota_project {
        builder = builder.with_quota_project_id(project);
    }
    let inner = builder.build().map_err(|_| CredentialsError::Invalid)?;
    Ok(Credentials { inner })
}

fn required_field(
    value: &Value,
    key: &str,
    missing: CredentialsError,
) -> Result<(), CredentialsError> {
    let present = value
        .get(key)
        .and_then(Value::as_str)
        .is_some_and(|text| !text.trim().is_empty());
    if present { Ok(()) } else { Err(missing) }
}

fn has_pkcs8_pem(pem: &str) -> bool {
    let Some((_, after_begin)) = pem.split_once(BEGIN_PKCS8) else {
        return false;
    };
    let Some((body, _)) = after_begin.split_once(END_PKCS8) else {
        return false;
    };
    body.chars().any(|ch| !ch.is_whitespace())
}

fn optional_quota_project(value: &Value) -> Result<Option<String>, CredentialsError> {
    let Some(raw) = value.get("quota_project_id").and_then(Value::as_str) else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    HeaderValue::from_str(trimmed).map_err(|_| CredentialsError::QuotaProject)?;
    Ok(Some(trimmed.to_owned()))
}

#[derive(Debug)]
pub enum TokenError {
    Transient(TransportError),
    NonTransient,
    Missing,
}

impl fmt::Display for TokenError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transient(_) | Self::NonTransient => {
                formatter.write_str("request vertex ai access token")
            }
            Self::Missing => formatter.write_str("vertex ai access token is missing"),
        }
    }
}

impl std::error::Error for TokenError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Transient(error) => Some(error),
            Self::NonTransient | Self::Missing => None,
        }
    }
}

pub struct Tokens {
    credentials: SdkCredentials,
    fetch_timeout: Duration,
}

impl Tokens {
    pub fn new(credentials: Credentials) -> Self {
        Self {
            credentials: credentials.into_sdk(),
            fetch_timeout: FETCH_TIMEOUT,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub const fn from_sdk(credentials: SdkCredentials) -> Self {
        Self {
            credentials,
            fetch_timeout: FETCH_TIMEOUT,
        }
    }

    #[cfg(test)]
    #[must_use]
    pub const fn with_fetch_timeout(mut self, fetch_timeout: Duration) -> Self {
        self.fetch_timeout = fetch_timeout;
        self
    }

    pub async fn headers(&self) -> Result<HeaderMap, TokenError> {
        let started = Instant::now();
        let outcome = timeout(
            self.fetch_timeout,
            self.credentials.headers(Extensions::new()),
        )
        .await;
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        match outcome {
            Err(_) => {
                tracing::warn!(elapsed_ms, transient = true, "vertex_token_fetch_timed_out");
                Err(TokenError::Transient(TransportError::new(
                    TOKEN_OPERATION,
                    true,
                )))
            }
            Ok(Err(error)) => {
                let transient = error.is_transient();
                tracing::warn!(elapsed_ms, transient, "vertex_token_fetch_failed");
                if transient {
                    Err(TokenError::Transient(TransportError::new(
                        TOKEN_OPERATION,
                        false,
                    )))
                } else {
                    Err(TokenError::NonTransient)
                }
            }
            Ok(Ok(CacheableResource::New { data, .. })) => finalize_headers(data),
            Ok(Ok(CacheableResource::NotModified)) => Err(TokenError::Missing),
        }
    }
}

fn finalize_headers(mut headers: HeaderMap) -> Result<HeaderMap, TokenError> {
    if !has_non_empty_authorization(&headers) {
        return Err(TokenError::Missing);
    }
    if let http::header::Entry::Occupied(mut entry) = headers.entry(AUTHORIZATION) {
        entry.iter_mut().for_each(|value| value.set_sensitive(true));
    }
    Ok(headers)
}

fn has_non_empty_authorization(headers: &HeaderMap) -> bool {
    headers
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|raw| {
            let trimmed = raw.trim();
            let credential = trimmed.strip_prefix("Bearer").unwrap_or(trimmed).trim();
            !credential.is_empty()
        })
}
