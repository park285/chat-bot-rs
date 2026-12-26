use std::borrow::Cow;
use std::fmt::{NumBuffer, Write as _};
use std::path::Path;

use chatbot_platform::plaintext;
use chatbot_platform::yamldoc::first_document;
use chatbot_provider::youtube;
use serde::Deserialize;

use super::citations::compact_sources;
use super::text;
use super::{AssistantResponse, Error, LabelCatalog, Labels, SearchStatus};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Section {
    Answer,
    Sources,
    SearchStatus,
    Unknown(String),
}

impl From<String> for Section {
    fn from(name: String) -> Self {
        match name.as_str() {
            "answer_body" => Self::Answer,
            "sources" => Self::Sources,
            "search_status" => Self::SearchStatus,
            _ => Self::Unknown(name),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct RenderContext {
    pub locale: String,
}

#[derive(Default, Deserialize)]
struct RawConfig {
    #[serde(default)]
    fallback_locale: Option<String>,
    #[serde(default)]
    section_order: Option<Vec<Option<String>>>,
    #[serde(default)]
    search_status: Option<RawSearchStatus>,
}

#[derive(Deserialize)]
struct RawSearchStatus {
    #[serde(default)]
    omit_when: Option<Vec<Option<String>>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Config {
    fallback_locale: String,
    section_order: Vec<Section>,
    has_answer: bool,
    has_sources: bool,
    show_status: [bool; SearchStatus::ALL.len()],
}

impl Config {
    fn from_yaml(raw: &str) -> Result<Self, Error> {
        let raw: Option<RawConfig> = first_document(raw)
            .map_err(|error| Error::Yaml("new renderer: unmarshal renderer config", error))?;
        let raw = raw.unwrap_or_default();
        let fallback_locale = normalize_locale(text(raw.fallback_locale).trim()).into_owned();
        if fallback_locale.is_empty() {
            return Err(Error::FallbackLocaleRequired);
        }
        let mut section_order: Vec<_> = raw
            .section_order
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .map(Section::from)
            .collect();
        if section_order.is_empty() {
            section_order = vec![Section::Answer, Section::Sources, Section::SearchStatus];
        }
        let mut show_status = [false; SearchStatus::ALL.len()];
        if section_order.contains(&Section::SearchStatus) {
            let omitted = raw
                .search_status
                .and_then(|status| status.omit_when)
                .unwrap_or_default();
            for status in SearchStatus::ALL {
                show_status[status as usize] = !omitted
                    .iter()
                    .flatten()
                    .any(|key| key.trim() == status.as_str());
            }
        }
        Ok(Self {
            fallback_locale,
            has_answer: section_order.contains(&Section::Answer),
            has_sources: section_order.contains(&Section::Sources),
            section_order,
            show_status,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renderer {
    config: Config,
    labels: LabelCatalog,
}

impl Renderer {
    pub fn load(path: &Path, labels: LabelCatalog) -> Result<Self, Error> {
        let raw = std::fs::read_to_string(path)
            .map_err(|error| Error::Read("new renderer: read renderer config", error))?;
        Self::from_yaml(&raw, labels)
    }

    pub fn from_yaml(raw: &str, labels: LabelCatalog) -> Result<Self, Error> {
        let config = Config::from_yaml(raw)?;
        if !labels.has(&config.fallback_locale) {
            return Err(Error::FallbackLabelsMissing(config.fallback_locale));
        }
        Ok(Self { config, labels })
    }

    pub fn render(
        &self,
        response: &AssistantResponse,
        context: &RenderContext,
    ) -> Result<String, Error> {
        let body = response
            .validate_fields(str::trim)
            .map_err(Error::RenderValidation)?;
        let config = &self.config;
        let entry = self
            .labels
            .resolve_entry(&context.locale, &config.fallback_locale)?;
        let labels = &entry.labels;
        let status = response
            .search_status
            .filter(|status| config.show_status[*status as usize]);
        let sources = (!response.sources.is_empty()
            && (config.has_answer
                || config.has_sources
                || status == Some(SearchStatus::WebSearchUsed)))
        .then(|| compact_sources(&response.sources, body));
        let status = match status {
            None => "",
            Some(status) if response.sources.is_empty() => &entry.without_sources[status as usize],
            Some(SearchStatus::WebSearchUsed)
                if sources
                    .as_ref()
                    .is_some_and(|sources| !sources.labels.is_empty()) =>
            {
                ""
            }
            Some(status) => labels
                .search_status
                .get(status.as_str())
                .map_or("", |label| label.trim()),
        };
        if response.search_status == Some(SearchStatus::Unavailable) && status.is_empty() {
            return Err(Error::UnavailableStatusHidden);
        }
        let videos = if response.input_video_urls.is_empty() {
            Vec::new()
        } else {
            if !config.has_sources || labels.input_videos_title.trim().is_empty() {
                return Err(Error::InputVideosHidden);
            }
            canonical_input_videos(&response.input_video_urls)?
        };
        let answer = match &sources {
            Some(sources) if config.has_answer => sources.citation_links(body),
            _ => Cow::Borrowed(body),
        };
        let entries = sources
            .as_ref()
            .map_or(&[][..], |sources| sources.labels.as_slice());
        let extra = if !entries.is_empty() && config.has_sources {
            labels.sources_title.len() + entries.iter().map(|label| label.len() + 4).sum::<usize>()
        } else {
            0
        };
        let answer_bytes = if config.has_answer { answer.len() } else { 0 };
        let status_bytes = if status.is_empty() {
            0
        } else {
            status.len() + 2
        };
        let mut output = String::with_capacity(answer_bytes + extra + status_bytes);
        for section in &config.section_order {
            match section {
                Section::Answer => append_section(&mut output, &answer),
                Section::Sources if !entries.is_empty() || !videos.is_empty() => {
                    append_sources(&mut output, labels, entries, &videos);
                }
                Section::SearchStatus if !status.is_empty() => {
                    if response.sources.is_empty() {
                        append_section(&mut output, status);
                    } else {
                        append_search_status(&mut output, status, response.sources.len());
                    }
                }
                _ => {}
            }
        }
        Ok(output)
    }
}

fn canonical_input_videos(raw_urls: &[String]) -> Result<Vec<String>, Error> {
    let mut videos: Vec<String> = Vec::with_capacity(raw_urls.len().min(youtube::MAX_VIDEOS));
    for raw in raw_urls {
        let canonical = youtube::canonical_url(raw.trim()).map_err(Error::InputVideo)?;
        if videos.contains(&canonical) {
            continue;
        }
        if videos.len() == youtube::MAX_VIDEOS {
            return Err(Error::InputVideo(youtube::Error::TooManyVideos));
        }
        videos.push(canonical);
    }
    Ok(videos)
}

fn append_section(output: &mut String, section: &str) {
    if !output.is_empty() {
        output.push_str("\n\n");
    }
    output.push_str(section);
}

fn append_search_status(output: &mut String, status: &str, source_count: usize) {
    let mut parts = status.split('{');
    append_section(output, parts.next().unwrap_or_default());
    for part in parts {
        if let Some(suffix) = part.strip_prefix("sourceCount}") {
            output.push_str(source_count.format_into(&mut NumBuffer::new()));
            output.push_str(suffix);
        } else {
            output.push('{');
            output.push_str(part);
        }
    }
}

fn append_sources(
    output: &mut String,
    labels: &Labels,
    sources: &[Cow<'_, str>],
    videos: &[String],
) {
    if let Some((first, rest)) = sources.split_first() {
        let header = labels.sources_title.trim();
        if header.is_empty() {
            append_section(output, first);
        } else {
            append_section(output, header);
            output.push_str(": ");
            output.push_str(first);
        }
        for source in rest {
            output.push_str(" \u{b7} ");
            output.push_str(source);
        }
    }
    if !videos.is_empty() {
        append_section(output, labels.input_videos_title.trim());
        for (index, video) in videos.iter().enumerate() {
            write!(output, "\n{}. <{video}>", index + 1).expect("writing to a String cannot fail");
        }
    }
}

pub(super) fn normalize_locale(locale: &str) -> Cow<'_, str> {
    if !locale
        .bytes()
        .any(|byte| !byte.is_ascii() || byte.is_ascii_uppercase() || byte == b'_')
    {
        return Cow::Borrowed(locale);
    }
    let lower = plaintext::lower(locale);
    if lower.contains('_') {
        Cow::Owned(lower.replace('_', "-"))
    } else {
        Cow::Owned(lower)
    }
}
