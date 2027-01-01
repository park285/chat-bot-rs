mod commands;
mod controller;
mod delete;
mod error;
mod list;
mod planning;
mod publication;
mod resolve;
mod runtime;
mod target;
mod transaction;

#[cfg(test)]
mod tests;

use std::time::Duration;

use chatbot_features::types::MessageContext;

pub use controller::{Controller, Limits, Stores};
pub use error::Error;
use publication::owner;
pub use publication::submission;
pub use runtime::Runtime;
pub use transaction::{PruneLimits, PrunePlan, PrunePolicy, prune_sessions};

pub const COMMAND_LOCK_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_COUNT_KEY: &str = "bot.session.errors.max_count";

fn with_session(context: &MessageContext, session_id: &str) -> MessageContext {
    MessageContext {
        active_session_id: session_id.to_owned(),
        ..context.clone()
    }
}
