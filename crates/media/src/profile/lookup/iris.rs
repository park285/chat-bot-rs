use std::collections::HashSet;
use std::future::Future;
use std::num::NonZeroUsize;

use iris_client::{
    Client, EVENT_TYPE_MEMBER_NICKNAME_UPDATED, MemberInfo, MemberListResponse,
    NicknameHistorySearchResponse, RoomEventRecord, RoomEventsQuery,
};

use super::{BoxError, Lookup, LookupError};
use crate::profile::history::{HistoryEntry, Member, NicknameMatch, sort_history, sort_matches};
use crate::profile::projection::{NicknameProjection, ProjectionStore, SearchSnapshot};
use crate::profile::roster::MAX_HISTORY_LIMIT;
use chatbot_features::types::event_limit;

pub const EXACT_SEARCH_LIMIT: usize = 50;

pub trait RoomDirectory: Sync {
    type Error: Into<BoxError>;

    fn members(
        &self,
        chat_id: i64,
    ) -> impl Future<Output = Result<MemberListResponse, Self::Error>> + Send;

    fn members_refreshing_profile(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> impl Future<Output = Result<MemberListResponse, Self::Error>> + Send;

    fn latest_nickname_events(
        &self,
        chat_id: i64,
        user_id: i64,
        limit: u64,
    ) -> impl Future<Output = Result<Vec<RoomEventRecord>, Self::Error>> + Send;

    fn search_nickname_exact(
        &self,
        chat_id: i64,
        name: &str,
        limit: u64,
    ) -> impl Future<Output = Result<NicknameHistorySearchResponse, Self::Error>> + Send;
}

impl RoomDirectory for Client {
    type Error = iris_client::Error;

    async fn members(&self, chat_id: i64) -> Result<MemberListResponse, Self::Error> {
        self.get_members(chat_id).await
    }

    async fn members_refreshing_profile(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> Result<MemberListResponse, Self::Error> {
        self.get_members_with_profile_refresh(chat_id, user_id)
            .await
    }

    async fn latest_nickname_events(
        &self,
        chat_id: i64,
        user_id: i64,
        limit: u64,
    ) -> Result<Vec<RoomEventRecord>, Self::Error> {
        self.get_room_events(&RoomEventsQuery {
            chat_id,
            user_id: Some(user_id),
            event_type: Some(EVENT_TYPE_MEMBER_NICKNAME_UPDATED.to_owned()),
            limit: event_limit(limit),
            after: None,
            before: None,
            descending: true,
        })
        .await
    }

    async fn search_nickname_exact(
        &self,
        chat_id: i64,
        name: &str,
        limit: u64,
    ) -> Result<NicknameHistorySearchResponse, Self::Error> {
        self.search_nickname_history_exact(chat_id, name, event_limit(limit))
            .await
    }
}

pub struct IrisLookup<C, P = NicknameProjection> {
    client: C,
    projection: Option<P>,
}

impl<C> IrisLookup<C> {
    pub const fn new(client: C) -> Self {
        Self {
            client,
            projection: None,
        }
    }
}

impl<C, P> IrisLookup<C, P> {
    pub const fn with_projection(client: C, projection: P) -> Self {
        Self {
            client,
            projection: Some(projection),
        }
    }
}

fn chat_id(room_id: &str) -> Result<i64, LookupError> {
    room_id
        .trim()
        .parse()
        .map_err(|_| LookupError::InvalidRoomId)
}

fn iris_error<E: Into<BoxError>>(action: &'static str) -> impl FnOnce(E) -> LookupError {
    move |source| LookupError::Iris(action, source.into())
}

fn member(info: &MemberInfo) -> Member {
    Member {
        user_id: info.user_id.to_string(),
        nickname: info.nickname.as_deref().map_or("", str::trim).to_owned(),
    }
}

fn wire_limit(limit: usize) -> u64 {
    u64::try_from(limit).unwrap_or(u64::MAX)
}

fn snapshot(query: &str, response: &NicknameHistorySearchResponse) -> SearchSnapshot {
    let mut truncated = response.truncated;
    let mut matches = Vec::new();
    for found in response.matches.iter().filter(|found| found.user_id > 0) {
        if matches.len() == EXACT_SEARCH_LIMIT {
            truncated = true;
            break;
        }
        matches.push(NicknameMatch::from_search(found));
    }
    sort_matches(&mut matches);
    SearchSnapshot {
        complete: !truncated,
        durable_head: response.durable_head_source_log_id,
        query: query.to_owned(),
        matches,
    }
}

impl<C: RoomDirectory, P: ProjectionStore> IrisLookup<C, P> {
    async fn projected(&self, room_id: &str, target: &str) -> Option<Vec<NicknameMatch>> {
        match self.projection.as_ref()?.lookup(room_id, target).await {
            Ok(found) => found.filter(|results| !results.is_empty()),
            Err(error) => {
                tracing::warn!(room = %room_id, error = &error as &(dyn std::error::Error + 'static), "nickname_projection_lookup_failed");
                None
            }
        }
    }

    async fn known_absent(&self, room_id: &str, target: &str) -> bool {
        let Some(projection) = self.projection.as_ref() else {
            return false;
        };
        projection
            .negative_lookup(room_id, target)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(room = %room_id, error = &error as &(dyn std::error::Error + 'static), "nickname_projection_negative_lookup_failed");
                false
            })
    }

    async fn write_through(&self, room_id: &str, snapshot: SearchSnapshot) {
        let Some(projection) = self.projection.as_ref() else {
            return;
        };
        if let Err(error) = projection.write_through(room_id, snapshot).await {
            tracing::warn!(room = %room_id, error = &error as &(dyn std::error::Error + 'static), "nickname_projection_write_through_failed");
        }
    }

    async fn search_iris(&self, chat_id: i64, target: &str) -> Result<SearchSnapshot, LookupError> {
        let response = self
            .client
            .search_nickname_exact(chat_id, target, wire_limit(EXACT_SEARCH_LIMIT))
            .await
            .map_err(iris_error("search nickname history exact"))?;
        if !response.complete {
            return Err(LookupError::SearchIncomplete);
        }
        Ok(snapshot(target, &response))
    }
}

impl<C: RoomDirectory, P: ProjectionStore> Lookup for IrisLookup<C, P> {
    async fn profile_image(&self, room_id: &str, user_id: &str) -> Result<String, LookupError> {
        let chat_id = chat_id(room_id)?;
        let target = user_id.trim();
        let target_id = target
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .ok_or(LookupError::ImageNotFound)?;
        let members = self
            .client
            .members_refreshing_profile(chat_id, target_id)
            .await
            .map_err(iris_error("get members with profile refresh"))?;
        members
            .members
            .iter()
            .find(|member| member.user_id.to_string() == target)
            .and_then(|member| member.profile_image_url.as_deref())
            .map(str::trim)
            .filter(|url| !url.is_empty())
            .map(str::to_owned)
            .ok_or(LookupError::ImageNotFound)
    }

    async fn members(&self, room_id: &str) -> Result<Vec<Member>, LookupError> {
        let chat_id = chat_id(room_id)?;
        let members = self
            .client
            .members(chat_id)
            .await
            .map_err(iris_error("get room members"))?;
        Ok(members.members.iter().map(member).collect())
    }

    async fn members_by_user_id(
        &self,
        room_id: &str,
        user_ids: &[String],
    ) -> Result<Vec<Member>, LookupError> {
        let chat_id = chat_id(room_id)?;
        if user_ids.iter().all(|id| id.trim().is_empty()) {
            return Ok(Vec::new());
        }
        let targets: HashSet<_> = user_ids
            .iter()
            .map(|id| id.trim())
            .filter_map(|id| {
                id.parse::<i64>()
                    .ok()
                    .filter(|value| value.to_string() == id)
            })
            .collect();
        let members = self
            .client
            .members(chat_id)
            .await
            .map_err(iris_error("get room members"))?;
        Ok(members
            .members
            .iter()
            .filter(|info| targets.contains(&info.user_id))
            .map(member)
            .collect())
    }

    async fn nickname_history(
        &self,
        room_id: &str,
        user_id: &str,
        limit: NonZeroUsize,
    ) -> Result<Vec<HistoryEntry>, LookupError> {
        let chat_id = chat_id(room_id)?;
        let target: i64 = user_id
            .trim()
            .parse()
            .map_err(|_| LookupError::InvalidUserId)?;
        let limit = limit.min(MAX_HISTORY_LIMIT).get();
        let records = self
            .client
            .latest_nickname_events(chat_id, target, wire_limit(limit))
            .await
            .map_err(iris_error("get latest bounded user nickname events"))?;
        let mut history: Vec<HistoryEntry> = records
            .iter()
            .filter_map(HistoryEntry::from_room_event)
            .filter_map(|(owner, entry)| (owner == target).then_some(entry))
            .collect();
        sort_history(&mut history);
        history.truncate(limit);
        Ok(history)
    }

    async fn search_nickname_exact(
        &self,
        room_id: &str,
        nickname: &str,
    ) -> Result<Vec<NicknameMatch>, LookupError> {
        let chat_id = chat_id(room_id)?;
        let target = nickname.trim();
        if target.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(results) = self.projected(room_id, target).await {
            return Ok(results);
        }
        if self.known_absent(room_id, target).await {
            return Ok(Vec::new());
        }
        let snapshot = self.search_iris(chat_id, target).await?;
        let results = snapshot.matches.clone();
        self.write_through(room_id, snapshot).await;
        Ok(results)
    }
}
