use std::sync::Arc;

use chatbot_platform::offload::{Canceled, Offload};
use chatbot_provider::ai::Message;
use chatbot_session::prompt::{GenerationProtection, ProtectionError};

static GUARD_WORK: Offload = Offload::new(4 << 10, 4);

pub async fn protect(messages: &[Message]) -> Result<Arc<GenerationProtection>, ProtectionError> {
    let total_bytes = messages.iter().map(|message| message.content.len()).sum();
    if GUARD_WORK.fits_inline(total_bytes) {
        return GenerationProtection::from_messages(messages).map(Arc::new);
    }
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
