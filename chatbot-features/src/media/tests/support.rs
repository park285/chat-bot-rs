use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64ct::{Base64, Encoding};
use chatbot_platform::digest::sha256_hex;
use iris_client::webhook::{MESSAGE_TYPE_MULTI_PHOTO, MESSAGE_TYPE_PHOTO};
use iris_client::{MediaChunkRequest, MediaChunkResponse};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::media::{ChunkFetcher, FetchError, MediaRef, MediaRefParts};

pub const GIF: &str = "image/gif";

pub fn parts(kind: &str, count: i64) -> MediaRefParts {
    MediaRefParts {
        version: 1,
        message_id: "message-1".to_owned(),
        source_generation_id: 3,
        raw_source_log_id: 2,
        source_log_id: 9,
        chat_id: "11".to_owned(),
        chat_log_id: "12".to_owned(),
        kind: kind.to_owned(),
        media_index: 0,
        media_count: count,
    }
}

pub fn photo_ref() -> MediaRef {
    MediaRef::new(parts(MESSAGE_TYPE_PHOTO, 1)).expect("photo ref")
}

pub fn multi_ref(index: i64) -> MediaRef {
    MediaRef::new(MediaRefParts {
        media_index: index,
        ..parts(MESSAGE_TYPE_MULTI_PHOTO, 2)
    })
    .expect("multi ref")
}

pub fn gif_data(length: usize) -> Vec<u8> {
    let mut data = vec![0; length];
    data[..6].copy_from_slice(b"GIF89a");
    data
}

pub fn chunk(data: &[u8], total: usize, eof: bool) -> MediaChunkResponse {
    let mut response = MediaChunkResponse::default();
    response.chunk_base64 = Base64::encode_string(data);
    response.total_length = i64::try_from(total).expect("total");
    response.mime_type = GIF.to_owned();
    response.sha256 = sha256_hex(data);
    response.eof = eof;
    response.media_count = 1;
    response
}

pub fn chunks(data: &[u8], size: usize, mime: &str, count: i64) -> Vec<MediaChunkResponse> {
    let digest = sha256_hex(data);
    data.chunks(size)
        .enumerate()
        .map(|(index, piece)| {
            let mut response = chunk(piece, data.len(), (index + 1) * size >= data.len());
            response.sha256 = digest.clone();
            response.mime_type = mime.to_owned();
            response.media_count = count;
            response
        })
        .collect()
}

#[derive(Default)]
pub struct Scripted {
    responses: Mutex<VecDeque<MediaChunkResponse>>,
    pub requests: Mutex<Vec<MediaChunkRequest>>,
}

impl Scripted {
    pub fn new(responses: Vec<MediaChunkResponse>) -> Self {
        Self {
            responses: Mutex::new(responses.into()),
            requests: Mutex::default(),
        }
    }

    pub fn requests(&self) -> Vec<MediaChunkRequest> {
        self.requests.lock().expect("requests").clone()
    }
}

impl ChunkFetcher for Scripted {
    fn fetch_chunk(
        &self,
        request: &MediaChunkRequest,
    ) -> impl Future<Output = Result<MediaChunkResponse, FetchError>> + Send {
        self.requests
            .lock()
            .expect("requests")
            .push(request.clone());
        let next = self
            .responses
            .lock()
            .expect("responses")
            .pop_front()
            .ok_or_else(|| "scripted fetcher exhausted".into());
        std::future::ready(next)
    }
}

pub struct Blocking;

impl ChunkFetcher for Blocking {
    async fn fetch_chunk(&self, _: &MediaChunkRequest) -> Result<MediaChunkResponse, FetchError> {
        std::future::pending().await
    }
}

pub struct Reply {
    pub status: &'static str,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    pub delay: Duration,
}

impl Reply {
    pub fn ok(content_type: &str, body: &[u8]) -> Self {
        Self {
            status: "200 OK",
            headers: vec![("Content-Type", content_type.to_owned())],
            body: body.to_vec(),
            delay: Duration::ZERO,
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut head = format!(
            "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n",
            self.status,
            self.body.len()
        );
        for (name, value) in &self.headers {
            head.push_str(name);
            head.push_str(": ");
            head.push_str(value);
            head.push_str("\r\n");
        }
        head.push_str("\r\n");
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(&self.body);
        bytes
    }
}

pub type RequestHeads = Arc<Mutex<Vec<String>>>;

async fn read_request_head(stream: &mut TcpStream) -> String {
    let mut buffer = vec![0; 4096];
    let mut received = Vec::new();
    while !received.windows(4).any(|window| window == b"\r\n\r\n") {
        match stream.read(&mut buffer).await {
            Ok(read) if read > 0 => received.extend_from_slice(&buffer[..read]),
            _ => break,
        }
    }
    String::from_utf8_lossy(&received).into_owned()
}

pub async fn serve_recording(reply: Reply) -> (String, RequestHeads) {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind responder");
    let address = listener.local_addr().expect("responder address");
    let encoded = reply.encode();
    let heads = RequestHeads::default();
    let recorded = Arc::clone(&heads);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let head = read_request_head(&mut stream).await;
            recorded.lock().expect("request heads").push(head);
            tokio::time::sleep(reply.delay).await;
            let _ = stream.write_all(&encoded).await;
            let _ = stream.shutdown().await;
        }
    });
    (format!("http://{address}"), heads)
}

pub async fn serve(reply: Reply) -> String {
    serve_recording(reply).await.0
}
