use iris_client::webhook::{Admission, BoxError, Message};
use thiserror::Error;
use tokio_util::bytes::Bytes;
use workercontract::AdmissionResult;

use super::shared::{Shared, deadline_after};
use chatbot_state::storage::webhook_inbox::{AdmitError, Admitted};

#[derive(Debug, Error)]
pub enum AdmitFailure {
    #[error("durable webhook admission unavailable: {0}")]
    Unavailable(String),
    #[error("durable webhook admission stopped: shutting down")]
    Stopped,
    #[error("durable webhook admission")]
    Store(#[source] AdmitError),
}

impl Shared {
    pub(super) async fn admit(
        &self,
        message: &Message,
        body: &Bytes,
    ) -> Result<Admission, BoxError> {
        if let Some(failure) = self.failure.get() {
            return Err(self.reject(AdmitFailure::Unavailable(failure.clone())));
        }
        if self.loops.is_cancelled() {
            return Err(self.reject(AdmitFailure::Stopped));
        }
        let deadline = deadline_after(self.settings.admit_timeout);
        match self.repo.admit(message, body, deadline).await {
            Ok(Admitted::Accepted) => {
                self.totals.record_admission(AdmissionResult::Accepted);
                self.wake.notify_one();
                Ok(Admission::Accepted)
            }
            Ok(Admitted::Duplicate) => {
                self.totals.record_admission(AdmissionResult::Duplicate);
                Ok(Admission::AlreadyAdmitted)
            }
            Err(error) => {
                self.totals.record_admission(error.result());
                Err(Box::new(AdmitFailure::Store(error)))
            }
        }
    }

    fn reject(&self, failure: AdmitFailure) -> BoxError {
        self.totals.record_admission(AdmissionResult::Rejected);
        Box::new(failure)
    }
}
