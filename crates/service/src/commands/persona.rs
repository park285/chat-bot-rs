use chatbot_features::irisreply::ReplyTransport;
use chatbot_features::persona::{DeveloperParts, PersonaId, Registry, resolve};
use chatbot_features::types::{MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_inbox::Outcome;

use crate::reply::Replies;

use super::preferences::Preferences;

pub fn display_name(stored: &str) -> &'static str {
    PersonaId::from_stored(stored)
        .unwrap_or_default()
        .display_name()
}

pub fn choice_list() -> String {
    PersonaId::ALL.map(PersonaId::display_name).join(" / ")
}

const fn policy(failure_log: &'static str) -> ReplyPolicy {
    ReplyPolicy::new(failure_log)
}

pub async fn persona_status<T: ReplyTransport + Send + Sync>(
    replies: &Replies<T>,
    preferences: &Preferences,
    meta: &mut MessageContext,
) -> bool {
    let Some(stored) = preferences.lookup(meta).await else {
        return replies
            .send_message(
                meta,
                "bot.persona.status_failed",
                "send_persona_status_failure_message_failed",
            )
            .await;
    };
    let current = display_name(&stored.persona_id);
    meta.persona_id = Some(stored.persona_id);
    let choices = choice_list();
    let message = replies.messages().get_in(
        &meta.room_id,
        "bot.persona.status",
        &[("Current", &current), ("Choices", &choices)],
    );
    replies
        .send_reply_with_policy(meta, &message, policy("send_persona_status_failed"))
        .await
}

pub async fn persona_set<T: ReplyTransport + Send + Sync>(
    replies: &Replies<T>,
    preferences: &Preferences,
    meta: &mut MessageContext,
    prompt: &str,
) -> Outcome {
    let Some(persona) = resolve(prompt) else {
        let choices = choice_list();
        let message = replies.messages().get_in(
            &meta.room_id,
            "bot.persona.unknown",
            &[("Choices", &choices)],
        );
        replies
            .send_reply_with_policy(
                meta,
                &message,
                policy("send_persona_unknown_message_failed"),
            )
            .await;
        return Outcome::Success;
    };
    if let Err(error) = preferences.set_persona(meta, persona.stored()).await {
        tracing::warn!(room = %meta.room_id, error = &error as &(dyn std::error::Error + 'static), "persona_preference_write_failed");
        replies
            .send_message(
                meta,
                "bot.persona.change_failed",
                "send_persona_change_failure_message_failed",
            )
            .await;
        return Outcome::Success;
    }
    meta.persona_id = Some(persona.stored().to_owned());
    let current = persona.display_name();
    let message = replies.messages().get_in(
        &meta.room_id,
        "bot.persona.changed",
        &[("Current", &current)],
    );
    let confirmed = replies
        .send_reply_with_policy(
            meta,
            &message,
            policy("send_persona_change_confirmation_failed"),
        )
        .await;
    if confirmed {
        Outcome::Success
    } else {
        Outcome::Failed
    }
}

pub fn developer_parts<'a>(registry: &'a Registry, meta: &MessageContext) -> &'a DeveloperParts {
    let stored = meta.persona_id.as_deref().unwrap_or_default();
    let persona = PersonaId::from_stored(stored).unwrap_or_else(|| {
        tracing::warn!(room = %meta.room_id, persona = stored, "persona_prompt_missing");
        PersonaId::Default
    });
    registry.structured_developer(persona)
}
