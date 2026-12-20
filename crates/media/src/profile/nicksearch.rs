use std::collections::HashMap;

use super::controller::{Controller, Runtime, policy};
use super::history::{Member, NicknameMatch};
use super::log_ref;
use super::lookup::{Lookup, LookupError};
use super::render::{
    NickSearchMatch, NickSearchSource, render_nick_search, sort_nick_search_matches,
};
use chatbot_features::types::MessageContext;

#[derive(Default)]
struct Collected {
    matches: Vec<NickSearchMatch>,
    positions: HashMap<String, usize>,
}

impl Collected {
    fn add(&mut self, user_id: &str, source: NickSearchSource) -> Option<&mut NickSearchMatch> {
        let user_id = user_id.trim();
        if user_id.is_empty() {
            return None;
        }
        let position = *self.positions.entry(user_id.to_owned()).or_insert_with(|| {
            self.matches.push(NickSearchMatch {
                user_id: user_id.to_owned(),
                ..NickSearchMatch::default()
            });
            self.matches.len() - 1
        });
        let matched = &mut self.matches[position];
        if !matched.sources.contains(&source) {
            matched.sources.push(source);
        }
        Some(matched)
    }

    fn add_current(&mut self, members: &[Member], query: &str) -> HashMap<String, String> {
        let mut nick_by_id = HashMap::with_capacity(members.len());
        for member in members {
            let user_id = member.user_id.trim();
            if user_id.is_empty() {
                continue;
            }
            let nickname = member.nickname.trim();
            nick_by_id.insert(user_id.to_owned(), nickname.to_owned());
            if nickname == query
                && let Some(matched) = self.add(user_id, NickSearchSource::Current)
            {
                nickname.clone_into(&mut matched.current_nick);
            }
        }
        nick_by_id
    }

    fn add_past(&mut self, results: Vec<NicknameMatch>) {
        for result in results {
            if let Some(matched) = self.add(&result.user_id, NickSearchSource::Past) {
                matched.history = result.history;
            }
        }
    }

    fn finish(mut self, nick_by_id: &HashMap<String, String>) -> Vec<NickSearchMatch> {
        for matched in &mut self.matches {
            if !matched.current_nick.trim().is_empty() {
                continue;
            }
            matched.current_nick = match nick_by_id.get(&matched.user_id).map(|nick| nick.trim()) {
                Some(nickname) if !nickname.is_empty() => nickname.to_owned(),
                _ => matched
                    .history
                    .first()
                    .map_or_else(String::new, |latest| latest.new_nickname.trim().to_owned()),
            };
        }
        sort_nick_search_matches(&mut self.matches);
        self.matches
    }
}

impl<R: Runtime, L: Lookup> Controller<R, L> {
    pub async fn nick_search_usage(&self, meta: &MessageContext) {
        self.reply_key(
            meta,
            "bot.nicksearch.usage",
            "send_nicksearch_usage_message_failed",
        )
        .await;
    }

    pub async fn nick_search(&self, meta: &MessageContext, prompt: &str) {
        let query = prompt.trim();
        if query.is_empty() {
            return self.nick_search_usage(meta).await;
        }
        let Some(lookup) = self.lookup.as_ref() else {
            self.reply_key(
                meta,
                "bot.nicksearch.unavailable",
                "send_nicksearch_unavailable_message_failed",
            )
            .await;
            return;
        };
        let Some(matches) = self.collect_nick_search(lookup, meta, query).await else {
            return;
        };
        if matches.is_empty() {
            self.reply_key(
                meta,
                "bot.nicksearch.not_found",
                "send_nicksearch_not_found_message_failed",
            )
            .await;
            return;
        }
        let message =
            render_nick_search(query, &matches, self.roster.designated_names(&meta.room_id));
        self.runtime
            .send_reply_with_policy(
                meta,
                &message,
                policy("send_nicksearch_result_message_failed"),
            )
            .await;
    }

    async fn collect_nick_search(
        &self,
        lookup: &L,
        meta: &MessageContext,
        query: &str,
    ) -> Option<Vec<NickSearchMatch>> {
        let mut collected = Collected::default();
        for user_id in self.roster.reverse_lookup(&meta.room_id, query) {
            collected.add(user_id, NickSearchSource::Designated);
        }
        let members = match lookup.members(&meta.room_id).await {
            Ok(members) => members,
            Err(error) => {
                self.nick_search_failed(
                    meta,
                    &error,
                    "send_nicksearch_member_lookup_failure_message_failed",
                )
                .await;
                return None;
            }
        };
        let nick_by_id = collected.add_current(&members, query);
        match lookup.search_nickname_exact(&meta.room_id, query).await {
            Ok(results) => collected.add_past(results),
            Err(error) => {
                self.nick_search_failed(
                    meta,
                    &error,
                    "send_nicksearch_past_lookup_failure_message_failed",
                )
                .await;
                return None;
            }
        }
        Some(collected.finish(&nick_by_id))
    }

    async fn nick_search_failed(
        &self,
        meta: &MessageContext,
        error: &LookupError,
        failure_log: &'static str,
    ) {
        tracing::warn!(room = %meta.room_id, user_id = %log_ref(&meta.user_id), chat_log_id = %meta.chat_log_id, error = error as &(dyn std::error::Error + 'static), "nick_search_lookup_failed");
        self.reply_key(meta, "bot.nicksearch.lookup_failed", failure_log)
            .await;
    }
}
