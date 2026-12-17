use std::any::Any;
use std::sync::Arc;

use tokio::task::JoinError;

use super::shared::Shared;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Loop {
    Consumer,
    Maintenance,
    Sampler,
}

impl Loop {
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Consumer => "webhook_inbox_consumer",
            Self::Maintenance => "webhook_inbox_maintenance",
            Self::Sampler => "webhook_inbox_queue_sampler",
        }
    }

    const fn required(self) -> bool {
        !matches!(self, Self::Sampler)
    }
}

pub(super) fn spawn<F>(shared: &Arc<Shared>, task: Loop, future: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let handle = tokio::spawn(future);
    let owner = Arc::clone(shared);
    shared
        .tasks
        .spawn(async move { owner.exited(task, handle.await) });
}

impl Shared {
    fn exited(&self, task: Loop, exit: Result<(), JoinError>) {
        if let Err(error) = exit
            && error.is_panic()
        {
            tracing::error!(
                task = task.name(),
                panic = %panic_message(error.into_panic()),
                "task_panic_recovered"
            );
        }
        if task.required() && !self.loops.is_cancelled() {
            self.fail(task.name());
        }
    }
}

pub fn panic_message(payload: Box<dyn Any + Send>) -> String {
    match payload.downcast::<String>() {
        Ok(message) => *message,
        Err(payload) => payload.downcast_ref::<&'static str>().map_or_else(
            || "Box<dyn Any>".to_owned(),
            |message| (*message).to_owned(),
        ),
    }
}
