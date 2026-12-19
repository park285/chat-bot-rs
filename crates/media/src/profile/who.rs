use std::collections::HashMap;
use std::fmt;

use super::controller::{Controller, Runtime, mention_targets, policy};
use super::history::{Member, NicknameMatch};
use super::log_ref;
use super::lookup::{Lookup, LookupError};
use super::render::render_who_messages;
use chatbot_features::types::{IncomingMentionTarget, MessageContext};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WhoStage {
    Members,
    History,
}

impl WhoStage {
    const fn failure_log(self) -> &'static str {
        match self {
            Self::Members => "send_who_member_lookup_failure_message_failed",
            Self::History => "send_who_history_lookup_failure_message_failed",
        }
    }
}

impl fmt::Display for WhoStage {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Members => "members",
            Self::History => "history",
        })
    }
}

#[derive(Default)]
struct Mentioned {
    user_ids: Vec<String>,
    fallback: HashMap<String, String>,
}

impl Mentioned {
    fn collect(targets: &[IncomingMentionTarget]) -> Self {
        let mut mentioned = Self::default();
        for target in targets {
            let user_id = target.user_id.trim();
            if user_id.is_empty() {
                continue;
            }
            mentioned.user_ids.push(user_id.to_owned());
            let nickname = target.nickname.trim();
            if !nickname.is_empty() {
                mentioned
                    .fallback
                    .insert(user_id.to_owned(), nickname.to_owned());
            }
        }
        mentioned
    }

    fn resolve(&self, members: &[Member]) -> Vec<Member> {
        let by_id: HashMap<&str, &str> = members
            .iter()
            .map(|member| (member.user_id.trim(), member.nickname.trim()))
            .filter(|(user_id, _)| !user_id.is_empty())
            .collect();
        self.user_ids
            .iter()
            .filter_map(|user_id| {
                let nickname = match *by_id.get(user_id.as_str())? {
                    "" => self.fallback.get(user_id).map_or("", String::as_str),
                    nickname => nickname,
                };
                Some(Member {
                    user_id: user_id.clone(),
                    nickname: nickname.to_owned(),
                })
            })
            .collect()
    }
}

impl<R: Runtime, L: Lookup> Controller<R, L> {
    pub async fn who_usage(&self, meta: &MessageContext) {
        self.reply_key(meta, "bot.who.usage", "send_who_usage_message_failed")
            .await;
    }

    pub async fn who(&self, meta: &MessageContext, prompt: &str) {
        let targets = mention_targets(meta, prompt);
        if targets.is_empty() {
            return self.who_usage(meta).await;
        }
        let Some(lookup) = self.lookup.as_ref() else {
            self.reply_key(
                meta,
                "bot.who.unavailable",
                "send_who_unavailable_message_failed",
            )
            .await;
            return;
        };
        let Some(members) = self.who_members(lookup, meta, &targets).await else {
            return;
        };
        let Some(results) = self.who_histories(lookup, meta, &members).await else {
            return;
        };
        let designated = self.roster.designated_names(&meta.room_id);
        for message in render_who_messages(&results, designated) {
            let sent = self
                .runtime
                .send_reply_with_policy(
                    meta,
                    &message,
                    policy("send_who_nickname_history_message_failed"),
                )
                .await;
            if !sent {
                return;
            }
        }
    }

    async fn who_members(
        &self,
        lookup: &L,
        meta: &MessageContext,
        targets: &[IncomingMentionTarget],
    ) -> Option<Vec<Member>> {
        let mentioned = Mentioned::collect(targets);
        let members = match lookup
            .members_by_user_id(&meta.room_id, &mentioned.user_ids)
            .await
        {
            Ok(members) => members,
            Err(error) => {
                self.who_failed(meta, WhoStage::Members, &error).await;
                return None;
            }
        };
        let resolved = mentioned.resolve(&members);
        if resolved.is_empty() {
            self.reply_key(
                meta,
                "bot.who.not_found",
                "send_who_not_found_message_failed",
            )
            .await;
            return None;
        }
        Some(resolved)
    }

    async fn who_histories(
        &self,
        lookup: &L,
        meta: &MessageContext,
        members: &[Member],
    ) -> Option<Vec<NicknameMatch>> {
        let mut results = Vec::with_capacity(members.len());
        for member in members {
            let limit = self.roster.history_limit(&meta.room_id, &member.user_id);
            match lookup
                .nickname_history(&meta.room_id, &member.user_id, limit)
                .await
            {
                Ok(history) => results.push(NicknameMatch {
                    user_id: member.user_id.clone(),
                    nickname: member.nickname.trim().to_owned(),
                    history,
                }),
                Err(error) => {
                    self.who_failed(meta, WhoStage::History, &error).await;
                    return None;
                }
            }
        }
        Some(results)
    }

    async fn who_failed(&self, meta: &MessageContext, stage: WhoStage, error: &LookupError) {
        tracing::warn!(room = %meta.room_id, user_id = %log_ref(&meta.user_id), chat_log_id = %meta.chat_log_id, %stage, error = error as &(dyn std::error::Error + 'static), "who_nickname_history_lookup_failed");
        self.reply_key(meta, "bot.who.lookup_failed", stage.failure_log())
            .await;
    }
}
