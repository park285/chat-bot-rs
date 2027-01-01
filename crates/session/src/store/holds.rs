use super::Shared;
use std::sync::Arc;

pub(super) struct Claim {
    shared: Arc<Shared>,
    sid: String,
    held: bool,
}

impl Claim {
    pub(super) const fn held(shared: Arc<Shared>, sid: String) -> Self {
        Self {
            shared,
            sid,
            held: true,
        }
    }

    pub(super) fn sid(&self) -> &str {
        &self.sid
    }

    pub(super) fn take_pending(&self) -> bool {
        self.shared.claims().take_pending(&self.sid)
    }

    pub(super) fn settle(&mut self) -> bool {
        let keep = self.shared.claims().settle(&self.sid);
        self.held = keep;
        keep
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        if self.held {
            self.shared.claims().abandon(&self.sid);
        }
    }
}

pub(super) struct CommitHold {
    shared: Arc<Shared>,
    sid: String,
}

impl CommitHold {
    pub(super) fn begin(shared: Arc<Shared>, sid: &str) -> Self {
        shared.claims().begin_commit(sid);
        Self {
            shared,
            sid: sid.to_owned(),
        }
    }
}

impl Drop for CommitHold {
    fn drop(&mut self) {
        self.shared.claims().end_commit(&self.sid);
    }
}
