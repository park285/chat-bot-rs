use super::*;

impl Work {
    pub(in super::super) const fn spent(&self) -> usize {
        self.spent.get()
    }
}
