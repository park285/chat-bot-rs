use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};

use chatbot_platform::digest::sha256_hex;
use iris_client::{MediaChunkRequest, MediaChunkResponse};

use super::chunk::{
    ChunkMetadata, Limits, normalize_mime, supported_image_mime, valid_image_magic,
    validate_chunk_response,
};
use super::error::{FetchError, MediaError};
use super::media_ref::{MediaKind, MediaRef};
use super::{BROKER_TIMEOUT, MAX_CHUNK_BYTES, MAX_IMAGE_BYTES, MEDIA_WORK};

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

struct Assembly<'b> {
    data: Vec<u8>,
    offset: i64,
    declared: Option<ChunkMetadata>,
    reservation: Option<Reservation<'b>>,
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
        let mut assembly = Assembly {
            data: Vec::new(),
            offset: 0,
            declared: None,
            reservation: None,
        };
        loop {
            let request = media_ref.chunk_request(assembly.offset);
            let response = self
                .fetcher
                .fetch_chunk(&request)
                .await
                .map_err(MediaError::Fetch)?;
            let chunk = validate_chunk_response(response, media_ref, &request, limits).await?;
            let eof = chunk.metadata.eof;
            assembly.observe(media_ref, budget, chunk.metadata)?;
            if assembly.append(&chunk.data, &request, eof)? {
                return assembly.finalize(limits.image).await;
            }
        }
    }
}

impl<'b> Assembly<'b> {
    fn observe(
        &mut self,
        media_ref: &MediaRef,
        budget: Option<&'b BatchBudget>,
        metadata: ChunkMetadata,
    ) -> Result<(), MediaError> {
        if let Some(declared) = &self.declared {
            return if declared.same_media(&metadata) {
                Ok(())
            } else {
                Err(MediaError::Metadata)
            };
        }
        if media_ref.kind() == MediaKind::MultiPhoto {
            let budget = budget.ok_or(MediaError::BudgetMissing)?;
            self.reservation = Some(budget.reserve(media_ref, metadata.total)?);
        }
        let capacity = usize::try_from(metadata.total)
            .map_or(MAX_CHUNK_BYTES, |total| total.min(MAX_CHUNK_BYTES));
        self.data = Vec::with_capacity(capacity);
        self.declared = Some(metadata);
        Ok(())
    }

    fn declared_total(&self) -> i64 {
        self.declared.as_ref().map_or(0, |declared| declared.total)
    }

    fn append(
        &mut self,
        decoded: &[u8],
        request: &MediaChunkRequest,
        eof: bool,
    ) -> Result<bool, MediaError> {
        let total = self.declared_total();
        let length = i64::try_from(decoded.len()).unwrap_or(i64::MAX);
        if length > request.length() || self.offset > total - length {
            return Err(MediaError::Incomplete);
        }
        self.data.extend_from_slice(decoded);
        self.offset += length;
        let complete = self.offset == total;
        match (eof, complete) {
            (true, true) => Ok(true),
            (false, false) if self.offset < total => Ok(false),
            _ => Err(MediaError::Incomplete),
        }
    }

    async fn finalize(self, image: bool) -> Result<Media, MediaError> {
        let declared = self.declared.ok_or(MediaError::Incomplete)?;
        let (data, actual) = digest(self.data).await?;
        if actual != declared.sha256 {
            return Err(MediaError::Integrity);
        }
        if image && !valid_image_magic(&declared.mime_type, &data) {
            return Err(MediaError::Format);
        }
        if let Some(reservation) = self.reservation {
            reservation.commit();
        }
        Ok(Media {
            data,
            mime_type: declared.mime_type,
            sha256_hex: actual,
            total: declared.total,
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
