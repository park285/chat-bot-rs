use std::time::Duration;

use http::StatusCode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};

use super::tally::{End, Measurement};
use super::{BODY_LIMIT, Transport, finish_workers, measure};

async fn server(status: u16, size: usize, delay: Duration) -> (Transport, JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let address = listener.local_addr().expect("server address");
    let serving = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("connection");
        let mut data = [0; 2048];
        let mut read = 0;
        while !data[..read].windows(4).any(|part| part == b"\r\n\r\n") {
            let count = stream.read(&mut data[read..]).await.expect("request");
            assert_ne!(count, 0);
            read += count;
        }
        let headers = format!(
            "HTTP/1.1 {status} Test\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(headers.as_bytes()).await.expect("headers");
        tokio::time::sleep(delay).await;
        let _ = stream.write_all(&vec![b'a'; size]).await;
    });
    let client = reqwest::Client::builder()
        .http1_only()
        .no_proxy()
        .build()
        .expect("client");
    let url = url::Url::parse(&format!("http://{address}/")).expect("loopback");
    (Transport::Http1(client, url), serving)
}

#[tokio::test]
async fn completed_and_failed_statuses_include_delayed_body_time() {
    let delay = Duration::from_millis(150);
    for status in [StatusCode::OK, StatusCode::SERVICE_UNAVAILABLE] {
        let (transport, task) = server(status.as_u16(), 1, delay).await;
        let response = measure(&transport, Duration::from_secs(10)).await;
        task.await.expect("server");
        assert_eq!(response.end, End::Complete);
        let (headers, code) = response.headers.expect("headers");
        assert_eq!(code, status);
        assert_eq!(response.bytes, 1);
        assert!(headers < response.elapsed, "{response:?}");
        assert!(response.elapsed >= delay, "{response:?}");
    }
}

#[tokio::test]
async fn an_exact_limit_is_a_complete_body_but_an_additional_byte_is_truncated() {
    for (size, expected) in [
        (BODY_LIMIT, End::Complete),
        (BODY_LIMIT + 1, End::Truncated),
    ] {
        let (transport, task) = server(200, size, Duration::ZERO).await;
        let response = measure(&transport, Duration::from_secs(10)).await;
        task.await.expect("server");
        assert_eq!(response.end, expected);
        assert_eq!(response.bytes, BODY_LIMIT);
    }
}

#[tokio::test]
async fn an_unfinished_body_times_out_after_headers() {
    let timeout = Duration::from_secs(1);
    let (transport, task) = server(200, 1, Duration::from_secs(20)).await;
    let response = measure(&transport, timeout).await;
    task.abort();
    let stopped = task.await.expect_err("stop the stalled response");
    assert!(stopped.is_cancelled());
    assert_eq!(response.end, End::Timeout(timeout));
    assert!(response.elapsed >= timeout);
    assert!(response.headers.is_some());
}

#[tokio::test]
async fn worker_panics_fail_the_run_after_other_workers_finish() {
    let mut workers = JoinSet::new();
    workers.spawn(async { panic!("worker failure") });
    let (sent, mut received) = tokio::sync::oneshot::channel();
    workers.spawn(async move {
        tokio::task::yield_now().await;
        sent.send(()).expect("receiver");
    });
    assert_eq!(finish_workers(workers).await, 1);
    assert_eq!(received.try_recv(), Ok(()));
}

#[test]
fn a_large_chunk_is_counted_only_to_the_limit() {
    let mut reading = Measurement::default();
    assert!(reading.truncated(usize::MAX));
    assert_eq!(reading.bytes, BODY_LIMIT);
}
