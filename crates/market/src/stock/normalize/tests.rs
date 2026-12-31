use super::*;

impl Key {
    pub(in super::super) fn factors(&self) -> &[Range<usize>] {
        &self.factors
    }
}
