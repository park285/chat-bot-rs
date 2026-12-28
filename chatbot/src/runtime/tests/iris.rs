use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chatbot_platform::digest::sha256_hex;
use http::header::{CONTENT_TYPE, HeaderValue};
use http::{Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Limited};
use iris_h3::{RequestBody, Server, ServerOptions};
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio_util::bytes::Bytes;
use tokio_util::sync::CancellationToken;

use crate::app::tests::cert::Identity;

const BODY_LIMIT: usize = 16 << 20;
const JSON: &str = "application/json";

pub fn gif() -> Vec<u8> {
    let mut data = vec![7_u8; 64];
    data[..6].copy_from_slice(b"GIF89a");
    data
}

#[derive(Default)]
pub struct Recorded {
    replies: Mutex<Vec<Value>>,
    chunks: Mutex<Vec<Value>>,
}

impl Recorded {
    pub fn replies(&self) -> Vec<Value> {
        self.replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn chunks(&self) -> usize {
        self.chunks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    fn reply(&self, body: &[u8]) -> Response<Bytes> {
        let reply = serde_json::from_slice(body)
            .ok()
            .or_else(|| metadata(body))
            .unwrap_or(Value::Null);
        let mut replies = self.replies.lock().unwrap_or_else(PoisonError::into_inner);
        let accepted = json!({
            "success": true,
            "delivery": "queued",
            "requestId": format!("boot-{}", replies.len()),
            "room": reply["room"],
            "type": reply["type"],
        });
        replies.push(reply);
        respond(StatusCode::ACCEPTED, &accepted)
    }

    fn status(&self, id: &str) -> Response<Bytes> {
        let replies = self.replies.lock().unwrap_or_else(PoisonError::into_inner);
        if id
            .strip_prefix("boot-")
            .and_then(|i| i.parse::<usize>().ok())
            .is_some_and(|i| i < replies.len())
        {
            respond(
                StatusCode::OK,
                &json!({"requestId":id,"state":"handoff_completed"}),
            )
        } else {
            respond(StatusCode::NOT_FOUND, &json!({"error":"unknown receipt"}))
        }
    }

    fn chunk(&self, body: &[u8]) -> Response<Bytes> {
        let request: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let data = gif();
        let answer = json!({
            "totalLength": data.len(),
            "mimeType": "image/gif",
            "sha256": sha256_hex(&data),
            "eof": true,
            "mediaCount": 1,
        });
        self.chunks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(request);
        Response::builder()
            .header(CONTENT_TYPE, "application/octet-stream")
            .header("x-iris-media", answer.to_string())
            .body(Bytes::from(data))
            .expect("media response")
    }
}

fn metadata(body: &[u8]) -> Option<Value> {
    let text = String::from_utf8_lossy(body);
    let (_, rest) = text.split_once("name=\"metadata\"\r\n\r\n")?;
    let (json, _) = rest.split_once("\r\n--")?;
    serde_json::from_str(json).ok()
}

fn respond(status: StatusCode, body: &Value) -> Response<Bytes> {
    let mut response = Response::new(Bytes::from(body.to_string()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(CONTENT_TYPE, HeaderValue::from_static(JSON));
    response
}

async fn handle(recorded: Arc<Recorded>, request: Request<RequestBody>) -> Response<Bytes> {
    let (parts, body) = request.into_parts();
    let Ok(collected) = Limited::new(body, BODY_LIMIT).collect().await else {
        return respond(StatusCode::BAD_REQUEST, &json!({"error": "body"}));
    };
    let body = collected.to_bytes();
    match (&parts.method, parts.uri.path()) {
        (&Method::GET, "/ready") => respond(StatusCode::OK, &json!({"status": "ready"})),
        (&Method::GET, "/auth/epoch") => respond(
            StatusCode::OK,
            &json!({"epoch": "0123456789abcdef0123456789abcdef"}),
        ),
        (&Method::POST, "/reply") => recorded.reply(&body),
        (&Method::GET, path) if let Some(id) = path.strip_prefix("/reply-status/") => {
            recorded.status(id)
        }
        (&Method::POST, "/media/chunk") => recorded.chunk(&body),
        (&Method::POST, "/query/recent-messages") => {
            respond(StatusCode::OK, &json!({"chatId": 81, "messages": []}))
        }
        _ => respond(StatusCode::NOT_FOUND, &json!({"error": "not found"})),
    }
}

async fn serve_request(
    recorded: Arc<Recorded>,
    request: Request<RequestBody>,
) -> Response<http_body_util::Full<Bytes>> {
    handle(recorded, request)
        .await
        .map(http_body_util::Full::new)
}

pub struct FakeIris {
    pub address: SocketAddr,
    pub recorded: Arc<Recorded>,
    stop: CancellationToken,
    task: JoinHandle<()>,
}

impl FakeIris {
    pub fn start(identity: &Identity) -> Self {
        let server = Server::bind(&ServerOptions {
            address: SocketAddr::from(([127, 0, 0, 1], 0)),
            cert_file: identity.cert_file.clone(),
            key_file: identity.key_file.clone(),
            reload_interval: iris_h3::DEFAULT_RELOAD_INTERVAL,
            body_read_timeout: Some(Duration::from_secs(10)),
            header_read_timeout: Duration::from_secs(10),
            max_connections: None,
        })
        .expect("bind fake Iris");
        let address = server.local_addr().expect("fake Iris address");
        let recorded = Arc::new(Recorded::default());
        let stop = CancellationToken::new();
        let handler = {
            let recorded = Arc::clone(&recorded);
            move |request| serve_request(Arc::clone(&recorded), request)
        };
        let stopped = stop.clone();
        let task = tokio::spawn(async move {
            server
                .serve(handler, async move {
                    stopped.cancelled().await;
                    tokio::time::Instant::now() + Duration::from_secs(1)
                })
                .await;
        });
        Self {
            address,
            recorded,
            stop,
            task,
        }
    }

    pub fn base_url(&self) -> String {
        format!("https://{}", self.address)
    }

    pub async fn stop(self) {
        self.stop.cancel();
        self.task.await.expect("fake Iris task");
    }
}
