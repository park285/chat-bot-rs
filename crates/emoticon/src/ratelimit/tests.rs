use super::*;

impl RateLimiter {
    pub fn tracked(&self) -> usize {
        self.history
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .subjects
            .len()
    }
}
