use chatbot_service::lane::Lane;
use chatbot_state::session;
use workercontract::{
    ExecutorSnapshot, LoadedProfile, QueueSnapshot, QueueTarget, Registration, RegistryBuilder,
    Totals, WorkerTotals,
};

use super::error::StageError;

const POOLED: [&str; 3] = ["command", "draw", "summary"];
const COMMAND: &str = "command";
const COMPACTION: &str = "compaction";

pub(super) trait Snapshots: Clone + Send + Sync + 'static {
    fn executor(&self) -> ExecutorSnapshot;

    fn queue(&self) -> QueueSnapshot;

    fn totals(&self) -> WorkerTotals;
}

impl Snapshots for Lane {
    fn executor(&self) -> ExecutorSnapshot {
        self.executor_snapshot()
    }

    fn queue(&self) -> QueueSnapshot {
        self.queue_snapshot()
    }

    fn totals(&self) -> WorkerTotals {
        Self::totals(self)
    }
}

impl Snapshots for session::Store {
    fn executor(&self) -> ExecutorSnapshot {
        self.executor_snapshot()
    }

    fn queue(&self) -> QueueSnapshot {
        self.queue_snapshot()
    }

    fn totals(&self) -> WorkerTotals {
        Self::totals(self)
    }
}

pub(super) fn memory_pool<S: Snapshots>(worker_id: &str, source: &S) -> Registration {
    let (executor, queue, totals) = (source.clone(), source.clone(), source.clone());
    Registration {
        worker_id: worker_id.to_owned(),
        queue_target: QueueTarget::Memory,
        per_job_deadline_validated: worker_id == COMMAND,
        executor: Some(Box::new(move || Some(executor.executor()))),
        queue: Some(Box::new(move || queue.queue())),
        totals: Totals::Snapshot(Box::new(move || totals.totals())),
    }
}

pub(super) fn compaction(store: &session::Store) -> Registration {
    memory_pool(COMPACTION, store)
}

pub(super) fn register(
    builder: &mut RegistryBuilder,
    profile: &LoadedProfile,
    workers: Vec<Registration>,
) -> Result<(), StageError> {
    let present = |id: &str| workers.iter().any(|worker| worker.worker_id == id);
    for id in POOLED {
        let enabled = profile
            .profile()
            .workers
            .get(id)
            .is_some_and(|worker| worker.executor.enabled);
        match (enabled, present(id)) {
            (true, false) => {
                return Err(StageError::leaf(format!("worker {id} has no managed pool")));
            }
            (false, true) => {
                return Err(StageError::leaf(format!(
                    "disabled worker {id} has a managed pool"
                )));
            }
            _ => {}
        }
    }
    if !present(COMPACTION) {
        return Err(StageError::leaf(format!(
            "worker {COMPACTION} has no managed pool"
        )));
    }
    for worker in workers {
        let id = worker.worker_id.clone();
        builder
            .register(worker)
            .map_err(|error| StageError::wrap(format!("register {id} worker"), error))?;
    }
    Ok(())
}
