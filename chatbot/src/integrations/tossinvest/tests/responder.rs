use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::super::{Client, ClientOptions, TOKEN_PATH};

pub(super) const CLIENT_ID: &str = "fixture-client";
pub(super) const CLIENT_KEY: &str = "fixture-key";
const ISSUED_TOKEN: &str = r#"{"access_token":"issued","token_type":"Bearer","expires_in":3600}"#;

#[derive(Clone, Debug)]
pub(super) struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    pub(super) fn json(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".to_owned(), "application/json".to_owned())],
            body: body.as_bytes().to_vec(),
        }
    }

    #[must_use]
    pub(super) fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    fn encode(&self) -> Vec<u8> {
        let mut head = format!("HTTP/1.1 {} Fixture\r\n", self.status);
        for (name, value) in &self.headers {
            write!(head, "{name}: {value}\r\n").expect("writing to a String succeeds");
        }
        write!(
            head,
            "Content-Length: {}\r\nConnection: close\r\n\r\n",
            self.body.len()
        )
        .expect("writing to a String succeeds");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

#[derive(Clone, Debug)]
pub(super) struct Request {
    pub(super) line: String,
    headers: Vec<(String, String)>,
    pub(super) body: String,
}

impl Request {
    pub(super) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub(super) fn is_token(&self) -> bool {
        self.line == format!("POST {TOKEN_PATH}")
    }
}

struct Script {
    token: Vec<Reply>,
    api: Vec<Reply>,
}

impl Script {
    fn reply(&self, token: bool, index: usize) -> Reply {
        let replies = if token { &self.token } else { &self.api };
        replies
            .get(index)
            .or_else(|| replies.last())
            .cloned()
            .unwrap_or_else(|| Reply::json(200, ISSUED_TOKEN))
    }
}

type Log = Arc<Mutex<Vec<Request>>>;

pub(super) struct Responder {
    base: String,
    log: Log,
}

impl Responder {
    pub(super) async fn start(token: Vec<Reply>, api: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind responder");
        let base = format!(
            "http://{}",
            listener.local_addr().expect("responder address")
        );
        let log = Log::default();
        tokio::spawn(serve(
            listener,
            Arc::new(Script { token, api }),
            Arc::clone(&log),
        ));
        Self { base, log }
    }

    pub(super) fn requests(&self) -> Vec<Request> {
        self.log
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn client(&self) -> Client {
        let options = ClientOptions {
            base_url: Some(self.base.clone()),
            timeout: Some(Duration::from_secs(60)),
        };
        Client::new(CLIENT_ID, CLIENT_KEY, &options).expect("client builds")
    }
}

async fn serve(listener: TcpListener, script: Arc<Script>, log: Log) {
    while let Ok((stream, _)) = listener.accept().await {
        tokio::spawn(answer(stream, Arc::clone(&script), Arc::clone(&log)));
    }
}

async fn answer(mut stream: TcpStream, script: Arc<Script>, log: Log) {
    let Some(request) = read_request(&mut stream).await else {
        return;
    };
    let reply = {
        let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
        let token = request.is_token();
        let index = log.iter().filter(|seen| seen.is_token() == token).count();
        log.push(request);
        script.reply(token, index)
    };
    let written = stream.write_all(&reply.encode()).await;
    let closed = stream.shutdown().await;
    drop((written, closed));
}

async fn read_request(stream: &mut TcpStream) -> Option<Request> {
    let (head, mut body) = read_head(stream).await?;
    let mut lines = head.split("\r\n");
    let mut start = lines.next()?.split(' ');
    let line = format!("{} {}", start.next()?, start.next()?);
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    while body.len() < length {
        let mut buffer = [0; 4096];
        let read = stream
            .read(&mut buffer)
            .await
            .ok()
            .filter(|read| *read > 0)?;
        body.extend_from_slice(&buffer[..read]);
    }
    Some(Request {
        line,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

async fn read_head(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut data = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        if let Some(end) = data.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8(data[..end].to_vec()).ok()?;
            return Some((head, data[end + 4..].to_vec()));
        }
        let read = stream
            .read(&mut buffer)
            .await
            .ok()
            .filter(|read| *read > 0)?;
        data.extend_from_slice(&buffer[..read]);
    }
}
