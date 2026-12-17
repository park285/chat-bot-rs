use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Clone, Debug, Default)]
pub struct ReplyStage(Arc<AtomicBool>);

impl ReplyStage {
    pub fn started(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub(super) fn mark_started(&self) {
        self.0.store(true, Ordering::Release);
    }
}
