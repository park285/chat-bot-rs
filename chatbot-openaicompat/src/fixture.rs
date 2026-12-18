use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chatbot_observability::analytics::{Observation, Outcome, Recorder};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::{Client, Settings};
use chatbot_provider::ai::attempt::Policy;
use chatbot_provider::ai::transport;

pub const MODEL: &str = "gpt-5.4-mini";
pub const API_KEY: &str = "fixture-key";

pub enum Reply {
    Full(Vec<u8>),
    Stall(Vec<u8>),
}

pub struct Captured {
    pub head: String,
    pub body: Vec<u8>,
}

impl Captured {
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("request json")
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim().eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }

    pub fn request_line(&self) -> &str {
        self.head.lines().next().unwrap_or_default()
    }
}

type Requests = Arc<Mutex<Vec<Captured>>>;

pub struct Server {
    pub base_url: String,
    requests: Requests,
    task: JoinHandle<()>,
}

impl Server {
    pub async fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let base_url = format!("http://{}/v1", listener.local_addr().expect("address"));
        let requests = Requests::default();
        let captured = Arc::clone(&requests);
        let task = tokio::spawn(async move {
            let mut replies = replies.into_iter();
            while let Ok((stream, _)) = listener.accept().await {
                let reply = replies
                    .next()
                    .unwrap_or_else(|| Reply::Full(json(500, "{}")));
                tokio::spawn(serve(stream, reply, Arc::clone(&captured)));
            }
        });
        Self {
            base_url,
            requests,
            task,
        }
    }

    pub fn seen(&self) -> usize {
        self.requests
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    pub fn requests(&self) -> Vec<Captured> {
        std::mem::take(&mut *self.requests.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn serve(mut stream: TcpStream, reply: Reply, requests: Requests) {
    let captured = read_request(&mut stream).await;
    requests
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(captured);
    match reply {
        Reply::Full(bytes) => {
            let written = stream.write_all(&bytes).await;
            let closed = stream.shutdown().await;
            drop((written, closed));
        }
        Reply::Stall(bytes) => {
            let written = stream.write_all(&bytes).await;
            drop(written);
            hold(&mut stream).await;
        }
    }
}

async fn hold(stream: &mut TcpStream) {
    let mut buffer = [0; 64];
    while matches!(stream.read(&mut buffer).await, Ok(read) if read > 0) {}
}

async fn read_request(stream: &mut TcpStream) -> Captured {
    let mut request = Vec::new();
    let mut buffer = [0; 8192];
    let split = loop {
        if let Some(index) = request.windows(4).position(|window| window == b"\r\n\r\n") {
            break index + 4;
        }
        let read = stream.read(&mut buffer).await.expect("read request");
        assert!(read > 0, "request ended before headers");
        request.extend_from_slice(&buffer[..read]);
    };
    let head = String::from_utf8_lossy(&request[..split]).into_owned();
    let length = head
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().expect("content length"))
        })
        .unwrap_or_default();
    while request.len() < split + length {
        let read = stream.read(&mut buffer).await.expect("read body");
        assert!(read > 0, "request ended before body");
        request.extend_from_slice(&buffer[..read]);
    }
    Captured {
        head,
        body: request[split..split + length].to_vec(),
    }
}

pub fn response(status: u16, headers: &[(&str, &str)], body: &[u8]) -> Vec<u8> {
    let mut head = format!("HTTP/1.1 {status} Status\r\nConnection: close\r\n");
    for (name, value) in headers {
        head = format!("{head}{name}: {value}\r\n");
    }
    let mut response = format!("{head}Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    response.extend_from_slice(body);
    response
}

pub fn json(status: u16, body: &str) -> Vec<u8> {
    response(
        status,
        &[("Content-Type", "application/json")],
        body.as_bytes(),
    )
}

pub fn events(events: &[(&str, &str)]) -> String {
    events
        .iter()
        .map(|(kind, data)| {
            if kind.is_empty() {
                format!("data: {data}\n\n")
            } else {
                format!("event: {kind}\ndata: {data}\n\n")
            }
        })
        .collect()
}

pub fn stream(body: &str) -> Vec<u8> {
    response(
        200,
        &[("Content-Type", "text/event-stream")],
        body.as_bytes(),
    )
}

pub fn stream_headers() -> Vec<u8> {
    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n".to_vec()
}

#[derive(Default)]
pub struct Observed(Mutex<Vec<Observation>>);

impl Observed {
    pub fn taken(&self) -> Vec<Observation> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub fn outcomes(&self) -> Vec<Outcome> {
        self.taken()
            .into_iter()
            .filter_map(|observation| observation.outcome)
            .collect()
    }
}

impl Recorder for Observed {
    fn record(&self, observation: Observation) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(observation);
    }
}

pub fn policy(max_attempts: u32, hedge_after: Option<Duration>) -> Policy {
    Policy {
        max_attempts: NonZeroU32::new(max_attempts).expect("attempts"),
        header_timeout: Duration::from_secs(5),
        hedge_after,
        observer: None,
    }
}

pub fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(20)
}

pub struct Fixture {
    pub server: Server,
    pub client: Client,
    pub observed: Arc<Observed>,
}

impl Fixture {
    pub async fn new(policy: Policy, replies: Vec<Reply>) -> Self {
        Self::with_breaker(policy, None, replies).await
    }

    pub async fn with_breaker(
        policy: Policy,
        breaker: Option<chatbot_provider::config::Breaker>,
        replies: Vec<Reply>,
    ) -> Self {
        let server = Server::start(replies).await;
        let observed = Arc::new(Observed::default());
        let http = transport::client(Duration::from_secs(2), Duration::from_secs(30), 4)
            .expect("http client");
        let settings = Settings {
            base_url: &server.base_url,
            api_key: API_KEY,
            model: MODEL,
            reasoning_effort: "",
            policy,
            breaker,
        };
        let recorder: Arc<dyn Recorder> = observed.clone();
        let client = Client::new(&settings, http, Some(recorder)).expect("client");
        Self {
            server,
            client,
            observed,
        }
    }
}
