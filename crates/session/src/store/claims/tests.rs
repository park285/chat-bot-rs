use super::*;

impl Claims {
    pub(in super::super) fn claimed(&self, sid: &str) -> (bool, bool) {
        (self.in_flight.contains(sid), self.pending.contains(sid))
    }

    pub(in super::super) fn committing(&self, sid: &str) -> bool {
        self.committing.contains(sid)
    }
}
