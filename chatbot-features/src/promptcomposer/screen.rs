use chatbot_platform::promptguard::{BlockingGuard, Enforcement, Source};
use chatbot_provider::ai::{Message, Role};
use chatbot_state::session::Session;

use super::ComposeError;

pub(super) async fn session_context(
    guard: &BlockingGuard,
    session: &Session,
) -> Result<Session, ComposeError> {
    let mut rejected = 0_usize;
    let mut kept = Session::default();
    if keep(guard, &session.summary, &mut rejected).await? {
        kept.summary.clone_from(&session.summary);
    }
    for turn in &session.turns {
        if keep(guard, &turn.content, &mut rejected).await? {
            kept.turns.push(turn.clone());
        }
    }
    if rejected > 0 {
        tracing::warn!(guard_rejected = rejected, "session_context_excluded");
    }
    Ok(kept)
}

async fn keep(
    guard: &BlockingGuard,
    text: &str,
    rejected: &mut usize,
) -> Result<bool, ComposeError> {
    if text.trim().is_empty() {
        return Ok(false);
    }
    let kept = guard
        .keeps_session_context(text)
        .await
        .map_err(ComposeError::Guard)?;
    if !kept {
        *rejected += 1;
    }
    Ok(kept)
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
