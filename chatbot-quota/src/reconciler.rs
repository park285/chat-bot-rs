use chatbot_state::storage::statedb::Tx;
use chatbot_state::storage::webhook_inbox::{BoxError, DrawEvidence, RecoveryReconciler};

use super::ledger::{expire_draws, read_inbox_draws};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InboxDrawReconciler;

impl RecoveryReconciler for InboxDrawReconciler {
    fn reconcile_inbox_draws(
        &self,
        tx: &Tx<'_>,
        message_ids: &[String],
    ) -> Result<DrawEvidence, BoxError> {
        let evidence = read_inbox_draws(tx, message_ids)?;
        let settled: Vec<String> = evidence.states.keys().cloned().collect();
        expire_draws(tx, &settled)?;
        Ok(evidence)
    }
}
