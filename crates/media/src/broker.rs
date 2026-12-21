use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};

use chatbot_platform::digest::sha256_hex;
use iris_client::{MediaChunkRequest, MediaChunkResponse};

use super::chunk::{
    Limits, ValidatedChunk, normalize_mime, supported_image_mime, valid_image_magic,
    validate_chunk_response,
};
use super::error::{FetchError, MediaError};
use super::media_ref::{MediaKind, MediaRef};
use super::{BROKER_TIMEOUT, MAX_IMAGE_BYTES, MEDIA_WORK};

pub trait ChunkFetcher: Sync {
    fn fetch_chunk(
        &self,
        request: &MediaChunkRequest,
    ) -> impl Future<Output = Result<MediaChunkResponse, FetchError>> + Send;
}

impl ChunkFetcher for iris_client::Client {
    async fn fetch_chunk(
        &self,
        request: &MediaChunkRequest,
    ) -> Result<MediaChunkResponse, FetchError> {
        self.fetch_media_chunk(request)
            .await
            .map_err(|error| Box::new(error) as FetchError)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Media {
    pub data: Vec<u8>,
    pub mime_type: String,
    pub sha256_hex: String,
    pub total: i64,
}

impl Media {
    pub fn validate_image(&self) -> Result<(), MediaError> {
        let valid = normalize_mime(&self.mime_type)
            .is_some_and(|mime| supported_image_mime(mime) && valid_image_magic(mime, &self.data));
        valid.then_some(()).ok_or(MediaError::Format)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BatchIdentity {
    message_id: String,
    source_generation_id: i64,
    raw_source_log_id: i64,
    source_log_id: i64,
    chat_id: String,
    chat_log_id: String,
    kind: MediaKind,
    media_count: usize,
}

impl From<&MediaRef> for BatchIdentity {
    fn from(media_ref: &MediaRef) -> Self {
        Self {
            message_id: media_ref.message_id().trim().to_owned(),
            source_generation_id: media_ref.source_generation_id(),
            raw_source_log_id: media_ref.raw_source_log_id(),
            source_log_id: media_ref.source_log_id(),
            chat_id: media_ref.chat_id().to_owned(),
            chat_log_id: media_ref.chat_log_id().to_owned(),
            kind: media_ref.kind(),
            media_count: media_ref.media_count(),
        }
    }
}

#[derive(Debug, Default)]
struct BudgetState {
    used: i64,
    committed: HashSet<usize>,
    reserved: HashMap<usize, i64>,
}

#[derive(Debug)]
pub struct BatchBudget {
    identity: BatchIdentity,
    state: Mutex<BudgetState>,
}

pub struct Reservation<'a> {
    budget: &'a BatchBudget,
    index: usize,
    committed: bool,
}

impl BatchBudget {
    pub fn new(media_ref: &MediaRef) -> Result<Self, MediaError> {
        if media_ref.kind() != MediaKind::MultiPhoto {
            return Err(MediaError::BudgetMismatch);
        }
        Ok(Self {
            identity: BatchIdentity::from(media_ref),
            state: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, BudgetState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn reserve(&self, media_ref: &MediaRef, total: i64) -> Result<Reservation<'_>, MediaError> {
        if self.identity != BatchIdentity::from(media_ref) {
            return Err(MediaError::BudgetMismatch);
        }
        let index = media_ref.media_index();
        let mut state = self.lock();
        if state.committed.contains(&index) || state.reserved.contains_key(&index) {
            return Err(MediaError::AlreadyConsumed);
        }
        let limit = i64::try_from(MAX_IMAGE_BYTES).unwrap_or(i64::MAX);
        if total <= 0 || total > limit - state.used {
            return Err(MediaError::TooLarge);
        }
        state.used += total;
        state.reserved.insert(index, total);
        Ok(Reservation {
            budget: self,
            index,
            committed: false,
        })
    }

    fn finish(&self, index: usize, commit: bool) {
        let mut state = self.lock();
        let Some(total) = state.reserved.remove(&index) else {
            return;
        };
        if commit {
            state.committed.insert(index);
        } else {
            state.used -= total;
        }
    }
}

impl Reservation<'_> {
    pub fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.budget.finish(self.index, self.committed);
    }
}

pub struct Assembler<F> {
    fetcher: F,
}

impl<F: ChunkFetcher> Assembler<F> {
    pub const fn new(fetcher: F) -> Self {
        Self { fetcher }
    }

    pub const fn fetcher(&self) -> &F {
        &self.fetcher
    }

    pub async fn assemble(
        &self,
        media_ref: &MediaRef,
        budget: Option<&BatchBudget>,
        byte_limit: Option<usize>,
    ) -> Result<Media, MediaError> {
        if media_ref.kind() == MediaKind::MultiPhoto && budget.is_none() {
            return Err(MediaError::BudgetMissing);
        }
        let limits = Limits::new(media_ref.kind(), byte_limit);
        tokio::time::timeout(BROKER_TIMEOUT, self.collect(media_ref, budget, limits))
            .await
            .map_err(|_| MediaError::Expired)?
    }

    async fn collect(
        &self,
        media_ref: &MediaRef,
        budget: Option<&BatchBudget>,
        limits: Limits,
    ) -> Result<Media, MediaError> {
        let first = self.validated_chunk(media_ref, 0, limits).await?;
        let reservation = if media_ref.kind() == MediaKind::MultiPhoto {
            let budget = budget.ok_or(MediaError::BudgetMissing)?;
            Some(budget.reserve(media_ref, first.metadata.total)?)
        } else {
            None
        };
        let media = self.collect_remaining(media_ref, first, limits).await?;
        if let Some(reservation) = reservation {
            reservation.commit();
        }
        Ok(media)
    }

    async fn validated_chunk(
        &self,
        media_ref: &MediaRef,
        offset: i64,
        limits: Limits,
    ) -> Result<ValidatedChunk, MediaError> {
        let request = media_ref.chunk_request(offset);
        let response = self
            .fetcher
            .fetch_chunk(&request)
            .await
            .map_err(MediaError::Fetch)?;
        validate_chunk_response(response, media_ref, &request, limits)
    }

    pub(super) async fn collect_remaining(
        &self,
        media_ref: &MediaRef,
        first: ValidatedChunk,
        limits: Limits,
    ) -> Result<Media, MediaError> {
        let ValidatedChunk {
            data,
            metadata,
            mut eof,
        } = first;
        let total = usize::try_from(metadata.total).map_err(|_| MediaError::TooLarge)?;
        let mut data = Vec::from(data);
        while !eof {
            let offset = i64::try_from(data.len()).map_err(|_| MediaError::Incomplete)?;
            let next = self.validated_chunk(media_ref, offset, limits).await?;
            if next.metadata != metadata {
                return Err(MediaError::Metadata);
            }
            if next.data.len() > data.capacity() - data.len() && data.capacity() > total / 2 {
                data.reserve_exact(total - data.len());
            }
            data.extend_from_slice(&next.data);
            eof = next.eof;
        }
        let (data, actual) = digest(data).await?;
        if actual != metadata.sha256 {
            return Err(MediaError::Integrity);
        }
        if limits.image && !valid_image_magic(&metadata.mime_type, &data) {
            return Err(MediaError::Format);
        }
        Ok(Media {
            data,
            mime_type: metadata.mime_type,
            sha256_hex: actual,
            total: metadata.total,
        })
    }
}

async fn digest(data: Vec<u8>) -> Result<(Vec<u8>, String), MediaError> {
    if MEDIA_WORK.fits_inline(data.len()) {
        let hex = sha256_hex(&data);
        return Ok((data, hex));
    }
    MEDIA_WORK
        .try_run(move || {
            let hex = sha256_hex(&data);
            (data, hex)
        })
        .await
        .map_err(|_| MediaError::Canceled)
}
