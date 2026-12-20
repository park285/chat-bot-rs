mod bounds;
mod controller;
mod fallback;
mod golden;
mod privacy;
mod projection;
mod who;

use std::collections::HashMap;
use std::future::{Future, pending, ready};
use std::io;
use std::num::NonZeroUsize;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use chatbot_session::messages::Catalog;
use chatbot_state::testsupport::logs::Logs;
use iris_client::{MemberInfo, MemberListResponse, NicknameHistorySearchResponse, RoomEventRecord};

use super::{
    Controller, HistoryEntry, Lookup, LookupError, MediaDownloader, Member, NicknameMatch,
    RoomDirectory, Roster,
};
use chatbot_features::types::{
    ImageDownloadResult, ImageReplyCommand, MessageContext, PolicyReplier, ReplyPolicy,
};

const ROOM: &str = "100";
const TEMPLATES: &str = "bot:
  profile:
    usage: profile usage
    unavailable: profile unavailable
    not_found: profile not found
    lookup_failed: profile lookup failed
    download_failed: profile download failed
    image_send_failed: profile image send failed
  who:
    usage: who usage
    unavailable: who unavailable
    not_found: who not found
    lookup_failed: who lookup failed
  nicksearch:
    usage: nicksearch usage
    unavailable: nicksearch unavailable
    not_found: nicksearch not found
    lookup_failed: nicksearch lookup failed
";

fn guard<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

type Requests = Arc<Mutex<Vec<Vec<String>>>>;

#[derive(Default)]
struct Directory {
    members: Vec<MemberInfo>,
    records: Vec<RoomEventRecord>,
    search: NicknameHistorySearchResponse,
    requests: Requests,
    history_pair: Option<tokio::sync::Notify>,
    fail_user: Option<i64>,
}

impl Directory {
    fn record(&self, request: &[&str]) {
        let request = request.iter().map(|part| (*part).to_owned()).collect();
        guard(&self.requests).push(request);
    }

    fn members(&self) -> MemberListResponse {
        let mut response = MemberListResponse::default();
        response.members = self.members.clone();
        response
    }
}

impl RoomDirectory for Directory {
    type Error = io::Error;

    fn members(
        &self,
        chat_id: i64,
    ) -> impl Future<Output = Result<MemberListResponse, Self::Error>> + Send {
        self.record(&["members", &chat_id.to_string()]);
        ready(Ok(Self::members(self)))
    }

    fn members_refreshing_profile(
        &self,
        chat_id: i64,
        user_id: i64,
    ) -> impl Future<Output = Result<MemberListResponse, Self::Error>> + Send {
        self.record(&["refresh", &chat_id.to_string(), &user_id.to_string()]);
        ready(Ok(Self::members(self)))
    }

    async fn latest_nickname_events(
        &self,
        chat_id: i64,
        user_id: i64,
        limit: u64,
    ) -> Result<Vec<RoomEventRecord>, Self::Error> {
        let (chat, user, limit) = (chat_id.to_string(), user_id.to_string(), limit.to_string());
        self.record(&["events", &chat, &user, "member_nickname_updated", &limit]);
        if self.fail_user == Some(user_id) {
            return Err(io::Error::other("history unavailable"));
        }
        if let Some(pair) = &self.history_pair {
            match user_id {
                5 => pair.notified().await,
                6 => pair.notify_one(),
                _ => {}
            }
        }
        Ok(self.records.clone())
    }

    fn search_nickname_exact(
        &self,
        chat_id: i64,
        nickname: &str,
        limit: u64,
    ) -> impl Future<Output = Result<NicknameHistorySearchResponse, Self::Error>> + Send {
        self.record(&["search", &chat_id.to_string(), nickname, &limit.to_string()]);
        ready(Ok(self.search.clone()))
    }
}

#[derive(Clone, Copy)]
enum Media {
    Hang,
    Bytes(usize),
}

#[derive(Default)]
struct Sent {
    replies: Vec<String>,
    downloads: Vec<String>,
    images: usize,
}

struct Replies {
    media: Media,
    refuses: bool,
    image_outcome: chatbot_inbox::Outcome,
    sent: Mutex<Sent>,
}

impl Replies {
    fn replies(&self) -> Vec<String> {
        guard(&self.sent).replies.clone()
    }

    fn images(&self) -> usize {
        guard(&self.sent).images
    }

    fn downloads(&self) -> Vec<String> {
        guard(&self.sent).downloads.clone()
    }
}

impl PolicyReplier for Replies {
    fn send_reply_with_policy(
        &self,
        _: &MessageContext,
        message: &str,
        _: ReplyPolicy,
    ) -> impl Future<Output = bool> + Send {
        guard(&self.sent).replies.push(message.to_owned());
        ready(!self.refuses)
    }
}

impl super::Runtime for Replies {
    fn send_profile_image(
        &self,
        _: &MessageContext,
        _: ImageReplyCommand,
    ) -> impl Future<Output = chatbot_inbox::Outcome> + Send {
        guard(&self.sent).images += 1;
        ready(self.image_outcome)
    }
}

impl MediaDownloader for Replies {
    type Error = io::Error;

    fn download_profile_media(
        &self,
        url: &str,
    ) -> impl Future<Output = Result<ImageDownloadResult, Self::Error>> + Send {
        guard(&self.sent).downloads.push(url.to_owned());
        let media = self.media;
        async move {
            match media {
                Media::Hang => pending().await,
                Media::Bytes(length) => Ok(ImageDownloadResult {
                    data: vec![0; length].into(),
                    mime_type: "image/png".to_owned(),
                }),
            }
        }
    }
}

#[derive(Default)]
struct Canned {
    members: Vec<Member>,
    image_url: Option<String>,
}

fn unavailable(action: &'static str) -> LookupError {
    LookupError::Iris(action, "iris unavailable".into())
}

impl Lookup for Canned {
    fn profile_image(
        &self,
        _: &str,
        _: &str,
    ) -> impl Future<Output = Result<String, LookupError>> + Send {
        let url = self.image_url.clone();
        ready(url.ok_or_else(|| unavailable("get members with profile refresh")))
    }

    fn members(&self, _: &str) -> impl Future<Output = Result<Vec<Member>, LookupError>> + Send {
        ready(Ok(self.members.clone()))
    }

    fn members_by_user_id(
        &self,
        _: &str,
        _: &[String],
    ) -> impl Future<Output = Result<Vec<Member>, LookupError>> + Send {
        ready(Ok(self.members.clone()))
    }

    fn nickname_history(
        &self,
        _: &str,
        _: &str,
        _: NonZeroUsize,
    ) -> impl Future<Output = Result<Vec<HistoryEntry>, LookupError>> + Send {
        ready(Err(unavailable("get latest bounded user nickname events")))
    }

    fn search_nickname_exact(
        &self,
        _: &str,
        _: &str,
    ) -> impl Future<Output = Result<Vec<NicknameMatch>, LookupError>> + Send {
        ready(Err(unavailable("search nickname history exact")))
    }
}

fn controller(media: Media, lookup: Canned) -> Controller<Replies, Canned> {
    let runtime = Replies {
        media,
        refuses: false,
        image_outcome: chatbot_inbox::Outcome::Success,
        sent: Mutex::default(),
    };
    let roster = Roster::new(HashMap::new(), HashMap::new());
    let catalog = Catalog::from_yaml(TEMPLATES).expect("templates");
    Controller::new(runtime, Some(lookup), Arc::new(roster), Arc::new(catalog))
}
