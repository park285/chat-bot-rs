use std::cell::LazyCell;
use std::fmt::Write as _;
use std::path::Path;

use chatbot_platform::plaintext;
use chatbot_platform::yamldoc::first_document;
use chatbot_provider::youtube;
use chatbot_session::messages::fill;
use serde::Deserialize;

use super::citations::compact_sources;
use super::text;
use super::{AssistantResponse, Error, LabelCatalog, Labels, SearchStatus};

const DEFAULT_SECTION_ORDER: [&str; 3] = ["answer_body", "sources", "search_status"];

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
    section_order: Vec<String>,
    omit_search_status: Vec<String>,
}

fn texts(values: Option<Vec<Option<String>>>) -> Vec<String> {
    values.unwrap_or_default().into_iter().flatten().collect()
}

impl Config {
    fn from_yaml(raw: &str) -> Result<Self, Error> {
        let raw: Option<RawConfig> = first_document(raw)
            .map_err(|error| Error::Yaml("new renderer: unmarshal renderer config", error))?;
        let raw = raw.unwrap_or_default();
        let fallback_locale = normalize_locale(&text(raw.fallback_locale));
        if fallback_locale.is_empty() {
            return Err(Error::FallbackLocaleRequired);
        }
        let mut section_order = texts(raw.section_order);
        if section_order.is_empty() {
            section_order = Vec::from(DEFAULT_SECTION_ORDER.map(str::to_owned));
        }
        Ok(Self {
            fallback_locale,
            section_order,
            omit_search_status: texts(raw.search_status.and_then(|status| status.omit_when)),
        })
    }

    fn has_section(&self, section: &str) -> bool {
        self.section_order.iter().any(|name| name == section)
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
        response
            .validate_fields(str::trim)
            .map_err(Error::RenderValidation)?;
        let labels = self
            .labels
            .resolve(&context.locale, &self.config.fallback_locale)?;
        let status = LazyCell::new(|| {
            self.search_status_line(response.search_status, response.sources.len(), labels)
        });
        if response.search_status == Some(SearchStatus::Unavailable)
            && (!self.config.has_section("search_status") || status.is_empty())
        {
            return Err(Error::UnavailableStatusHidden);
        }
        let videos = if response.input_video_urls.is_empty() {
            Vec::new()
        } else {
            if !self.config.has_section("sources") || labels.input_videos_title.trim().is_empty() {
                return Err(Error::InputVideosHidden);
            }
            canonical_input_videos(&response.input_video_urls)?
        };
        let sources = LazyCell::new(|| compact_sources(&response.sources));
        let mut output = String::new();
        let mut append = |section: &str| {
            if !section.is_empty() {
                if !output.is_empty() {
                    output.push_str("\n\n");
                }
                output.push_str(section);
            }
        };
        for section in &self.config.section_order {
            match section.as_str() {
                "answer_body" => append(sources.citation_links(response.answer_body.trim()).trim()),
                "sources" => {
                    append(&sources_section(&labels.sources_title, &sources.labels));
                    if !videos.is_empty() {
                        append(&input_videos_section(&labels.input_videos_title, &videos));
                    }
                }
                "search_status"
                    if response.search_status != Some(SearchStatus::WebSearchUsed)
                        || sources.labels.is_empty() =>
                {
                    append(&status);
                }
                _ => {}
            }
        }
        Ok(output)
    }

    fn search_status_line(
        &self,
        status: Option<SearchStatus>,
        source_count: usize,
        labels: &Labels,
    ) -> String {
        let Some(status) = status else {
            return String::new();
        };
        if self
            .config
            .omit_search_status
            .iter()
            .any(|omitted| omitted.trim() == status.as_str())
        {
            return String::new();
        }
        labels
            .search_status
            .get(status.as_str())
            .map_or_default(|label| fill(label.trim(), &[("sourceCount", &source_count)]))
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

fn input_videos_section(title: &str, videos: &[String]) -> String {
    let mut section = title.trim().to_owned();
    for (index, video) in videos.iter().enumerate() {
        write!(section, "\n{}. <{video}>", index + 1).expect("writing to a String cannot fail");
    }
    section
}

fn sources_section(title: &str, labels: &[String]) -> String {
    if labels.is_empty() {
        return String::new();
    }
    let header = title.trim();
    if header.is_empty() {
        labels.join(" \u{b7} ")
    } else {
        format!("{header}: {}", labels.join(" \u{b7} "))
    }
}

pub(super) fn normalize_locale(locale: &str) -> String {
    plaintext::lower(locale.trim()).replace('_', "-")
}

pub(super) fn locale_candidates(locale: &str, fallback: &str) -> Vec<String> {
    let locale = normalize_locale(locale);
    let fallback = normalize_locale(fallback);
    let base = locale.split('-').next().unwrap_or_default().to_owned();
    let mut candidates: Vec<String> = Vec::with_capacity(3);
    for candidate in [locale, base, fallback] {
        if !candidate.is_empty() && !candidates.contains(&candidate) {
            candidates.push(candidate);
        }
    }
    candidates
}
