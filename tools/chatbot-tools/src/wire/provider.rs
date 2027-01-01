use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use chatbot_platform::errorchain::Chain;
use chatbot_platform::jsonstrict::{self, JsonObject};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use serde::Deserialize;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio_rustls::TlsAcceptor;

use super::fixture::{self, BODY_LIMIT, JSON};

const ADDRESS: &str = "127.0.0.1:443";
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(5);
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECTION_LIFETIME: Duration = Duration::from_mins(2);
const MAX_CONNECTIONS: usize = 64;
const TERMINAL: &str = concat!(
    r#"data: {"type":"response.completed","response":{"id":"resp-c1","model":"gpt-5.6-terra","status":"completed","usage":{"input_tokens":12,"output_tokens":5,"total_tokens":17},"output":[{"type":"message","role":"assistant","content":[{"type":"output_text","text":"{\"response_mode\":\"answer\",\"answer_body\":\"C1 고정 답변\",\"artifact\":null,\"sources\":[]}"}]}]}}"#,
    "\n\n"
);
const ROUTES: [(&str, &str); 4] = [
    ("GET", "/v1/models"),
    ("POST", "/v1/responses/input_tokens"),
    ("POST", "/v1/responses"),
    ("GET", "/hangang"),
];

pub async fn serve() -> Result<(), String> {
    let fail = |error: String| format!("serve provider fixture: {error}");
    let acceptor = acceptor().map_err(fail)?;
    let listener = TcpListener::bind(ADDRESS)
        .await
        .map_err(|error| fail(Chain(&error).to_string()))?;
    let permits = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    loop {
        let permit = Arc::clone(&permits)
            .acquire_owned()
            .await
            .map_err(|error| fail(Chain(&error).to_string()))?;
        let (stream, _) = listener
            .accept()
            .await
            .map_err(|error| fail(Chain(&error).to_string()))?;
        let acceptor = acceptor.clone();
        tokio::spawn(async move {
            let _ = tokio::time::timeout(CONNECTION_LIFETIME, connection(acceptor, stream)).await;
            drop(permit);
        });
    }
}

async fn connection(acceptor: TlsAcceptor, stream: tokio::net::TcpStream) {
    let Ok(tls) = acceptor.accept(stream).await else {
        return;
    };
    let served = http1::Builder::new()
        .timer(TokioTimer::new())
        .title_case_headers(true)
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .serve_connection(TokioIo::new(tls), service_fn(handle));
    if let Err(error) = served.await {
        eprintln!("{error}", error = Chain(&error));
    }
}

fn acceptor() -> Result<TlsAcceptor, String> {
    let certificates = CertificateDer::pem_file_iter(Path::new(super::files::CERT_FILE))
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|error| format!("load certificate: {error}", error = Chain(&error)))?;
    let key = PrivateKeyDer::from_pem_file(Path::new(super::files::KEY_FILE))
        .map_err(|error| format!("load key: {error}", error = Chain(&error)))?;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(|error| Chain(&error).to_string())?
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .map_err(|error| Chain(&error).to_string())?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

async fn handle(
    request: Request<Incoming>,
) -> Result<Response<Full<Bytes>>, std::convert::Infallible> {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path();
    let response = match (&parts.method, path) {
        (&Method::GET, "/v1/models") => fixture::fixed(
            &parts.method,
            path,
            JSON,
            r#"{"object":"list","data":[{"id":"gpt-5.6-terra"}]}"#,
        ),
        (&Method::POST, "/v1/responses/input_tokens") => fixture::fixed(
            &parts.method,
            path,
            JSON,
            r#"{"object":"response.input_tokens","input_tokens":12}"#,
        ),
        (&Method::POST, "/v1/responses") => generation(&parts.method, path, body).await,
        (&Method::GET, "/hangang") => fixture::fixed(
            &parts.method,
            path,
            JSON,
            r#"{"STATUS":"OK","DATAs":{"DATA":{"HANGANG":{"선유":{"TEMP":17.5,"LAST_UPDATE":"2026-01-01 13:00"}}}}}"#,
        ),
        _ => fixture::unrouted(fixture::allowed(&ROUTES, path)),
    };
    Ok(response.map(Full::new))
}

#[derive(Deserialize)]
struct Generation {
    #[serde(default)]
    input: Option<serde_json::Value>,
}

pub fn markers(body: &[u8]) -> Option<(bool, bool)> {
    let request: Option<JsonObject<Generation>> = jsonstrict::from_slice(body).ok()?;
    let input = request
        .and_then(|JsonObject(request)| request.input)
        .map_or_else(String::new, |input| input.to_string());
    Some((input.contains("C1-SEED-71"), input.contains("C1-FOLLOW-83")))
}

async fn generation(method: &Method, path: &str, body: Incoming) -> Response<Bytes> {
    let read =
        tokio::time::timeout(BODY_READ_TIMEOUT, Limited::new(body, BODY_LIMIT).collect()).await;
    let Some((seed, followup)) = read
        .ok()
        .and_then(Result::ok)
        .and_then(|collected| markers(&collected.to_bytes()))
    else {
        return fixture::error(StatusCode::BAD_REQUEST, "invalid provider input");
    };
    eprintln!("generation seed={seed} followup={followup}");
    fixture::fixed(method, path, "text/event-stream", TERMINAL)
}
