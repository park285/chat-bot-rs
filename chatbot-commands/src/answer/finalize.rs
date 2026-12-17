use chatbot_features::persona::PersonaId;
use chatbot_features::usage::{StoredReply, Tokens};
use chatbot_platform::observability::Event;
use chatbot_provider::ai::TokenUsage;
use chatbot_state::session::Exchange;
use tokio::time::Instant;

use super::memory::Memory;
use super::{Controller, Question, Runtime};

fn stored_usage(tokens: Tokens) -> TokenUsage {
    let column = |value: u64| i64::try_from(value).unwrap_or(i64::MAX);
    TokenUsage {
        input: column(tokens.input),
        output: column(tokens.output),
        total: column(tokens.total),
        cached_input: column(tokens.cached_input),
        reasoning_output: column(tokens.reasoning_output),
        ..TokenUsage::default()
    }
}

impl<R: Runtime, M: Memory> Controller<R, M> {
    pub(super) async fn finalize_reply(
        &self,
        question: Question<'_>,
        stored: &StoredReply,
    ) -> bool {
        let context = question.context;
        let reply = &stored.reply;
        let Some(answer) = reply.content.answer() else {
            return true;
        };
        let persona = if answer.persona.is_empty() {
            PersonaId::from_stored(context.persona_id.as_deref().unwrap_or_default())
                .unwrap_or_default()
                .config_key()
        } else {
            PersonaId::from_config_key(&answer.persona)
                .unwrap_or_default()
                .config_key()
        };
        let exchange = Exchange {
            session_id: &answer.active_session_id,
            room_id: &reply.room_id,
            user_id: &reply.user_id,
            idempotency_key: reply.canonical_message_id.trim(),
            prompt: question.prompt,
            answer: &answer.storage_text,
            usage: stored_usage(answer.tokens),
            model: &answer.model,
            persona: Some(persona),
        };
        if self.commit(&exchange, context.inbox_claim.as_ref()).await {
            stage!(info, context, question.kind, "session_applied");
            return true;
        }
        self.parts.metrics.count(Event::BotSessionAppendFailure);
        false
    }

    async fn commit(
        &self,
        exchange: &Exchange<'_>,
        claim: Option<&std::sync::Arc<chatbot_state::storage::webhook_inbox::EffectClaim>>,
    ) -> bool {
        if exchange.idempotency_key.is_empty() {
            tracing::warn!(reason = "missing idempotency key", "session_append_failed");
            return false;
        }
        let deadline = Instant::now() + self.settings.append_timeout;
        let pending = async {
            match claim {
                Some(claim) => {
                    self.parts
                        .memory
                        .apply_claimed_turn(exchange, deadline, claim.clone())
                        .await
                }
                None => self.parts.memory.apply_turn(exchange, deadline).await,
            }
        };
        match tokio::time::timeout_at(deadline, pending).await {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "session_append_failed"
                );
                false
            }
            Err(_) => {
                tracing::warn!(reason = "deadline exceeded", "session_append_failed");
                false
            }
        }
    }
}
