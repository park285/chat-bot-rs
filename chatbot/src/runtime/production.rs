mod builder;
mod loaded;

use std::sync::Arc;

use chatbot_features::questionhelp::Limiter;
use chatbot_features::quota::InboxDrawReconciler;
use chatbot_market::integrations::hangang::Reporter;
use chatbot_platform::ttlwindow::ValkeyStore;
use chatbot_service::assembly::Service;
use chatbot_service::ports::Ports;
use chatbot_state::session;
use tokio::time::Instant;

use super::assembly::{Assembly, AssemblyError, Core, Foundation};
use super::clients::{Clients, StockCards};
use super::workers;
use crate::app::{Drain, ProbeError};

use builder::Builder;
use loaded::Loaded;

pub struct Production;

pub struct Bot;

impl Ports for Bot {
    type Iris = iris_client::Client;
    type Hangang = Reporter;
    type Stock = Arc<StockCards>;
    type Windows = ValkeyStore;
    type Cards = Limiter;
}

impl Assembly for Production {
    type Dispatcher = Service<Bot>;

    fn assemble(
        self,
        foundation: &Foundation,
    ) -> impl Future<Output = Result<Core<Service<Bot>>, AssemblyError>> + Send {
        assemble(foundation, foundation.clients.clone())
    }
}

pub(super) async fn assemble(
    foundation: &Foundation,
    clients: Clients,
) -> Result<Core<Service<Bot>>, AssemblyError> {
    let builder = Builder::new(foundation, clients);
    let loaded = Loaded::read(&builder)?;
    let memory = builder.memory()?;
    match builder.service(loaded, &memory) {
        Ok(service) => Ok(core(foundation, service, memory)),
        Err(error) => {
            let deadline = Instant::now() + foundation.config.workers.shutdown_timeout;
            if let Err(close) = memory.close(deadline).await {
                tracing::warn!(
                    error = &close as &(dyn std::error::Error + 'static),
                    "app_close_step_failed"
                );
            }
            Err(error.into())
        }
    }
}

fn core(
    foundation: &Foundation,
    service: Service<Bot>,
    memory: session::Store,
) -> Core<Service<Bot>> {
    let mut registrations: Vec<_> = service
        .handle
        .pools
        .active()
        .map(|lane| workers::memory_pool(lane.name(), lane))
        .collect();
    registrations.push(workers::compaction(&memory));
    Core {
        admin: foundation.admin(service.handle.clone()),
        session_locker: Some(service.handle.locker.clone()),
        reconciler: Arc::new(InboxDrawReconciler),
        workers: registrations,
        drains: drains(service.clone(), memory),
        dispatcher: Arc::new(service),
    }
}

fn drains(service: Service<Bot>, memory: session::Store) -> Vec<Drain> {
    let quiescing = service.clone();
    vec![
        Drain::new("bot", move |deadline| {
            let service = service.clone();
            async move {
                let failures = service.close(deadline).await;
                if failures.is_empty() {
                    return Ok(());
                }
                let lanes: Vec<String> = failures.iter().map(ToString::to_string).collect();
                Err(ProbeError::from(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    lanes.join("; "),
                )))
            }
        })
        .quiescing(move || quiescing.quiesce()),
        Drain::new("session compaction pool", move |deadline| {
            let memory = memory.clone();
            async move { memory.close(deadline).await.map_err(ProbeError::from) }
        }),
    ]
}
