use std::path::Path;

use chatbot_platform::plaintext;
use chatbot_platform::yamldoc::first_document;
use chatbot_provider::youtube;
use chatbot_session::messages::fill;
use serde::Deserialize;

use super::citations::{compact_citation_links, compact_sources};
use super::text;
use super::{AssistantResponse, Error, LabelCatalog, Labels, SearchStatus, Source};

const DEFAULT_SECTION_ORDER: [&str; 3] = ["answer_body", "sources", "search_status"];

#[derive(Debug, Clone, Default)]
pub struct RenderContext {
    pub locale: String,
}

#[derive(Deserialize)]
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
        let raw = raw.unwrap_or(RawConfig {
            fallback_locale: None,
            section_order: None,
            search_status: None,
        });
        let fallback_locale = normalize_locale(&text(raw.fallback_locale));
        if fallback_locale.is_empty() {
            return Err(Error::FallbackLocaleRequired);
        }
        let mut section_order = texts(raw.section_order);
        if section_order.is_empty() {
            section_order = DEFAULT_SECTION_ORDER.map(str::to_owned).to_vec();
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
        let mut response = response.clone();
        response.normalize();
        response.validate().map_err(Error::RenderValidation)?;
        let labels = self
            .labels
            .resolve(&context.locale, &self.config.fallback_locale)?;
        if response.search_status == Some(SearchStatus::Unavailable)
            && (!self.config.has_section("search_status")
                || self
                    .search_status_line(response.search_status, response.sources.len(), labels)
                    .is_empty())
        {
            return Err(Error::UnavailableStatusHidden);
        }
        if !response.input_video_urls.is_empty() {
            if !self.config.has_section("sources") || labels.input_videos_title.trim().is_empty() {
                return Err(Error::InputVideosHidden);
            }
            response.input_video_urls = canonical_input_videos(&response.input_video_urls)?;
        }
        Ok(self.body_sections(&response, labels).join("\n\n"))
    }

    fn body_sections(&self, response: &AssistantResponse, labels: &Labels) -> Vec<String> {
        let mut sections: Vec<String> = self
            .config
            .section_order
            .iter()
            .flat_map(|section| self.section(section, response, labels))
            .collect();
        sections.retain(|section| !section.is_empty());
        sections
    }

    fn section(&self, name: &str, response: &AssistantResponse, labels: &Labels) -> Vec<String> {
        let sources = || sources_section(&labels.sources_title, &response.sources);
        match name {
            "answer_body" => vec![
                compact_citation_links(&response.answer_body, &response.sources)
                    .trim()
                    .to_owned(),
            ],
            "sources" if response.input_video_urls.is_empty() => vec![sources()],
            "sources" => vec![
                sources(),
                input_videos_section(&labels.input_videos_title, &response.input_video_urls),
            ],
            "search_status"
                if response.search_status != Some(SearchStatus::WebSearchUsed)
                    || sources().is_empty() =>
            {
                vec![self.search_status_line(
                    response.search_status,
                    response.sources.len(),
                    labels,
                )]
            }
            _ => Vec::new(),
        }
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
    let mut lines = vec![title.trim().to_owned()];
    lines.extend(
        videos
            .iter()
            .enumerate()
            .map(|(index, video)| format!("{}. <{video}>", index + 1)),
    );
    lines.join("\n")
}

fn sources_section(title: &str, sources: &[Source]) -> String {
    let labels = compact_sources(sources).labels;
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
