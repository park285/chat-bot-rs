use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chatbot_platform::background::panic_message;
use iris_h3::{Drained, Server};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::close::Step;
use super::ingress::{self, Ingress};
use super::listener::{self, Diagnostics, Listening, ShutdownError};
use super::{
    Addresses, App,
    error::{BindError, RunError, RunFailure},
};

#[derive(Default)]
pub(super) struct Servers {
    h3: Mutex<Option<H3Task>>,
    listener: Mutex<Option<Arc<Listening>>>,
    pub(super) exited: CancellationToken,
}

struct H3Task {
    stop: oneshot::Sender<Instant>,
    task: JoinHandle<()>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Servers {
    fn start_h3(&self, server: Server, ingress: Arc<Ingress>) {
        let (stop, deadline) = oneshot::channel();
        let shutdown = async move { deadline.await.unwrap_or_else(|_| Instant::now()) };
        let exited = self.exited.clone();
        let handler = move |request: http::Request<iris_h3::RequestBody>| {
            let ingress = Arc::clone(&ingress);
            async move {
                ingress
                    .respond(request)
                    .await
                    .map(http_body_util::Full::new)
            }
        };
        let task = tokio::spawn(async move {
            let _exited = exited.drop_guard();
            if let Drained::Forced {
                requests,
                deliveries,
            } = server.serve(handler, shutdown).await
            {
                tracing::info!(
                    reason = "deadline exceeded",
                    requests,
                    deliveries,
                    "h3_graceful_shutdown_forced_close"
                );
            }
        });
        *lock(&self.h3) = Some(H3Task { stop, task });
    }

    async fn stop_h3(&self, deadline: Instant) {
        let Some(H3Task { stop, task }) = lock(&self.h3).take() else {
            return;
        };
        stop.send(deadline).ok();
        if let Err(error) = task.await
            && error.is_panic()
        {
            let panic = panic_message(error.into_panic());
            tracing::error!(task = "h3_ingress", %panic, "task_panic_recovered");
        }
    }

    async fn stop_listener(&self, deadline: Instant) -> Result<(), ShutdownError> {
        let listening = lock(&self.listener).clone();
        match listening {
            Some(listening) => listening.shutdown(deadline).await,
            None => Ok(()),
        }
    }

    pub(super) fn h3_step(servers: &Arc<Self>) -> Step {
        let servers = Arc::clone(servers);
        Step::new("h3 ingress", move |deadline| {
            let servers = Arc::clone(&servers);
            Box::pin(async move {
                servers.stop_h3(deadline).await;
                Ok(())
            })
        })
    }

    pub(super) fn listener_step(servers: &Arc<Self>, timeout: std::time::Duration) -> Step {
        let servers = Arc::clone(servers);
        Step::new("metrics server", move |deadline| {
            let deadline = super::close::budget(deadline, timeout);
            let servers = Arc::clone(&servers);
            Box::pin(async move { Ok(servers.stop_listener(deadline).await?) })
        })
    }
}

pub(super) async fn listen(app: &App) -> Result<Addresses, RunError> {
    match bind(app).await {
        Ok(addresses) => Ok(addresses),
        Err(failure) => {
            let closed = app.close(app.close_deadline()).await.err();
            Err(RunError::failed(RunFailure::Bind(failure), closed))
        }
    }
}

async fn bind(app: &App) -> Result<Addresses, BindError> {
    let server = ingress::bind(&app.settings)?;
    let h3 = server.local_addr().map_err(BindError::H3LocalAddress)?;
    let tcp = match app.settings.metrics_listen() {
        Some(listen) => Some(
            listener::bind(listen)
                .await
                .map_err(|error| BindError::Metrics {
                    listen: listen.to_owned(),
                    error,
                })?,
        ),
        None => None,
    };
    let metrics = tcp
        .as_ref()
        .map(TcpListener::local_addr)
        .transpose()
        .map_err(BindError::MetricsLocalAddress)?;
    app.servers.start_h3(server, Arc::clone(&app.ingress));
    tracing::info!(addr = %app.settings.h3.addr, "bot_h3_server_started");
    if let Some(tcp) = tcp {
        start_listener(app, tcp, Arc::clone(&app.diagnostics));
    }
    Ok(Addresses { h3, metrics })
}

fn start_listener(app: &App, tcp: TcpListener, router: Arc<Diagnostics>) {
    let listening = Listening::spawn(tcp, router, app.settings.http.read_header);
    *lock(&app.servers.listener) = Some(Arc::new(listening));
    tracing::info!(
        addr = app.settings.metrics_listen().unwrap_or_default(),
        "bot_metrics_server_started"
    );
}

pub(super) async fn wait(
    app: &App,
    shutdown: impl Future<Output = ()> + Send,
) -> Result<(), RunError> {
    let failure = tokio::select! {
        () = shutdown => None,
        () = app.servers.exited.cancelled() => {
            Some(RunFailure::IngressStopped)
        }
        () = app.warmer_failed.cancelled() => {
            app.runtime.cancel();
            Some(RunFailure::WarmerStopped)
        }
        () = app.inbox.failed() => {
            app.runtime.cancel();
            Some(RunFailure::InboxFailed(app.inbox.failure().unwrap_or_default()))
        }
    };
    let closed = app.close(app.close_deadline()).await.err();
    let failure = failure.or_else(|| {
        app.warmer_failed
            .is_cancelled()
            .then_some(RunFailure::WarmerStopped)
    });
    RunError::check(failure, closed)
}
