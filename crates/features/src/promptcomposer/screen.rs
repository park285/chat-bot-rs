use std::iter;

use chatbot_guard::promptguard::{BlockingGuard, Enforcement, Source};
use chatbot_provider::ai::{Message, Role};
use chatbot_session::Session;

use super::error::ComposeError;

pub(super) async fn session_context(
    guard: &BlockingGuard,
    session: &Session,
) -> Result<Session, ComposeError> {
    let fields: Vec<String> = iter::once(&session.summary)
        .chain(session.turns.iter().map(|turn| &turn.content))
        .filter(|text| has_text(text))
        .cloned()
        .collect();
    if fields.is_empty() {
        return Ok(Session::default());
    }
    let blocked = guard
        .blocked_fields(fields, Source::SessionContext, Enforcement::Persistent)
        .await
        .map_err(ComposeError::Guard)?;
    let rejected = blocked.iter().filter(|blocked| **blocked).count();
    if rejected > 0 {
        tracing::warn!(guard_rejected = rejected, "session_context_excluded");
    }
    let mut verdicts = blocked.into_iter();
    let mut keep = |text: &str| has_text(text) && verdicts.next() == Some(false);
    let mut kept = Session::default();
    if keep(&session.summary) {
        kept.summary.clone_from(&session.summary);
    }
    kept.turns.extend(
        session
            .turns
            .iter()
            .filter(|turn| keep(&turn.content))
            .cloned(),
    );
    Ok(kept)
}

fn has_text(text: &str) -> bool {
    !text.trim().is_empty()
}

pub(super) async fn bundle(
    guard: &BlockingGuard,
    messages: &[Message],
) -> Result<(), ComposeError> {
    let parts: Vec<String> = messages
        .iter()
        .filter(|message| matches!(message.role, Role::User | Role::Assistant))
        .map(|message| message.content.trim())
        .filter(|content| !content.is_empty())
        .map(str::to_owned)
        .collect();
    guard
        .check_parts(parts, Source::PromptBundle, Enforcement::Interactive)
        .await
        .map(drop)
        .map_err(ComposeError::Guard)
}
