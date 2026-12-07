use std::net::IpAddr;
use std::time::Duration;

use http::{HeaderValue, Method, Request, StatusCode, Uri};
use iris_h3::{Client, ClientOptions, QuicSettings};
use serde::{Deserialize, Serialize};
use tokio::time::Instant;

use super::cli::Invocation;
use super::flags::FlagSet;
use super::report;
use crate::admin::{Authorizer, HEADER_ADMIN_TOKEN, HEADER_ADMIN_USER_ID};
use crate::config::{Config, Secret};
use crate::platform::errorchain::Chain;
use crate::platform::hostport;
use crate::platform::jsonstrict::{self, JsonObject};

pub(super) const COMMAND: &str = "probe-ready-runtime";
const PATH: &str = "/ready/runtime";
const READY: &str = "ready";
pub(super) const BODY_LIMIT: usize = 64 << 10;
const TIMEOUT_MARGIN: Duration = Duration::from_secs(2);
const CA_CERT_FILE_ENV: &str = "HEALTHCHECK_CA_CERT_FILE";
const SERVER_NAME_ENV: &str = "HEALTHCHECK_SERVER_NAME";
const LOOPBACK: &str = "127.0.0.1";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
pub(super) struct Dependencies {
    #[serde(default)]
    pub valkey: bool,
    #[serde(default, rename = "stateDB")]
    pub state_db: bool,
    #[serde(default)]
    pub iris: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WorkerProfile {
    #[serde(default)]
    pub contract_version: i64,
    #[serde(default)]
    pub profile_id: String,
    #[serde(default)]
    pub profile_hash: String,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeBody {
    #[serde(default)]
    stack_worker_profile: Option<WorkerProfile>,
}

#[derive(Default, Deserialize)]
struct Body {
    #[serde(default)]
    status: String,
    #[serde(default)]
    error: String,
    #[serde(default)]
    dependencies: Option<Dependencies>,
    #[serde(default)]
    runtime: Option<RuntimeBody>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Report {
    pub http_status: u16,
    pub status: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<Dependencies>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack_worker_profile: Option<WorkerProfile>,
}

impl Report {
    pub(super) fn decode(status: StatusCode, body: &[u8]) -> Result<Self, String> {
        let decoded = jsonstrict::from_slice::<Option<JsonObject<Body>>>(body)
            .map_err(|error| {
                format!(
                    "decode {PATH} status {}: {error}",
                    status.as_u16(),
                    error = Chain(&error)
                )
            })?
            .map_or_default(|JsonObject(body)| body);
        Ok(Self {
            http_status: status.as_u16(),
            status: decoded.status,
            error: decoded.error,
            dependencies: decoded.dependencies,
            stack_worker_profile: decoded
                .runtime
                .and_then(|runtime| runtime.stack_worker_profile),
        })
    }

    pub(super) fn ready(&self) -> bool {
        self.http_status == StatusCode::OK.as_u16() && self.status == READY
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct AdminHeaders {
    pub token: Secret,
    pub user: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub host: String,
    pub port: u16,
    pub admin: Option<AdminHeaders>,
    pub timeout: Duration,
}

impl Target {
    pub(super) fn from_config(config: &Config) -> Result<Self, String> {
        let invalid = |error: &dyn std::fmt::Debug| format!("CHATBOTRS_H3_ADDR: {error:?}");
        let (host, port) = hostport::split(&config.h3.addr).map_err(|error| invalid(&error))?;
        let port = port.parse::<u16>().map_err(|error| invalid(&error))?;
        let unspecified = host.parse::<IpAddr>().is_ok_and(|ip| ip.is_unspecified());
        let host = if host.is_empty() || unspecified {
            LOOPBACK
        } else {
            host
        };
        Ok(Self {
            host: host.to_owned(),
            port,
            admin: admin_identity(config)?,
            timeout: config.ready.timeout + TIMEOUT_MARGIN,
        })
    }

    fn uri(&self) -> Result<Uri, String> {
        format!("https://{}{PATH}", hostport::join(&self.host, self.port))
            .parse::<Uri>()
            .map_err(|error| format!("build request: {error}", error = Chain(&error)))
    }
}

fn admin_identity(config: &Config) -> Result<Option<AdminHeaders>, String> {
    let token = config.admin.token.expose().trim();
    if !config.admin.enabled || token.is_empty() {
        return Ok(None);
    }
    let authorizer = Authorizer::from_config(&config.admin);
    let user = authorizer
        .viewer_user_id()
        .ok_or_else(|| format!("no configured admin user may read {PATH}"))?;
    Ok(Some(AdminHeaders {
        token: Secret::new(token.to_owned()),
        user: user.to_owned(),
    }))
}

pub(super) struct Trust {
    pub ca_file: String,
    pub server_name: String,
}

pub(super) async fn fetch(target: &Target, trust: &Trust) -> Result<Report, String> {
    let client = client(target, trust).map_err(|error| format!("create HTTP/3 client: {error}"))?;
    let deadline = Instant::now() + target.timeout;
    let outcome = tokio::time::timeout_at(deadline, exchange(&client, target)).await;
    client.close().await;
    let (status, body) = outcome.map_err(|_| format!("GET {PATH}: deadline exceeded"))??;
    Report::decode(status, &body)
}

fn client(target: &Target, trust: &Trust) -> Result<Client, String> {
    if trust.ca_file.is_empty() {
        return Err(format!("{CA_CERT_FILE_ENV} is required"));
    }
    let roots = iris_h3::load_trust_anchors(std::path::Path::new(&trust.ca_file))
        .map_err(|error| Chain(&error).to_string())?;
    let config = iris_h3::client_config(&roots, QuicSettings::STACK)
        .map_err(|error| Chain(&error).to_string())?;
    Ok(Client::new(
        config,
        ClientOptions {
            host: target.host.clone(),
            port: target.port,
            server_name: (!trust.server_name.is_empty()).then(|| trust.server_name.clone()),
            guard: None,
            handshake_timeout: Some(target.timeout),
        },
    ))
}

async fn exchange(client: &Client, target: &Target) -> Result<(StatusCode, Vec<u8>), String> {
    let mut request = Request::new(());
    *request.method_mut() = Method::GET;
    *request.uri_mut() = target.uri()?;
    if let Some(AdminHeaders { token, user }) = &target.admin {
        let header = |value: &str, sensitive: bool| -> Result<HeaderValue, String> {
            let mut header = HeaderValue::from_str(value)
                .map_err(|error| format!("build request: {error}", error = Chain(&error)))?;
            if sensitive {
                header.set_sensitive(true);
            }
            Ok(header)
        };
        request
            .headers_mut()
            .insert(HEADER_ADMIN_TOKEN, header(token.expose(), true)?);
        request
            .headers_mut()
            .insert(HEADER_ADMIN_USER_ID, header(user, false)?);
    }
    let failed = |error: &dyn std::fmt::Display| format!("GET {PATH}: {error}");
    let mut response = client
        .send(request.map(|()| http_body_util::Empty::<tokio_util::bytes::Bytes>::new()))
        .await
        .map_err(|error| failed(&Chain(&error)))?;
    let mut body = BoundedBody::default();
    while let Some(chunk) = response
        .body
        .next()
        .await
        .map_err(|error| failed(&Chain(&error)))?
    {
        body.push(&chunk).map_err(|error| failed(&error))?;
    }
    Ok((response.head.status, body.0))
}

#[derive(Default)]
pub(super) struct BoundedBody(pub Vec<u8>);

impl BoundedBody {
    pub(super) fn push(&mut self, chunk: &[u8]) -> Result<(), String> {
        if self.0.len() + chunk.len() > BODY_LIMIT {
            return Err(format!("response body exceeds {BODY_LIMIT} bytes"));
        }
        self.0.extend_from_slice(chunk);
        Ok(())
    }
}

pub(super) async fn run(args: &[String], invocation: &mut Invocation<'_>) -> u8 {
    let set = FlagSet {
        name: COMMAND,
        specs: &[],
    };
    match set.parse(args) {
        Ok(parsed) if parsed.rest.is_empty() => {}
        Ok(_) => {
            let _ = invocation.stderr.write_all(set.usage().as_bytes());
            return 2;
        }
        Err(rejection) => {
            let _ = invocation
                .stderr
                .write_all(set.report(&rejection).as_bytes());
            return 2;
        }
    }
    let loaded = match invocation.environment.load() {
        Ok(loaded) => loaded,
        Err(error) => {
            report::stage(invocation.stderr, "load config", &error);
            return 1;
        }
    };
    let target = match Target::from_config(&loaded.config) {
        Ok(target) => target,
        Err(error) => {
            report::stage_text(invocation.stderr, "resolve ready runtime target", &error);
            return 1;
        }
    };
    let trust = Trust {
        ca_file: loaded
            .env
            .get(CA_CERT_FILE_ENV)
            .unwrap_or_default()
            .to_owned(),
        server_name: loaded
            .env
            .get(SERVER_NAME_ENV)
            .unwrap_or_default()
            .to_owned(),
    };
    emit(fetch(&target, &trust).await, invocation)
}

fn emit(outcome: Result<Report, String>, invocation: &mut Invocation<'_>) -> u8 {
    let report = match outcome {
        Ok(report) => report,
        Err(error) => {
            report::stage_text(invocation.stderr, "probe ready runtime", &error);
            return 1;
        }
    };
    let mut line = serde_json::to_vec(&report).unwrap_or_default();
    line.push(b'\n');
    if let Err(error) = invocation.stdout.write_all(&line) {
        report::stage(invocation.stderr, "write ready runtime report", &error);
        return 1;
    }
    u8::from(!report.ready())
}
