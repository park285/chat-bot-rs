use std::future::Future;

use chatbot_features::types::{event_cursor, event_limit};
use iris_client::{
    Client, MemberInfo, QueryMemberStatsRequest, QueryRecentMessagesRequest, RecentMessage,
    RoomEventRecord, RoomEventsQuery, StatsResponse,
};

pub trait Analytics: Sync {
    type Error: std::error::Error + Send + Sync + 'static;

    fn recent_messages(
        &self,
        request: &QueryRecentMessagesRequest,
    ) -> impl Future<Output = Result<Vec<RecentMessage>, Self::Error>> + Send;

    fn member_stats(
        &self,
        request: &QueryMemberStatsRequest,
    ) -> impl Future<Output = Result<StatsResponse, Self::Error>> + Send;

    fn members(
        &self,
        chat_id: i64,
    ) -> impl Future<Output = Result<Vec<MemberInfo>, Self::Error>> + Send;

    fn user_events_before(
        &self,
        page: EventPage,
    ) -> impl Future<Output = Result<Vec<RoomEventRecord>, Self::Error>> + Send;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EventPage {
    pub chat_id: i64,
    pub user_id: i64,
    pub limit: usize,
    pub before: i64,
}

impl EventPage {
    pub fn query(self) -> RoomEventsQuery {
        RoomEventsQuery {
            chat_id: self.chat_id,
            user_id: Some(self.user_id),
            event_type: None,
            limit: event_limit(u64::try_from(self.limit).unwrap_or(u64::MAX)),
            after: None,
            before: event_cursor(self.before),
            descending: true,
        }
    }
}

impl Analytics for Client {
    type Error = iris_client::Error;

    async fn recent_messages(
        &self,
        request: &QueryRecentMessagesRequest,
    ) -> Result<Vec<RecentMessage>, Self::Error> {
        self.query_recent_messages(request)
            .await
            .map(|response| response.messages)
    }

    async fn member_stats(
        &self,
        request: &QueryMemberStatsRequest,
    ) -> Result<StatsResponse, Self::Error> {
        self.query_member_stats(request).await
    }

    async fn members(&self, chat_id: i64) -> Result<Vec<MemberInfo>, Self::Error> {
        self.get_members(chat_id)
            .await
            .map(|response| response.members)
    }

    async fn user_events_before(
        &self,
        page: EventPage,
    ) -> Result<Vec<RoomEventRecord>, Self::Error> {
        self.get_room_events(&page.query()).await
    }
}
