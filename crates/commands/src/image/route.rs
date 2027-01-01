use chatbot_draw::Base;
use chatbot_emoticon::parse::Command;
use chatbot_features::types::MessageContext;
use chatbot_inbox::Processing;
use chatbot_media::{ImageSource, InvalidImageSource, MAX_MEDIA_COUNT, validate_image_source_set};

use super::notice::{
    DOWNLOAD_FAILED, DRAW_REFERENCE_UNAVAILABLE, IMAGE_REFERENCE_UNAVAILABLE, MULTIPLE_REFERENCES,
    Notice,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Intent<'a> {
    Question(&'a str),
    Draw(&'a str),
}

impl<'a> Intent<'a> {
    pub fn of(command: &Command<'a>) -> Option<Self> {
        let intent = match *command {
            Command::Ask(prompt) | Command::AskImage(prompt) => Self::Question(prompt),
            Command::DrawImage(prompt) => Self::Draw(prompt),
            _ => return None,
        };
        (!intent.prompt().trim().is_empty()).then_some(intent)
    }

    pub const fn prompt(self) -> &'a str {
        match self {
            Self::Question(prompt) | Self::Draw(prompt) => prompt,
        }
    }

    const fn reference_unavailable(self) -> Notice {
        match self {
            Self::Question(_) => IMAGE_REFERENCE_UNAVAILABLE,
            Self::Draw(_) => DRAW_REFERENCE_UNAVAILABLE,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Incoming<'a> {
    pub processing: &'a Processing,
    pub context: &'a MessageContext,
    pub command: &'a Command<'a>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin<'a> {
    Attached(&'a [ImageSource]),
    Referenced {
        sources: &'a [ImageSource],
        thread: bool,
    },
    Unavailable {
        message_type: &'a str,
        attachment_present: bool,
    },
    Observed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sources(Vec<ImageSource>);

impl Sources {
    pub fn new(sources: &[ImageSource]) -> Result<Self, InvalidImageSource> {
        validate_image_source_set(sources)?;
        Ok(Self(sources.to_vec()))
    }

    pub(super) fn from_vec(sources: Vec<ImageSource>) -> Result<Self, InvalidImageSource> {
        validate_image_source_set(&sources)?;
        Ok(Self(sources))
    }

    pub fn as_slice(&self) -> &[ImageSource] {
        &self.0
    }

    pub const fn single(&self) -> Option<&ImageSource> {
        match self.0.as_slice() {
            [source] => Some(source),
            _ => None,
        }
    }
}

pub fn url_sources<S: AsRef<str>>(urls: &[S]) -> Option<Vec<ImageSource>> {
    if urls.len() > MAX_MEDIA_COUNT {
        return None;
    }
    urls.iter()
        .map(|url| ImageSource::url(url.as_ref()).ok())
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Missing<'a> {
    pub(super) message_type: &'a str,
    pub(super) attachment_present: bool,
}

const INVALID_REFERENCE: Missing<'static> = Missing {
    message_type: "",
    attachment_present: true,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Action<'a> {
    Decline,
    Notify(Notice),
    Unavailable(Notice, Missing<'a>),
    Ask(Sources),
    Draw(Base),
}

pub(super) fn attached<'a>(intent: Intent<'_>, sources: &[ImageSource]) -> Action<'a> {
    if validate_image_source_set(sources).is_err() {
        return Action::Notify(DOWNLOAD_FAILED);
    }
    match (intent, sources) {
        (Intent::Question(_), _) => Action::Ask(Sources(sources.to_vec())),
        (Intent::Draw(_), [source]) => Action::Draw(Base::Upload(source.clone())),
        (Intent::Draw(_), _) => Action::Notify(DOWNLOAD_FAILED),
    }
}

pub(super) fn referenced<'a>(
    intent: Intent<'_>,
    sources: &[ImageSource],
    thread: bool,
) -> Action<'a> {
    if validate_image_source_set(sources).is_err() {
        return Action::Unavailable(intent.reference_unavailable(), INVALID_REFERENCE);
    }
    match (intent, sources) {
        (Intent::Question(_), _) => Action::Ask(Sources(sources.to_vec())),
        (Intent::Draw(_), [source]) if thread => Action::Draw(Base::Reference(source.clone())),
        (Intent::Draw(_), [source]) => Action::Draw(Base::Upload(source.clone())),
        (Intent::Draw(_), _) => Action::Notify(MULTIPLE_REFERENCES),
    }
}

pub(super) const fn unavailable<'a>(intent: Intent<'_>, missing: Missing<'a>) -> Action<'a> {
    Action::Unavailable(intent.reference_unavailable(), missing)
}

pub(super) fn uploaded(sources: Sources) -> Action<'static> {
    match <[ImageSource; 1]>::try_from(sources.0) {
        Ok([source]) => Action::Draw(Base::Upload(source)),
        Err(_) => Action::Notify(DOWNLOAD_FAILED),
    }
}
