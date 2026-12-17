use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use chatbot_platform::observability::Metrics;
use iris_client::webhook::SignatureVersionDiagnostics;
use socket2::{Domain, Socket, Type};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::Instant;

use super::super::auth::BearerToken;
use super::super::listener::{Diagnostics, Listening};
use super::super::metrics::Exposition;
use super::super::routes::Table;

fn diagnostics() -> Diagnostics {
    Diagnostics {
        table: Table::listener(),
        exposition: Arc::new(Exposition {
            webhook: Arc::new(Metrics::default()),
            signatures: Box::new(|| SignatureVersionDiagnostics {
                v3_validated: 0,
                unknown_rejected: 0,
                malformed_rejected: 0,
            }),
            inbox: None,
            registry: None,
        }),
        token: BearerToken::new("token"),
    }
}

fn refusing_accept() -> TcpListener {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None).expect("socket");
    socket
        .bind(&SocketAddr::from((Ipv4Addr::LOCALHOST, 0)).into())
        .expect("bind");
    socket.set_nonblocking(true).expect("nonblocking");
    TcpListener::from_std(socket.into()).expect("listener")
}

async fn connected(read_header: Duration) -> (Listening, TcpStream) {
    let tcp = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let address = tcp.local_addr().expect("address");
    let listening = Listening::spawn(tcp, Arc::new(diagnostics()), read_header);
    let client = TcpStream::connect(address).await.expect("connect");
    (listening, client)
}

#[tokio::test]
async fn shutdown_closes_an_idle_keep_alive_connection_at_once() {
    let (listening, mut client) = connected(Duration::from_secs(5)).await;
    client
        .write_all(b"GET /health HTTP/1.1\r\nHost: metrics\r\n\r\n")
        .await
        .expect("request");
    let mut response = [0_u8; 256];
    assert!(client.read(&mut response).await.expect("response") > 0);
    let started = Instant::now();
    listening
        .shutdown(started + Duration::from_secs(5))
        .await
        .expect("shutdown");
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn shutdown_waits_for_a_partial_request_only_until_the_header_timeout() {
    let (listening, mut client) = connected(Duration::from_secs(1)).await;
    client
        .write_all(b"GET /health HTTP/1.1\r\nHost: metrics\r\n")
        .await
        .expect("partial request");
    let started = Instant::now();
    listening
        .shutdown(started + Duration::from_secs(5))
        .await
        .expect("shutdown");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test(start_paused = true)]
async fn shutdown_does_not_wait_out_the_accept_failure_backoff() {
    let listening = Listening::spawn(refusing_accept(), Arc::new(diagnostics()), Duration::ZERO);
    tokio::time::sleep(Duration::from_millis(5500)).await;
    let started = Instant::now();
    listening
        .shutdown(started + Duration::from_secs(5))
        .await
        .expect("shutdown");
    assert_eq!(started.elapsed(), Duration::ZERO);
}
