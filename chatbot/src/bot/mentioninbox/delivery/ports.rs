use std::future::Future;
use std::time::SystemTime;

use crate::bot::irisreply::{DeliveryError, DeliveryOutcome, ReplyTransport, Sender, TextReply};
use crate::bot::mentioninbox::{Claim, Digest, Error, Item, SendFailure, StateRepository};

pub trait Store: Sync {
    fn claim_locks(&self) -> super::ClaimLocks {
        super::ClaimLocks::default()
    }

    fn load_active_claim(
        &self,
        room_id: &str,
        target_user_id: &str,
    ) -> impl Future<Output = Result<Option<Claim>, Error>> + Send;

    fn list_claim_items(
        &self,
        claim_id: &str,
    ) -> impl Future<Output = Result<Vec<Item>, Error>> + Send;

    fn prepare_claim(
        &self,
        claim_id: &str,
        digest: Digest,
    ) -> impl Future<Output = Result<Claim, Error>> + Send;

    fn record_delivery_start(
        &self,
        claim_id: &str,
        started_at: SystemTime,
    ) -> impl Future<Output = Result<bool, Error>> + Send;

    fn complete_claim(
        &self,
        claim_id: &str,
        completed_at: SystemTime,
    ) -> impl Future<Output = Result<(), Error>> + Send;

    fn fail_claim(
        &self,
        claim_id: &str,
        failed_at: SystemTime,
    ) -> impl Future<Output = Result<(), Error>> + Send;

    fn record_send_failure(
        &self,
        claim_id: &str,
        failed_at: SystemTime,
    ) -> impl Future<Output = Result<Option<SendFailure>, Error>> + Send;
}

impl Store for StateRepository {
    fn claim_locks(&self) -> super::ClaimLocks {
        self.locks.clone()
    }

    async fn load_active_claim(
        &self,
        room_id: &str,
        target_user_id: &str,
    ) -> Result<Option<Claim>, Error> {
        Self::load_active_claim(self, room_id, target_user_id).await
    }

    async fn list_claim_items(&self, claim_id: &str) -> Result<Vec<Item>, Error> {
        Self::list_claim_items(self, claim_id).await
    }

    async fn prepare_claim(&self, claim_id: &str, digest: Digest) -> Result<Claim, Error> {
        Self::prepare_claim(self, claim_id, digest).await
    }

    async fn record_delivery_start(
        &self,
        claim_id: &str,
        started_at: SystemTime,
    ) -> Result<bool, Error> {
        Self::record_delivery_start(self, claim_id, started_at).await
    }

    async fn complete_claim(&self, claim_id: &str, completed_at: SystemTime) -> Result<(), Error> {
        Self::complete_claim(self, claim_id, completed_at).await
    }

    async fn fail_claim(&self, claim_id: &str, failed_at: SystemTime) -> Result<(), Error> {
        Self::fail_claim(self, claim_id, failed_at).await
    }

    async fn record_send_failure(
        &self,
        claim_id: &str,
        failed_at: SystemTime,
    ) -> Result<Option<SendFailure>, Error> {
        Self::record_send_failure(self, claim_id, failed_at).await
    }
}

pub trait DigestSender: Sync {
    fn send_digest(
        &self,
        reply: &TextReply,
    ) -> impl Future<Output = Result<DeliveryOutcome, DeliveryError>> + Send;
}

impl<T: ReplyTransport> DigestSender for Sender<T> {
    async fn send_digest(&self, reply: &TextReply) -> Result<DeliveryOutcome, DeliveryError> {
        self.send_text(reply, None).await
    }
}
