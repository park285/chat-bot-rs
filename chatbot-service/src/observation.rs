use chatbot_commands::image::observed::ObservedError;
use chatbot_features::media::{
    CapabilityIdentity, ImageSource, InvalidMediaMarker, MediaKind, parse_direct_sources,
};
use chatbot_features::types::IncomingMessage;
use chatbot_state::inbox::Outcome;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachedImages {
    Undeclared,
    Invalid(InvalidMediaMarker),
    Unusable,
    Usable(Vec<ImageSource>),
}

impl AttachedImages {
    pub fn parse(message: &IncomingMessage) -> Self {
        let identity = CapabilityIdentity::from_incoming(message);
        match parse_direct_sources(&message.message_type, &message.attachment, &identity) {
            Ok(None) => Self::Undeclared,
            Err(invalid) if !invalid.declared => Self::Undeclared,
            Err(invalid) => Self::Invalid(invalid),
            Ok(Some(sources)) if capability_sources_usable(&sources) => Self::Usable(sources),
            Ok(Some(_)) => Self::Unusable,
        }
    }

    pub const fn declared(&self) -> bool {
        !matches!(self, Self::Undeclared)
    }

    pub fn observable_sources(&self) -> Option<&[ImageSource]> {
        match self {
            Self::Usable(sources) if images_only(sources) => Some(sources),
            _ => None,
        }
    }

    pub const fn parse_outcome(&self) -> Option<Outcome> {
        match self {
            Self::Invalid(_) => Some(Outcome::Permanent),
            _ => None,
        }
    }
}

pub fn capability_sources_usable(sources: &[ImageSource]) -> bool {
    !sources.is_empty() && sources.iter().all(|source| source.media_ref().is_some())
}

fn images_only(sources: &[ImageSource]) -> bool {
    capability_sources_usable(sources)
        && sources
            .iter()
            .filter_map(ImageSource::media_ref)
            .all(|media_ref| media_ref.kind() != MediaKind::File)
}

pub const fn store_outcome(error: &ObservedError) -> Outcome {
    match error {
        ObservedError::AnchorKey => Outcome::Permanent,
        _ => Outcome::Failed,
    }
}
