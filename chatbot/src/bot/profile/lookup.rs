mod iris;

use std::error::Error as StdError;
use std::future::Future;
use std::num::NonZeroUsize;

use thiserror::Error;

pub use iris::{IrisLookup, RoomDirectory};

use super::history::{HistoryEntry, Member, NicknameMatch};

pub type BoxError = Box<dyn StdError + Send + Sync>;

#[derive(Debug, Error)]
pub enum LookupError {
    #[error("room id is not a decimal chat id")]
    InvalidRoomId,
    #[error("target user id is not a decimal user id")]
    InvalidUserId,
    #[error("profile image not found")]
    ImageNotFound,
    #[error("nickname history search did not complete")]
    SearchIncomplete,
    #[error("{0}")]
    Iris(&'static str, #[source] BoxError),
}

impl LookupError {
    pub fn iris(action: &'static str) -> impl FnOnce(BoxError) -> Self {
        move |source| Self::Iris(action, source)
    }
}

pub trait Lookup: Sync {
    fn profile_image(
        &self,
        room_id: &str,
        user_id: &str,
    ) -> impl Future<Output = Result<String, LookupError>> + Send;

    fn members(
        &self,
        room_id: &str,
    ) -> impl Future<Output = Result<Vec<Member>, LookupError>> + Send;

    fn members_by_user_id(
        &self,
        room_id: &str,
        user_ids: &[String],
    ) -> impl Future<Output = Result<Vec<Member>, LookupError>> + Send;

    fn nickname_history(
        &self,
        room_id: &str,
        user_id: &str,
        limit: NonZeroUsize,
    ) -> impl Future<Output = Result<Vec<HistoryEntry>, LookupError>> + Send;

    fn search_nickname_exact(
        &self,
        room_id: &str,
        nickname: &str,
    ) -> impl Future<Output = Result<Vec<NicknameMatch>, LookupError>> + Send;
}
