use std::future::Future;

use chatbot_platform::digest::sha256_hex;
use chatbot_platform::offload::Offload;
use iris_client::{MediaChunkRequest, MediaChunkResponse};

use super::chunk::{
    Limits, ValidatedChunk, normalize_mime, supported_image_mime, valid_image_magic,
    validate_chunk_response,
};
use super::error::{FetchError, MediaError};
use super::limits::{BROKER_TIMEOUT, INLINE_MEDIA_WORK_BYTES};
use super::media_ref::MediaRef;

pub static MEDIA_WORK: Offload = Offload::new(INLINE_MEDIA_WORK_BYTES, 4);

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
        byte_limit: Option<usize>,
    ) -> Result<Media, MediaError> {
        let limits = Limits::new(media_ref.kind(), byte_limit);
        tokio::time::timeout(BROKER_TIMEOUT, self.collect(media_ref, limits))
            .await
            .map_err(|_| MediaError::Expired)?
    }

    async fn collect(&self, media_ref: &MediaRef, limits: Limits) -> Result<Media, MediaError> {
        let first = self.validated_chunk(media_ref, 0, limits).await?;
        self.collect_remaining(media_ref, first, limits).await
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
