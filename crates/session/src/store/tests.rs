use super::*;

impl Shared {
    pub(crate) fn claimed(&self, sid: &str) -> (bool, bool) {
        self.claims().claimed(sid)
    }

    pub(crate) fn committing(&self, sid: &str) -> bool {
        self.claims().committing(sid)
    }

    pub(crate) fn occupy(&self, sid: &str) -> Result<bool, StoreError> {
        self.claims().start(sid)
    }
}
