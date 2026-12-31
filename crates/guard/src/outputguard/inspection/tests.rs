use super::*;

impl Inspection<'_> {
    pub(in super::super) const fn spent_units(&self) -> usize {
        self.work.spent()
    }
}
