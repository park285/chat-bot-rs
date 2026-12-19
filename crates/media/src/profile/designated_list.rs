use std::collections::HashMap;

use super::controller::{Controller, Runtime, policy};
use super::log_ref;
use super::lookup::Lookup;
use super::render::{render_designated_list, render_designated_search};
use super::roster::RoomNames;
use chatbot_features::types::MessageContext;

impl<R: Runtime, L: Lookup> Controller<R, L> {
    fn room_designated_names(&self, meta: &MessageContext) -> Option<&RoomNames> {
        self.roster
            .designated_names(&meta.room_id)
            .filter(|names| !names.is_empty())
    }

    async fn designated_empty(&self, meta: &MessageContext) {
        self.reply_key(
            meta,
            "bot.designated.empty",
            "send_designated_empty_message_failed",
        )
        .await;
    }

    pub async fn designated_list(&self, meta: &MessageContext) {
        let Some(names) = self.room_designated_names(meta) else {
            return self.designated_empty(meta).await;
        };
        let user_ids: Vec<String> = names
            .keys()
            .map(|user_id| user_id.trim())
            .filter(|user_id| !user_id.is_empty())
            .map(str::to_owned)
            .collect();
        let current = self.current_nicknames(meta, &user_ids).await;
        let message = render_designated_list(names, &current);
        self.runtime
            .send_reply_with_policy(
                meta,
                &message,
                policy("send_designated_list_message_failed"),
            )
            .await;
    }

    pub async fn designated_search(&self, meta: &MessageContext, prompt: &str) {
        let query = prompt.trim();
        if query.is_empty() {
            return self.designated_list(meta).await;
        }
        if self.room_designated_names(meta).is_none() {
            return self.designated_empty(meta).await;
        }
        let user_ids = self.roster.reverse_lookup(&meta.room_id, query);
        if user_ids.is_empty() {
            self.reply_key(
                meta,
                "bot.designated.not_found",
                "send_designated_search_not_found_message_failed",
            )
            .await;
            return;
        }
        let current = self.current_nicknames(meta, user_ids).await;
        let message = render_designated_search(query, user_ids, &current);
        self.runtime
            .send_reply_with_policy(
                meta,
                &message,
                policy("send_designated_search_result_message_failed"),
            )
            .await;
    }

    async fn current_nicknames(
        &self,
        meta: &MessageContext,
        user_ids: &[String],
    ) -> HashMap<String, String> {
        let Some(lookup) = self.lookup.as_ref().filter(|_| !user_ids.is_empty()) else {
            return HashMap::new();
        };
        match lookup.members_by_user_id(&meta.room_id, user_ids).await {
            Ok(members) => members
                .iter()
                .map(|member| (member.user_id.trim(), member.nickname.trim()))
                .filter(|(user_id, nickname)| !user_id.is_empty() && !nickname.is_empty())
                .map(|(user_id, nickname)| (user_id.to_owned(), nickname.to_owned()))
                .collect(),
            Err(error) => {
                tracing::warn!(room = %meta.room_id, user_id = %log_ref(&meta.user_id), error = &error as &(dyn std::error::Error + 'static), "designated_list_lookup_failed");
                HashMap::new()
            }
        }
    }
}
