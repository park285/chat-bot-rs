use std::sync::Arc;

use crate::ai::Message;
use crate::bot::service::offload::{Canceled, Offload};
use crate::prompt::{GenerationProtection, ProtectionError};

static GUARD_WORK: Offload = Offload::new(0, 4);

pub async fn protect(messages: &[Message]) -> Result<Arc<GenerationProtection>, ProtectionError> {
    let messages = messages.to_vec();
    match GUARD_WORK
        .try_run(move || GenerationProtection::from_messages(&messages).map(Arc::new))
        .await
    {
        Ok(result) => result,
        Err(Canceled) => Err(ProtectionError::Canceled),
    }
}

pub async fn check<T, F>(protection: &Arc<GenerationProtection>, work: F) -> Result<T, Canceled>
where
    T: Send + 'static,
    F: FnOnce(&GenerationProtection) -> T + Send + 'static,
{
    let protection = Arc::clone(protection);
    GUARD_WORK.try_run(move || work(&protection)).await
}
