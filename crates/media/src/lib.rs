mod broker;
mod chunk;
mod download;
mod error;
mod limits;
pub mod longtext;
mod marker;
mod media_ref;
pub mod memberidentity;
pub mod profile;
mod source;
#[cfg(test)]
pub(crate) mod tests;

pub use broker::{Assembler, ChunkFetcher, Media};
pub use download::{
    ClientError, ContentTypeError, DownloadError, DownloadLimit, IMAGE_DOWNLOAD_ALLOWED_SUFFIXES,
    IMAGE_DOWNLOAD_TIMEOUT, ImageDownloader, UrlError, VerifiedUrl, download_verified_with_client,
    image_content_type, image_http_client, is_allowed_image_host, media_http_client,
    validate_image_download_url,
};
pub use error::{FetchError, MediaError};
pub use marker::{
    CapabilityIdentity, InvalidMediaMarker, MarkerResult, attachment_declares,
    parse_direct_sources, parse_referenced_sources,
};
pub use media_ref::{InvalidMediaRef, MediaKind, MediaRef, MediaRefParts};
pub use source::{ImageSource, InvalidImageSource, validate_image_source_set};

pub use chatbot_platform::mediatype::MAX_IMAGE_BYTES;
pub use limits::{
    BROKER_TIMEOUT, INLINE_MEDIA_WORK_BYTES, MAX_CHUNK_BYTES, MAX_FILE_BYTES, MAX_MEDIA_COUNT,
    MEDIA_REF_VERSION,
};
