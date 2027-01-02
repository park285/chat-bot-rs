use std::io::{self, Write};
use std::net::SocketAddr;
use std::num::NonZeroUsize;
use std::time::Duration;

use bytes::Bytes;
use chatbot_platform::errorchain::Chain;
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Limited};
use iris_h3::{RequestBody, Server, ServerOptions};

use super::fixture::{self, BODY_LIMIT, JSON};
use super::record;

const ADDRESS: &str = "127.0.0.1:3001";
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CONNECTIONS: NonZeroUsize = NonZeroUsize::new(64).unwrap();
const ROUTES: [(&str, &str); 6] = [
    ("GET", "/reply-status/c1-receipt"),
    ("GET", "/auth/epoch"),
    ("GET", "/ready"),
    ("POST", "/reply"),
    ("POST", "/query/recent-messages"),
    ("POST", "/query/member-stats"),
];

pub async fn serve() -> Result<(), String> {
    let address: SocketAddr = ADDRESS
        .parse()
        .map_err(|error| format!("serve Iris fixture: {error}", error = Chain(&error)))?;
    let mut options = ServerOptions::new(
        address,
        super::files::CERT_FILE,
        super::files::KEY_FILE,
        MAX_CONNECTIONS,
    );
    options.body_read_timeout = Some(BODY_READ_TIMEOUT);
    let server = Server::bind(&options)
        .map_err(|error| format!("serve Iris fixture: {error}", error = Chain(&error)))?;
    server
        .serve(
            |request| async move { handle(request).await.map(http_body_util::Full::new) },
            std::future::pending(),
        )
        .await;
    Err("serve Iris fixture: server stopped".to_owned())
}

async fn handle(request: Request<RequestBody>) -> Response<Bytes> {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path();
    match (&parts.method, path) {
        (&Method::GET, "/auth/epoch") => fixture::fixed(
            &parts.method,
            path,
            JSON,
            r#"{"epoch":"0123456789abcdef0123456789abcdef"}"#,
        ),
        (&Method::GET, "/ready") => {
            fixture::fixed(&parts.method, path, JSON, r#"{"status":"ready"}"#)
        }
        (&Method::POST, "/reply") => reply(body).await,
        (&Method::GET, "/reply-status/c1-receipt") => fixture::fixed(
            &parts.method,
            path,
            JSON,
            r#"{"requestId":"c1-receipt","state":"handoff_completed"}"#,
        ),
        (&Method::POST, "/query/recent-messages") => {
            fixture::fixed(&parts.method, path, JSON, r#"{"chatId":81,"messages":[]}"#)
        }
        (&Method::POST, "/query/member-stats") => fixture::fixed(
            &parts.method,
            path,
            JSON,
            r#"{"chatId":81,"totalMessages":0,"activeMembers":0,"topMembers":[]}"#,
        ),
        _ => fixture::unrouted(fixture::allowed(&ROUTES, path)),
    }
}

async fn reply(body: RequestBody) -> Response<Bytes> {
    match std::fs::exists("/work/iris-reject-replies") {
        Ok(false) => {}
        Ok(true) => {
            return fixture::error(
                StatusCode::SERVICE_UNAVAILABLE,
                "Iris fixture admission unavailable",
            );
        }
        Err(_) => {
            return fixture::error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Iris fixture admission marker unreadable",
            );
        }
    }
    let Ok(collected) = Limited::new(body, BODY_LIMIT).collect().await else {
        return fixture::error(StatusCode::BAD_REQUEST, "invalid Iris reply");
    };
    let Some(reply) = record::decode(&collected.to_bytes()) else {
        return fixture::error(StatusCode::BAD_REQUEST, "invalid Iris reply");
    };
    let accepted = record::accepted(&reply);
    let (Ok(line), Ok(response)) = (
        record::line(&reply, &accepted),
        serde_json::to_vec(&accepted),
    ) else {
        return fixture::error(StatusCode::INTERNAL_SERVER_ERROR, "cannot record reply");
    };
    let mut out = io::stdout().lock();
    if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
        return fixture::error(StatusCode::INTERNAL_SERVER_ERROR, "cannot record evidence");
    }
    fixture::respond(StatusCode::ACCEPTED, JSON, Bytes::from(response))
}
