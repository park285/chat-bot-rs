use std::fmt::Write as _;
use std::future::pending;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chatbot_observability::analytics::{Observation, Outcome, Recorder};
use http::StatusCode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use crate::ai::attempt::Policy;

#[derive(Clone, Debug)]
pub enum Reply {
    Respond {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Stall {
        status: u16,
        headers: Vec<(String, String)>,
        body: Vec<u8>,
    },
    Hang,
}

impl Reply {
    pub fn new(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self::Respond {
            status,
            headers: vec![("Content-Type".to_owned(), content_type.to_owned())],
            body: body.into(),
        }
    }

    pub fn json(status: u16, body: &str) -> Self {
        Self::new(status, "application/json", body)
    }

    pub fn events(body: impl Into<Vec<u8>>) -> Self {
        Self::new(200, "text/event-stream", body)
    }

    pub fn stall(content_type: &str) -> Self {
        Self::Stall {
            status: 200,
            headers: vec![("Content-Type".to_owned(), content_type.to_owned())],
            body: Vec::new(),
        }
    }

    pub fn stall_after(body: impl Into<Vec<u8>>) -> Self {
        Self::Stall {
            status: 200,
            headers: vec![("Content-Type".to_owned(), "text/event-stream".to_owned())],
            body: body.into(),
        }
    }

    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        if let Self::Respond { headers, .. } | Self::Stall { headers, .. } = &mut self {
            headers.push((name.to_owned(), value.to_owned()));
        }
        self
    }
}

#[derive(Clone, Debug, Default)]
pub struct Captured {
    pub method: String,
    pub target: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Captured {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("request body is JSON")
    }
}

struct Shared {
    replies: Vec<Reply>,
    captured: Mutex<Vec<Captured>>,
    served: AtomicUsize,
}

pub struct Stub {
    pub url: String,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

impl Stub {
    pub async fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind stub");
        let url = format!("http://{}", listener.local_addr().expect("stub address"));
        let shared = Arc::new(Shared {
            replies,
            captured: Mutex::new(Vec::new()),
            served: AtomicUsize::new(0),
        });
        let task = tokio::spawn(accept(listener, Arc::clone(&shared)));
        Self { url, shared, task }
    }

    pub fn captured(&self) -> Vec<Captured> {
        self.shared
            .captured
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Drop for Stub {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    let mut connections = JoinSet::new();
    while let Ok((stream, _)) = listener.accept().await {
        connections.spawn(serve(stream, Arc::clone(&shared)));
    }
}

async fn serve(mut stream: TcpStream, shared: Arc<Shared>) {
    let Some(request) = read_request(&mut stream).await else {
        return;
    };
    let index = shared.served.fetch_add(1, Ordering::SeqCst);
    shared
        .captured
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(request);
    let reply = shared
        .replies
        .get(index)
        .or_else(|| shared.replies.last())
        .cloned()
        .unwrap_or(Reply::Hang);
    write_reply(stream, reply).await;
}

async fn read_request(stream: &mut TcpStream) -> Option<Captured> {
    let mut buffer = Vec::new();
    let head_end = read_head(stream, &mut buffer).await?;
    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut request_line = lines.next()?.split(' ');
    let method = request_line.next()?.to_owned();
    let target = request_line.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = buffer.split_off(head_end);
    read_body(stream, &mut body, length).await?;
    Some(Captured {
        method,
        target,
        headers,
        body,
    })
}

async fn read_head(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> Option<usize> {
    loop {
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            return Some(position + 4);
        }
        if stream.read_buf(buffer).await.ok()? == 0 {
            return None;
        }
    }
}

async fn read_body(stream: &mut TcpStream, body: &mut Vec<u8>, length: usize) -> Option<()> {
    while body.len() < length {
        if stream.read_buf(body).await.ok()? == 0 {
            return None;
        }
    }
    body.truncate(length);
    Some(())
}

async fn write_reply(stream: TcpStream, reply: Reply) {
    match reply {
        Reply::Respond {
            status,
            headers,
            body,
        } => {
            respond(
                stream,
                &response_head(status, &headers, Some(body.len())),
                &body,
            )
            .await;
        }
        Reply::Stall {
            status,
            headers,
            body,
        } => {
            stall(stream, &response_head(status, &headers, None), &body).await;
        }
        Reply::Hang => {
            let _held = stream;
            pending::<()>().await;
        }
    }
}

async fn respond(mut stream: TcpStream, head: &str, body: &[u8]) {
    if stream.write_all(head.as_bytes()).await.is_ok() {
        stream.write_all(body).await.ok();
    }
    stream.shutdown().await.ok();
}

async fn stall(mut stream: TcpStream, head: &str, body: &[u8]) {
    stream.write_all(head.as_bytes()).await.ok();
    stream.write_all(body).await.ok();
    stream.flush().await.ok();
    pending::<()>().await;
}

fn response_head(status: u16, headers: &[(String, String)], length: Option<usize>) -> String {
    let reason = StatusCode::from_u16(status)
        .ok()
        .and_then(|code| code.canonical_reason())
        .unwrap_or("Status");
    let mut head = format!("HTTP/1.1 {status} {reason}\r\nConnection: close\r\n");
    for (name, value) in headers {
        write!(head, "{name}: {value}\r\n").expect("write to string");
    }
    if let Some(length) = length {
        write!(head, "Content-Length: {length}\r\n").expect("write to string");
    }
    head.push_str("\r\n");
    head
}

#[derive(Default)]
pub struct Recorded(Mutex<Vec<Observation>>);

impl Recorder for Recorded {
    fn record(&self, observation: Observation) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(observation);
    }
}

impl Recorded {
    pub fn observations(&self) -> Vec<Observation> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn outcomes(&self) -> Vec<Outcome> {
        self.observations()
            .iter()
            .filter_map(|observation| observation.outcome)
            .collect()
    }
}

pub fn http() -> reqwest::Client {
    crate::ai::transport::client(Duration::from_secs(2), Duration::from_secs(90), 4)
        .expect("provider http client")
}

pub fn policy(max_attempts: u32, hedge_after: Option<Duration>) -> Policy {
    Policy {
        max_attempts: NonZeroU32::new(max_attempts).expect("positive attempts"),
        header_timeout: Duration::from_secs(5),
        hedge_after,
        observer: None,
    }
}

pub fn impatient(max_attempts: u32) -> Policy {
    Policy {
        header_timeout: Duration::from_secs(1),
        ..policy(max_attempts, None)
    }
}

pub fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(30)
}
