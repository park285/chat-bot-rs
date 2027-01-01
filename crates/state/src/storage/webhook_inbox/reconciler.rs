use std::collections::BTreeMap;

use iris_client::webhook::BoxError;

use crate::storage::statedb::Tx;

pub trait RecoveryReconciler: Send + Sync {
    fn reconcile_inbox_draws(
        &self,
        tx: &Tx<'_>,
        message_ids: &[String],
    ) -> Result<DrawEvidence, BoxError>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrawEvidence {
    pub states: BTreeMap<String, String>,
    pub blocked: Vec<String>,
}
