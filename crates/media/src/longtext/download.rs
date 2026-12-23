use chatbot_features::types::ImageDownloadResult;
use chatbot_platform::mediatype::parse_media_type;
use reqwest::Client;

use super::payload::Attachment;
use super::{LongTextError, MAX_BYTES};
#[cfg(test)]
use crate::download_with_client;
use crate::{DownloadError, DownloadLimit, VerifiedUrl, download_verified_with_client};

const ORIGIN: &str = "https://dn-m.talk.kakao.com";
const MAX_PATH_BYTES: usize = 1024;
const TEXT_SUFFIX: &str = ".txt";
const CONTENT_TYPE: &str = "longtext/plain";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContentInvalid;

impl std::fmt::Display for ContentInvalid {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        LongTextError::Content.fmt(formatter)
    }
}

impl std::error::Error for ContentInvalid {}

const fn allowed_path_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '-' | '_')
}

fn clean_rooted(path: &str) -> bool {
    path.strip_prefix('/').is_some_and(|rest| {
        rest.split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
    })
}

pub fn attachment_url(metadata: &Attachment) -> Result<String, LongTextError> {
    let path = metadata.path.as_str();
    let sized = usize::try_from(metadata.size).is_ok_and(|size| (1..=MAX_BYTES).contains(&size));
    let valid = sized
        && path.len() <= MAX_PATH_BYTES
        && clean_rooted(path)
        && path.ends_with(TEXT_SUFFIX)
        && path.chars().all(allowed_path_char);
    if valid {
        Ok(format!("{ORIGIN}{path}"))
    } else {
        Err(LongTextError::Attachment)
    }
}

pub fn validate_content(
    raw_content_type: &str,
    body: &[u8],
    size: i64,
    preview: &str,
) -> Result<String, ContentInvalid> {
    let content_type = parse_media_type(raw_content_type).map_err(|_| ContentInvalid)?;
    let sized = i64::try_from(body.len()).is_ok_and(|length| length == size);
    let text = std::str::from_utf8(body).map_err(|_| ContentInvalid)?;
    let complete = content_type == CONTENT_TYPE
        && sized
        && !body.contains(&0)
        && text.len() > preview.len()
        && text.starts_with(preview.trim());
    if complete {
        Ok(content_type)
    } else {
        Err(ContentInvalid)
    }
}

fn verified_text(
    downloaded: Result<ImageDownloadResult, DownloadError<ContentInvalid>>,
) -> Result<String, LongTextError> {
    match downloaded {
        Ok(result) => String::from_utf8(result.data.into()).map_err(|_| LongTextError::Content),
        Err(DownloadError::ContentType(ContentInvalid)) => Err(LongTextError::Content),
        Err(error) => Err(LongTextError::Download(Some(Box::new(error)))),
    }
}

pub async fn fetch_verified_text(
    client: &Client,
    endpoint: VerifiedUrl,
    metadata: &Attachment,
    preview: &str,
) -> Result<String, LongTextError> {
    let downloaded = download_verified_with_client(
        client,
        endpoint,
        DownloadLimit::new(MAX_BYTES),
        |raw, body| validate_content(raw, body, metadata.size, preview),
    )
    .await;
    verified_text(downloaded)
}

#[cfg(test)]
pub async fn fetch_text(
    client: &Client,
    endpoint: &str,
    metadata: &Attachment,
    preview: &str,
) -> Result<String, LongTextError> {
    let downloaded = download_with_client(
        client,
        endpoint,
        DownloadLimit::new(MAX_BYTES),
        |raw, body| validate_content(raw, body, metadata.size, preview),
    )
    .await;
    verified_text(downloaded)
}
