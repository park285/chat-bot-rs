mod error;
mod prefix;
mod screen;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use chatbot_platform::promptguard::BlockingGuard;
use chatbot_provider::ai::{Message, Role};
use chatbot_state::prompt::{ContextTitle, Store};
use chatbot_state::session::{Session, context_messages_for_persona};
use time::OffsetDateTime;

pub use error::{ComposeError, SetupError};

use crate::persona::{PersonaId, Registry};
use crate::types::{date_only, in_kst};

const TIME_CONTEXT: &str = "bot.structured.time_context";
const TIME_VARIABLE: &str = "currentTime";
const SESSION_MEMORY: ContextTitle = ContextTitle::new("session memory");

pub struct Composer {
    prompts: Arc<Store>,
    prefix: Vec<Message>,
    personas: Registry,
    guard: BlockingGuard,
    clock: fn() -> SystemTime,
}

impl Composer {
    pub fn new(
        prompts: Arc<Store>,
        personas: &Store,
        skill_developer: &str,
        guard: BlockingGuard,
    ) -> Result<Self, SetupError> {
        let prefix = prefix::load(&prompts, personas, skill_developer)?;
        prompts
            .require_variables(TIME_CONTEXT, &[TIME_VARIABLE])
            .map_err(SetupError::Prompt)?;
        Ok(Self {
            prompts,
            prefix: prefix.messages,
            personas: prefix.personas,
            guard,
            clock: SystemTime::now,
        })
    }

    #[must_use]
    pub const fn with_clock(mut self, clock: fn() -> SystemTime) -> Self {
        self.clock = clock;
        self
    }

    pub async fn compose(
        &self,
        persona: PersonaId,
        session: &Session,
        prompt: &str,
    ) -> Result<Vec<Message>, ComposeError> {
        let session = screen::session_context(&self.guard, session).await?;
        let identity = &self.personas.structured_developer(persona).identity;
        let mut messages = self.prefix.clone();
        messages.push(Message::new(Role::Developer, identity.clone()).cached());
        messages.extend(session_messages(&session, persona));
        messages.push(Message::new(Role::User, self.time_context()?));
        messages.push(Message::new(Role::User, prompt.trim()));
        screen::bundle(&self.guard, &messages).await?;
        Ok(messages)
    }

    fn time_context(&self) -> Result<String, ComposeError> {
        let now = kst_minutes((self.clock)()).ok_or(ComposeError::Clock)?;
        self.prompts
            .render(TIME_CONTEXT, &[(TIME_VARIABLE, &now)])
            .map(|rendered| rendered.trim().to_owned())
            .map_err(ComposeError::Template)
    }
}

fn session_messages(session: &Session, persona: PersonaId) -> Vec<Message> {
    let mut messages = context_messages_for_persona(session, SESSION_MEMORY, persona.config_key());
    if let Some(last) = messages
        .iter_mut()
        .rev()
        .find(|message| message.role != Role::Assistant)
    {
        last.cache_breakpoint = true;
    }
    messages
}

fn kst_minutes(at: SystemTime) -> Option<String> {
    let seconds = i64::try_from(at.duration_since(UNIX_EPOCH).ok()?.as_secs()).ok()?;
    let local = in_kst(OffsetDateTime::from_unix_timestamp(seconds).ok()?)?;
    Some(format!(
        "{} {:02}:{:02}",
        date_only(local.date()),
        local.hour(),
        local.minute()
    ))
}
