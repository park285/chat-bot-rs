use std::num::NonZeroUsize;
use std::time::SystemTime;

use chatbot_features::mentions::targets_with_prompt_names;
use chatbot_features::types::{IncomingMentionTarget, MessageContext};
use chatbot_media::profile::{HistoryEntry, Lookup, display_nickname, latest_nickname, log_ref};
use chatbot_platform::errorchain::Chain;
use chatbot_state::storage::statedb::unix_ms;
use iris_client::{MemberInfo, RoomEventRecord};

use super::analytics::{Analytics, EventPage};
use super::controller::{Controller, Runtime};
use super::events::{EVENT_PAGE_LIMIT, KstDay, MAX_TOTAL_EVENTS, Tally};
use super::failure::{Failure, StatsError, redacted};
use super::render::{ChatStatsReport, render_chat_stats};
use super::scope::chat_id;

pub const NICKNAME_HISTORY_LIMIT: NonZeroUsize = match NonZeroUsize::new(50) {
    Some(limit) => limit,
    None => panic!("nickname history limit is positive"),
};

const USAGE: &str = "사용법: !채팅 @닉네임";
const INVALID_MENTION: &str = "멘션 대상의 userId를 확인할 수 없습니다.";
const TARGET_ROLE: &str = "target";

enum Next {
    Before(i64),
    Done,
    Capped(i64),
    Truncated,
}

struct EventScan {
    user_id: i64,
    today: KstDay,
    seen: usize,
    tally: Tally,
}

impl EventScan {
    fn absorb(&mut self, mut page: Vec<RoomEventRecord>, before: i64) -> Result<Next, StatsError> {
        page.truncate(EVENT_PAGE_LIMIT);
        let full = page.len() == EVENT_PAGE_LIMIT;
        page.retain(|record| record.id > 0 && (before == 0 || record.id < before));
        if !page.is_sorted_by(|newer, older| newer.id > older.id) {
            page.sort_unstable_by_key(|record| std::cmp::Reverse(record.id));
            page.dedup_by_key(|record| record.id);
        }
        let take = page.len().min(MAX_TOTAL_EVENTS - self.seen);
        let Some(last) = page[..take].last() else {
            return Ok(Next::Done);
        };
        for record in &page[..take] {
            self.tally
                .record(record, self.user_id, self.today)
                .map_err(StatsError::MissingTime)?;
        }
        self.seen += take;
        if take < page.len() {
            return Ok(Next::Truncated);
        }
        if !full {
            return Ok(Next::Done);
        }
        if self.seen == MAX_TOTAL_EVENTS {
            return Ok(Next::Capped(last.id));
        }
        Ok(Next::Before(last.id))
    }
}

fn resolved_member_nickname(members: &[MemberInfo], user_id: i64) -> String {
    let target = user_id.to_string();
    let unresolved = format!("user:{target}");
    members
        .iter()
        .filter(|member| member.user_id == user_id)
        .filter_map(|member| member.nickname.as_deref())
        .map(str::trim)
        .find(|nickname| !nickname.is_empty() && *nickname != target && *nickname != unresolved)
        .unwrap_or_default()
        .to_owned()
}

fn first_visible(candidates: [&str; 2]) -> Option<String> {
    candidates
        .into_iter()
        .map(display_nickname)
        .find(|visible| !visible.is_empty())
}

impl<R: Runtime, A: Analytics, L: Lookup> Controller<R, A, L> {
    pub async fn handle_chat_stats(&self, meta: &MessageContext, prompt: &str) {
        let Some(target) = targets_with_prompt_names(prompt, &meta.mentions)
            .into_iter()
            .next()
        else {
            self.reply(meta, USAGE, "send_chat_stats_usage_failed")
                .await;
            return;
        };
        let Some(room) = chat_id(&meta.room_id) else {
            return self.fail(meta, Failure::InvalidRoomId).await;
        };
        let Some(user) = chat_id(&target.user_id) else {
            self.reply(
                meta,
                INVALID_MENTION,
                "send_chat_stats_invalid_mention_failed",
            )
            .await;
            return;
        };
        match self.chat_stats_report(meta, room, user, &target).await {
            Ok(report) => {
                self.reply(
                    meta,
                    &render_chat_stats(&report),
                    "send_chat_stats_reply_failed",
                )
                .await;
            }
            Err(error) => self.fail(meta, Failure::Stats(error)).await,
        }
    }

    async fn chat_stats_report(
        &self,
        meta: &MessageContext,
        room: i64,
        user: i64,
        target: &IncomingMentionTarget,
    ) -> Result<ChatStatsReport, StatsError> {
        let (tally, truncated) = self.scan_events(room, user).await?;
        let history = self.nickname_history(meta, &target.user_id).await;
        let nickname = match display_nickname(&target.nickname) {
            visible if !visible.is_empty() => visible,
            _ => {
                let member = self.member_nickname(meta, room, user).await;
                first_visible([&member, latest_nickname(&history)])
                    .unwrap_or_else(|| format!("user:{}", target.user_id.trim()))
            }
        };
        Ok(ChatStatsReport {
            nickname,
            tally,
            history,
            truncated,
        })
    }

    pub(super) async fn scan_events(
        &self,
        room: i64,
        user: i64,
    ) -> Result<(Tally, bool), StatsError> {
        let mut scan = EventScan {
            user_id: user,
            today: KstDay::of_unix_ms(unix_ms(SystemTime::now())),
            seen: 0,
            tally: Tally::default(),
        };
        let mut before = 0;
        loop {
            let page = self
                .event_page(EventPage {
                    chat_id: room,
                    user_id: user,
                    limit: EVENT_PAGE_LIMIT,
                    before,
                })
                .await?;
            match scan.absorb(page, before)? {
                Next::Before(next) => before = next,
                Next::Done => return Ok((scan.tally, false)),
                Next::Truncated => return Ok((scan.tally, true)),
                Next::Capped(oldest) => {
                    let older = self.has_older(room, user, oldest).await;
                    return Ok((scan.tally, older));
                }
            }
        }
    }

    async fn event_page(&self, page: EventPage) -> Result<Vec<RoomEventRecord>, StatsError> {
        let before = page.before;
        self.sources
            .analytics
            .user_events_before(page)
            .await
            .map_err(|source| StatsError::Page {
                before,
                source: Box::new(source),
            })
    }

    async fn has_older(&self, room: i64, user: i64, oldest: i64) -> bool {
        let probe = EventPage {
            chat_id: room,
            user_id: user,
            limit: 1,
            before: oldest,
        };
        match self.sources.analytics.user_events_before(probe).await {
            Ok(page) => page
                .iter()
                .any(|record| record.id > 0 && record.id < oldest),
            Err(error) => {
                let error = redacted(&format!(
                    "check room events before cap {oldest}: {error}",
                    error = Chain(&error)
                ));
                tracing::warn!(room_id = %room, user_id = %log_ref(&user.to_string()), user_id_role = TARGET_ROLE, %error, "chat_stats_truncation_check_failed");
                true
            }
        }
    }

    async fn nickname_history(&self, meta: &MessageContext, user_id: &str) -> Vec<HistoryEntry> {
        let Some(lookup) = &self.sources.history else {
            return Vec::new();
        };
        match lookup
            .nickname_history(&meta.room_id, user_id, NICKNAME_HISTORY_LIMIT)
            .await
        {
            Ok(mut history) => {
                history.truncate(NICKNAME_HISTORY_LIMIT.get());
                history
            }
            Err(error) => {
                let error = redacted(&format!(
                    "list profile nickname history: {error}",
                    error = Chain(&error)
                ));
                tracing::warn!(room = %meta.room_id, user_id = %log_ref(user_id), %error, "chat_stats_nickname_history_lookup_failed");
                Vec::new()
            }
        }
    }

    async fn member_nickname(&self, meta: &MessageContext, room: i64, user: i64) -> String {
        match self.sources.analytics.members(room).await {
            Ok(members) => resolved_member_nickname(&members, user),
            Err(error) => {
                let error = redacted(&Chain(&error));
                tracing::warn!(room = %meta.room_id, user_id = %log_ref(&user.to_string()), user_id_role = TARGET_ROLE, %error, "chat_stats_member_lookup_failed");
                String::new()
            }
        }
    }
}
