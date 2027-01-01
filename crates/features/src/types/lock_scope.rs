use std::time::Duration;

use super::context::MessageContext;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum LockScope {
    Ask,
    Image,
    Draw,
    Summary,
    Session,
}

pub trait Locker: Sync {
    type Guard: Send + 'static;

    fn acquire_lock(
        &self,
        context: &MessageContext,
        scope: LockScope,
        ttl: Duration,
    ) -> impl Future<Output = Option<Self::Guard>> + Send;
}
