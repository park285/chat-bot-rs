use chatbot_features::media::json::{self, Members};
use chatbot_features::media::{
    CapabilityIdentity, ImageSource, MAX_MEDIA_COUNT, MediaKind, attachment_declares,
    parse_referenced_sources,
};
use chatbot_features::types::IncomingMessage;
use iris_client::webhook::{
    MAX_REFERENCED_IMAGE_URL_BYTES, MESSAGE_TYPE_FILE, MESSAGE_TYPE_MULTI_PHOTO,
    MESSAGE_TYPE_PHOTO, MESSAGE_TYPE_REPLY, MESSAGE_TYPE_TEXT,
};

use super::observation::capability_sources_usable;

pub const MAX_ATTACHMENT_BYTES: usize = 256 << 10;
pub const MAX_QUOTED_REPLY_CHARS: usize = 16_000;
pub const QUOTED_REPLY_HEADER: &str = "[답장한 원문]";
pub const TRUNCATED_QUOTED_REPLY_HEADER: &str = "[답장한 원문 — 길이 제한으로 일부 생략됨]";
pub const CURRENT_QUESTION_HEADER: &str = "[현재 질문]";

const REFERENCED_MEDIA_KEY: &str = "src_media";
const LEGACY_MULTI_PHOTO: &str = "71";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SourceType {
    Text,
    Photo,
    File,
    MultiPhoto,
    LegacyMultiPhoto,
}

impl SourceType {
    const ALL: [Self; 5] = [
        Self::Text,
        Self::Photo,
        Self::File,
        Self::MultiPhoto,
        Self::LegacyMultiPhoto,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::Text => MESSAGE_TYPE_TEXT,
            Self::Photo => MESSAGE_TYPE_PHOTO,
            Self::File => MESSAGE_TYPE_FILE,
            Self::MultiPhoto => MESSAGE_TYPE_MULTI_PHOTO,
            Self::LegacyMultiPhoto => LEGACY_MULTI_PHOTO,
        }
    }

    const fn of_media(kind: MediaKind) -> Self {
        match kind {
            MediaKind::Photo => Self::Photo,
            MediaKind::MultiPhoto => Self::MultiPhoto,
            MediaKind::File => Self::File,
        }
    }

    fn from_raw(raw: &str) -> Option<Self> {
        let raw = raw.trim_matches(|c: char| c.is_ascii_whitespace());
        let unquoted = raw
            .strip_prefix('"')
            .and_then(|inner| inner.strip_suffix('"'));
        Self::ALL
            .into_iter()
            .find(|kind| raw == kind.code() || unquoted == Some(kind.code()))
    }

    const fn lists_images(self) -> bool {
        matches!(self, Self::MultiPhoto | Self::LegacyMultiPhoto)
    }

    const fn is_visual(self) -> bool {
        matches!(
            self,
            Self::Photo | Self::MultiPhoto | Self::LegacyMultiPhoto
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reference {
    Explicit,
    Thread { matches: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReferencedReply {
    pub reference: Reference,
    pub source_type: Option<SourceType>,
    pub source_log_id: String,
    pub source_text: String,
    pub image_urls: Vec<String>,
    pub image_sources: Vec<ImageSource>,
    pub media_declared: bool,
    pub visual_declared: bool,
    pub truncated: bool,
}

struct Wire<'a> {
    source_type: Option<SourceType>,
    source_log_id: String,
    source_message: String,
    images: Vec<&'a str>,
    images_truncated: bool,
}

impl ReferencedReply {
    pub fn parse(message: &IncomingMessage) -> Option<Self> {
        let thread_id = message.thread_id.trim();
        let reference = if message.message_type.trim() == MESSAGE_TYPE_REPLY {
            Reference::Explicit
        } else if message.thread_scope > 1 && !thread_id.is_empty() {
            Reference::Thread { matches: false }
        } else {
            return None;
        };
        let attachment = &message.attachment;
        let identity = CapabilityIdentity::from_incoming(message);
        let capability = parse_referenced_sources(attachment, &identity);
        let media_declared = match &capability {
            Ok(sources) => sources.is_some(),
            Err(invalid) => invalid.declared,
        } || attachment_declares(attachment, REFERENCED_MEDIA_KEY);
        let mut context = Self {
            reference,
            source_type: None,
            source_log_id: String::new(),
            source_text: String::new(),
            image_urls: Vec::new(),
            image_sources: Vec::new(),
            media_declared,
            visual_declared: media_declared,
            truncated: false,
        };
        let Some(wire) = Wire::decode(attachment) else {
            return Some(context);
        };
        context.bind_wire_identity(&wire, thread_id);
        if media_declared {
            let sources = capability.ok().flatten().unwrap_or_default();
            context.apply_capability(&wire, sources);
        } else {
            context.apply_images(&wire);
        }
        Some(context)
    }

    fn bind_wire_identity(&mut self, wire: &Wire<'_>, thread_id: &str) {
        self.source_log_id.clone_from(&wire.source_log_id);
        if let Reference::Thread { matches } = &mut self.reference {
            *matches = !wire.source_log_id.is_empty() && wire.source_log_id == thread_id;
        }
        self.source_type = wire.source_type;
    }

    fn apply_capability(&mut self, wire: &Wire<'_>, sources: Vec<ImageSource>) {
        wire.source_message.trim().clone_into(&mut self.source_text);
        if !capability_sources_usable(&sources) {
            return;
        }
        let Some(marker) = sources
            .first()
            .and_then(ImageSource::media_ref)
            .map(|media_ref| SourceType::of_media(media_ref.kind()))
        else {
            return;
        };
        if self.source_type.is_some_and(|declared| declared != marker) {
            return;
        }
        self.source_type = Some(marker);
        self.image_sources = sources;
    }

    fn apply_images(&mut self, wire: &Wire<'_>) {
        let Some(source_type) = self.source_type else {
            return;
        };
        wire.source_message.trim().clone_into(&mut self.source_text);
        self.visual_declared = source_type.is_visual();
        self.truncated = wire.images_truncated;
        if source_type == SourceType::Photo {
            self.truncated = true;
        } else if source_type.lists_images() {
            match bounded_image_urls(&wire.images) {
                Some(urls) if !self.truncated => self.image_urls = urls,
                _ => self.truncated = true,
            }
        }
    }

    pub const fn image_count(&self) -> usize {
        if self.image_sources.is_empty() {
            self.image_urls.len()
        } else {
            self.image_sources.len()
        }
    }

    pub fn quoted_prompt(&self, question: &str) -> Option<String> {
        let image_count = match self.reference {
            Reference::Explicit => self.image_count(),
            Reference::Thread { matches: true } => 0,
            Reference::Thread { matches: false } => return None,
        };
        let (quoted, truncated) = bounded_quoted_text(&self.source_text);
        if quoted.is_empty() && image_count == 0 {
            return None;
        }
        let mut sections = Vec::with_capacity(3);
        if !quoted.is_empty() {
            let header = if truncated {
                TRUNCATED_QUOTED_REPLY_HEADER
            } else {
                QUOTED_REPLY_HEADER
            };
            sections.push(format!("{header}\n{quoted}"));
        }
        if image_count > 0 {
            sections.push(format!("[답장 이미지: {image_count}개]"));
        }
        sections.push(format!("{CURRENT_QUESTION_HEADER}\n{question}"));
        Some(sections.join("\n\n"))
    }
}

pub fn bounded_quoted_text(source: &str) -> (&str, bool) {
    let source = source.trim();
    source
        .char_indices()
        .nth(MAX_QUOTED_REPLY_CHARS)
        .map_or((source, false), |(cut, _)| (&source[..cut], true))
}

fn bounded_image_urls(images: &[&str]) -> Option<Vec<String>> {
    let mut urls: Vec<String> = Vec::with_capacity(images.len().min(MAX_MEDIA_COUNT));
    for raw in images {
        let url = image_url(raw)?;
        let url = url.trim();
        let acceptable = !url.is_empty()
            && url.len() <= MAX_REFERENCED_IMAGE_URL_BYTES
            && urls.len() < MAX_MEDIA_COUNT
            && !urls.iter().any(|seen| seen == url);
        if !acceptable {
            return None;
        }
        urls.push(url.to_owned());
    }
    Some(urls)
}

fn image_url(raw: &str) -> Option<String> {
    json::struct_members(raw).ok()?.map_or_else(
        || Some(String::new()),
        |members| json::field(&members, "url", json::decode_string),
    )
}

impl<'a> Wire<'a> {
    fn decode(attachment: &'a str) -> Option<Self> {
        let attachment = attachment.trim();
        if attachment.len() > MAX_ATTACHMENT_BYTES {
            return None;
        }
        let members = json::struct_members(attachment).ok()?.unwrap_or_default();
        let images = match json::member(&members, "src_images") {
            None | Some("null") => Vec::new(),
            Some(raw) => json::array_elements(raw).ok()?,
        };
        if images.iter().any(|raw| image_url(raw).is_none()) {
            return None;
        }
        Some(Self {
            source_type: json::member(&members, "src_type").and_then(SourceType::from_raw),
            source_log_id: source_log_id(&members),
            source_message: json::field(&members, "src_message", json::decode_string)?,
            images,
            images_truncated: json::field(&members, "src_images_truncated", json::decode_bool)?,
        })
    }
}

fn source_log_id(members: &Members<'_>) -> String {
    json::member(members, "srcLogId")
        .and_then(json::decode_string)
        .map_or_default(|id| id.trim().to_owned())
}
