use std::future::Future;
use std::time::Duration;

use chatbot_platform::mediatype::parse_media_type;

use crate::{
    ContentTypeError, DownloadError, DownloadLimit, IMAGE_DOWNLOAD_TIMEOUT, ImageDownloader,
};
use chatbot_features::types::ImageDownloadResult;

pub const VIDEO_MP4: &str = "video/mp4";
const OCTET_STREAM: &str = "application/octet-stream";
pub const PROFILE_MEDIA_LIMIT: DownloadLimit = DownloadLimit::DEFAULT;
pub const PROFILE_MEDIA_TIMEOUT: Duration = IMAGE_DOWNLOAD_TIMEOUT;

pub fn media_content_type(raw: &str, data: &[u8]) -> Result<String, ContentTypeError> {
    let declared = raw.trim();
    let media_type =
        parse_media_type(declared).map_err(|_| ContentTypeError(declared.to_owned()))?;
    if media_type == OCTET_STREAM
        && let Some(sniffed) = sniff(data)
    {
        return Ok(sniffed.to_owned());
    }
    if media_type.starts_with("image/") || media_type == VIDEO_MP4 {
        Ok(media_type)
    } else {
        Err(ContentTypeError(declared.to_owned()))
    }
}

const fn sniff(data: &[u8]) -> Option<&'static str> {
    match data {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [_, _, _, _, b'f', b't', b'y', b'p', _, _, _, _, ..] => Some(VIDEO_MP4),
        _ => None,
    }
}

pub trait MediaDownloader: Sync {
    type Error: std::error::Error + 'static;

    fn download_profile_media(
        &self,
        url: &str,
    ) -> impl Future<Output = Result<ImageDownloadResult, Self::Error>> + Send;
}

impl MediaDownloader for ImageDownloader {
    type Error = DownloadError<ContentTypeError>;

    async fn download_profile_media(&self, url: &str) -> Result<ImageDownloadResult, Self::Error> {
        self.download_media(url, PROFILE_MEDIA_LIMIT, media_content_type)
            .await
    }
}
