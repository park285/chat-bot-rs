use super::*;

impl DispatchGate {
    pub(in super::super) fn waiters(&self) -> usize {
        self.window.receiver_count()
    }
}
