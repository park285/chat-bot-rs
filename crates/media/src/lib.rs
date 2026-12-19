mod broker;
mod chunk;
mod download;
mod error;
pub mod json;
pub mod longtext;
mod marker;
mod media_ref;
pub mod memberidentity;
pub mod profile;
mod source;
#[cfg(test)]
pub(crate) mod tests;

use std::time::Duration;

use chatbot_platform::offload::Offload;

pub use broker::{Assembler, BatchBudget, ChunkFetcher, Media, Reservation};
pub use download::{
    ClientError, ContentTypeError, DownloadError, DownloadLimit, IMAGE_DOWNLOAD_ALLOWED_SUFFIXES,
    IMAGE_DOWNLOAD_TIMEOUT, ImageDownloader, UrlError, VerifiedUrl, download_verified_with_client,
    image_content_type, image_http_client, is_allowed_image_host, is_public_ip, media_http_client,
    validate_image_download_url,
};
#[cfg(test)]
pub(crate) use download::{download_with_client, test_http_client, test_image_http_client};
pub use error::{FetchError, MediaError};
pub use marker::{
    CapabilityIdentity, InvalidMediaMarker, MarkerResult, attachment_declares,
    parse_direct_sources, parse_referenced_sources,
};
pub use media_ref::{InvalidMediaRef, MediaKind, MediaRef, MediaRefParts};
pub use source::{ImageSource, InvalidImageSource, validate_image_source_set};

pub const MEDIA_REF_VERSION: i64 = 1;
pub const MAX_CHUNK_BYTES: usize = 512 * 1024;
pub use chatbot_platform::mediatype::MAX_IMAGE_BYTES;
pub const MAX_FILE_BYTES: usize = 30 * 1024 * 1024;
pub const MAX_MEDIA_COUNT: usize = 10;
pub const BROKER_TIMEOUT: Duration = Duration::from_secs(30);
pub const INLINE_MEDIA_WORK_BYTES: usize = 64 << 10;

static MEDIA_WORK: Offload = Offload::new(INLINE_MEDIA_WORK_BYTES, 4);
