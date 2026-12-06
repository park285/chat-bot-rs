mod download;
mod payload;
#[cfg(test)]
mod tests;

use std::fmt;
use std::future::Future;
use std::time::Duration;

use iris_client::{RoomEventRecord, RoomEventsQuery};
use reqwest::Client;
use reqwest::redirect::Policy;
use tokio::time::{Instant, timeout_at};

use self::download::{attachment_url, fetch_verified_text};
use self::payload::{Attachment, SourceIdentity, SourcePayload};
use crate::bot::media::{ClientError, FetchError, VerifiedUrl, media_http_client};
use crate::bot::types::IncomingMessage;

pub const PREVIEW_UNITS: usize = 3999;
pub const MAX_BYTES: usize = 256 << 10;
pub const RESOLVE_TIMEOUT: Duration = Duration::from_secs(15);
const TEXT_MESSAGE_TYPE: &str = "1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LongTextError {
    Source,
    Attachment,
    Download,
    Content,
}

impl fmt::Display for LongTextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Source => "long text source unavailable or mismatched",
            Self::Attachment => "long text attachment invalid",
            Self::Download => "long text download failed",
            Self::Content => "long text content invalid or incomplete",
        })
    }
}

impl std::error::Error for LongTextError {}

pub trait EventReader: Sync {
    fn room_events(
        &self,
        query: &RoomEventsQuery,
    ) -> impl Future<Output = Result<Vec<RoomEventRecord>, FetchError>> + Send;
}

impl EventReader for iris_client::Client {
    async fn room_events(
        &self,
        query: &RoomEventsQuery,
    ) -> Result<Vec<RoomEventRecord>, FetchError> {
        self.get_room_events(query)
            .await
            .map_err(|error| Box::new(error) as FetchError)
    }
}

pub fn is_candidate(message: &IncomingMessage) -> bool {
    message.message_type == TEXT_MESSAGE_TYPE
        && message
            .text
            .chars()
            .scan(0, |units, ch| {
                *units += ch.len_utf16();
                Some(*units)
            })
            .any(|units| units >= PREVIEW_UNITS)
}

pub fn longtext_http_client() -> Result<Client, ClientError> {
    media_http_client(Policy::none())
}

pub struct Resolver<E> {
    events: E,
    client: Client,
}

impl<E: EventReader> Resolver<E> {
    pub fn new(events: E) -> Result<Self, ClientError> {
        longtext_http_client().map(|client| Self { events, client })
    }

    pub async fn resolve(&self, message: &IncomingMessage) -> Result<String, LongTextError> {
        let deadline = Instant::now() + RESOLVE_TIMEOUT;
        let Some(metadata) = self.sliced_attachment(message, deadline).await? else {
            return Ok(message.text.clone());
        };
        let endpoint = attachment_url(&metadata)?;
        let verified = VerifiedUrl::parse(&endpoint).map_err(|_| LongTextError::Attachment)?;
        let fetched = fetch_verified_text(&self.client, verified, &metadata, &message.text);
        timeout_at(deadline, fetched)
            .await
            .unwrap_or(Err(LongTextError::Download))
    }

    async fn sliced_attachment(
        &self,
        message: &IncomingMessage,
        deadline: Instant,
    ) -> Result<Option<Attachment>, LongTextError> {
        let payload = self.source(message, deadline).await?;
        if payload.attachment.trim().is_empty() {
            return Ok(None);
        }
        let metadata = Attachment::parse(&payload.attachment).ok_or(LongTextError::Attachment)?;
        Ok(metadata.sliced.then_some(metadata))
    }

    async fn source(
        &self,
        message: &IncomingMessage,
        deadline: Instant,
    ) -> Result<SourcePayload, LongTextError> {
        let identity = SourceIdentity::from_message(message).ok_or(LongTextError::Source)?;
        let lookup = timeout_at(deadline, self.events.room_events(&identity.query())).await;
        match lookup {
            Ok(Ok(events)) => match events.as_slice() {
                [event] => identity.bind(event, message).ok_or(LongTextError::Source),
                _ => Err(LongTextError::Source),
            },
            _ => Err(LongTextError::Source),
        }
    }
}
