use super::*;

impl Store {
    #[must_use]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    pub fn flights_len(&self) -> usize {
        self.flights.len()
    }
}
