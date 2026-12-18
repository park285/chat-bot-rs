mod client;
mod comment;
mod report;

use std::time::Duration;

use chatbot_platform::errorchain::Chain;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use super::Client;

const PRIMARY: &str = r#"{"STATUS":"OK","DATAs":{"DATA":{"HANGANG":{"안양천":{"TEMP":10.8,"LAST_UPDATE":"2026-03-19 05:00:00"},"선유":{"TEMP":9.6,"LAST_UPDATE":"2026-03-19 04:00:00"},"미상":{"TEMP":8.1,"LAST_UPDATE":"2026-03-19 03:00:00"},"노량진":{"TEMP":10.1,"LAST_UPDATE":"2026-03-19 04:30:00"}}}}}"#;

struct Responder {
    url: String,
    request: JoinHandle<Vec<u8>>,
}

async fn listen(path: &str) -> (TcpListener, String) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}{path}", listener.local_addr().expect("address"));
    (listener, url)
}

async fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut buffer = [0; 1024];
    while !request.windows(4).any(|window| window == b"\r\n\r\n") {
        let read = stream.read(&mut buffer).await.expect("read request");
        if read == 0 {
            break;
        }
        request.extend_from_slice(&buffer[..read]);
    }
    request
}

async fn respond_once(path: &str, response: Vec<u8>) -> Responder {
    let (listener, url) = listen(path).await;
    let request = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let request = read_request(&mut stream).await;
        let written = stream.write_all(&response).await;
        let closed = stream.shutdown().await;
        drop((written, closed));
        request
    });
    Responder { url, request }
}

async fn never_respond() -> String {
    let (listener, url) = listen("/").await;
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        read_request(&mut stream).await;
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    url
}

fn http_response(status: &str, body: &[u8]) -> Vec<u8> {
    let mut response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    )
    .into_bytes();
    response.extend_from_slice(body);
    response
}

fn client(url: &str) -> Client {
    Client::new(url, Duration::from_secs(5)).expect("client")
}

async fn fetch_error(response: Vec<u8>) -> String {
    let responder = respond_once("/", response).await;
    client(&responder.url)
        .fetch()
        .await
        .err()
        .map_or_default(|error| Chain(&error).to_string())
}
