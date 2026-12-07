use std::convert::Infallible;
use std::io;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use http::request::Parts;
use http::{Request, Response};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use thiserror::Error;
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::bytes::Bytes;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use super::auth::BearerToken;
use super::metrics::Exposition;
use super::routes::{Route, Table, Target};
use super::{address, response};

const ACCEPT_BACKOFF_FLOOR: Duration = Duration::from_millis(5);
const ACCEPT_BACKOFF_CEILING: Duration = Duration::from_secs(1);

pub(super) struct Diagnostics {
    pub table: Table,
    pub exposition: Arc<Exposition>,
    pub token: BearerToken,
}

impl Diagnostics {
    async fn respond(&self, request: &Parts) -> Response<Bytes> {
        match self.table.resolve(&request.method, &request.uri) {
            Target::Route(Route::Metrics) => {
                self.exposition.metrics(&self.token, &request.headers).await
            }
            Target::Route(Route::Workers) => self.exposition.workers(&self.token, &request.headers),
            Target::Redirect(location) => response::redirect(&request.method, &location),
            Target::Route(_) | Target::Missing => response::not_found(),
        }
    }
}

pub(super) async fn bind(listen: &str) -> io::Result<TcpListener> {
    TcpListener::bind(address::resolve(listen)?).await
}

#[derive(Debug, Error)]
pub(super) enum ShutdownError {
    #[error("shutdown metrics server")]
    Accept(#[source] tokio::task::JoinError),
    #[error("shutdown metrics server: deadline exceeded")]
    Deadline,
}

pub(super) struct Listening {
    stop: CancellationToken,
    connections: TaskTracker,
    accept: Mutex<Option<JoinHandle<()>>>,
}

impl Listening {
    pub(super) fn spawn(
        listener: TcpListener,
        router: Arc<Diagnostics>,
        read_header: Duration,
    ) -> Self {
        let stop = CancellationToken::new();
        let connections = TaskTracker::new();
        let accept = tokio::spawn(accept(Accepting {
            listener,
            router,
            read_header,
            stop: stop.clone(),
            connections: connections.clone(),
        }));
        Self {
            stop,
            connections,
            accept: Mutex::new(Some(accept)),
        }
    }

    pub(super) async fn shutdown(&self, deadline: Instant) -> Result<(), ShutdownError> {
        self.stop.cancel();
        let accept = self
            .accept
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(accept) = accept {
            accept.await.map_err(ShutdownError::Accept)?;
        }
        self.connections.close();
        tokio::time::timeout_at(deadline, self.connections.wait())
            .await
            .map_err(|_| ShutdownError::Deadline)
    }
}

struct Accepting {
    listener: TcpListener,
    router: Arc<Diagnostics>,
    read_header: Duration,
    stop: CancellationToken,
    connections: TaskTracker,
}

async fn accept(state: Accepting) {
    let mut backoff = ACCEPT_BACKOFF_FLOOR;
    while let Some(accepted) = state
        .stop
        .run_until_cancelled(state.listener.accept())
        .await
    {
        match accepted {
            Ok((stream, _)) => {
                backoff = ACCEPT_BACKOFF_FLOOR;
                state.connections.spawn(serve(
                    stream,
                    Arc::clone(&state.router),
                    state.read_header,
                    state.stop.clone(),
                ));
            }
            Err(error) => {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    retry_in_ms = backoff.as_millis(),
                    "bot_metrics_server_accept_failed"
                );
                let slept = state
                    .stop
                    .run_until_cancelled(tokio::time::sleep(backoff))
                    .await;
                if slept.is_none() {
                    return;
                }
                backoff = (backoff * 2).min(ACCEPT_BACKOFF_CEILING);
            }
        }
    }
}

async fn serve(
    stream: TcpStream,
    router: Arc<Diagnostics>,
    read_header: Duration,
    stop: CancellationToken,
) {
    let service = service_fn(move |request: Request<Incoming>| {
        let router = Arc::clone(&router);
        let (parts, _) = request.into_parts();
        async move { Ok::<_, Infallible>(router.respond(&parts).await.map(Full::new)) }
    });
    let mut builder = http1::Builder::new();
    builder.timer(TokioTimer::new());
    if !read_header.is_zero() {
        builder.header_read_timeout(read_header);
    }
    let connection = builder.serve_connection(TokioIo::new(stream), service);
    tokio::pin!(connection);
    tokio::select! {
        _ = connection.as_mut() => {}
        () = stop.cancelled() => {
            connection.as_mut().graceful_shutdown();
            let _ = connection.await;
        }
    }
}
