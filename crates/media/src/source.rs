use serde::{Serialize, Serializer};
use thiserror::Error;

use super::MAX_MEDIA_COUNT;
use super::json;
use super::media_ref::MediaRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("invalid image source")]
pub struct InvalidImageSource;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageSource {
    Url(String),
    Capability(MediaRef),
}

impl ImageSource {
    pub fn url(raw: &str) -> Result<Self, InvalidImageSource> {
        let url = raw.trim();
        if url.is_empty() {
            return Err(InvalidImageSource);
        }
        Ok(Self::Url(url.to_owned()))
    }

    pub fn parse(text: &str) -> Result<Self, InvalidImageSource> {
        let members = json::object_members(text).map_err(|_| InvalidImageSource)?;
        if !members
            .iter()
            .all(|(name, _)| matches!(name.as_ref(), "url" | "mediaRef"))
        {
            return Err(InvalidImageSource);
        }
        let url = json::field(&members, "url", json::decode_string).ok_or(InvalidImageSource)?;
        let media_ref = json::member(&members, "mediaRef")
            .map(MediaRef::parse)
            .transpose()
            .map_err(|_| InvalidImageSource)?;
        match (url.trim(), media_ref) {
            (url, None) if !url.is_empty() => Ok(Self::Url(url.to_owned())),
            ("", Some(media_ref)) => Ok(Self::Capability(media_ref)),
            _ => Err(InvalidImageSource),
        }
    }

    pub const fn capability(media_ref: MediaRef) -> Self {
        Self::Capability(media_ref)
    }

    pub fn as_url(&self) -> Option<&str> {
        match self {
            Self::Url(url) => Some(url),
            Self::Capability(_) => None,
        }
    }

    pub const fn media_ref(&self) -> Option<&MediaRef> {
        match self {
            Self::Url(_) => None,
            Self::Capability(media_ref) => Some(media_ref),
        }
    }
}

pub fn validate_image_source_set(sources: &[ImageSource]) -> Result<(), InvalidImageSource> {
    let first = match sources {
        [first, ..] if sources.len() <= MAX_MEDIA_COUNT => first,
        _ => return Err(InvalidImageSource),
    };
    let Some(first) = first.media_ref() else {
        return sources
            .iter()
            .all(|source| source.media_ref().is_none())
            .then_some(())
            .ok_or(InvalidImageSource);
    };
    let batch_complete = sources.len() == first.media_count()
        && sources.iter().enumerate().all(|(index, source)| {
            source.media_ref().is_some_and(|media_ref| {
                media_ref.media_index() == index && first.same_batch(media_ref)
            })
        });
    batch_complete.then_some(()).ok_or(InvalidImageSource)
}

#[derive(Serialize)]
struct SourceOut<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<&'a str>,
    #[serde(rename = "mediaRef", skip_serializing_if = "Option::is_none")]
    media_ref: Option<&'a MediaRef>,
}

impl Serialize for ImageSource {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        SourceOut {
            url: self.as_url(),
            media_ref: self.media_ref(),
        }
        .serialize(serializer)
    }
}
