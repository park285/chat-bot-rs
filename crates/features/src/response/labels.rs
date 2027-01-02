use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use chatbot_platform::yamldoc::{UniqueMap, first_document};
use serde::Deserialize;

use super::locale::normalize_locale;
use super::{error::Error, model::SearchStatus};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Labels {
    pub sources_title: String,
    pub input_videos_title: String,
    pub search_status: HashMap<String, String>,
}

#[derive(Deserialize)]
struct RawLabels {
    #[serde(default)]
    sources_title: Option<String>,
    #[serde(default)]
    input_videos_title: Option<String>,
    #[serde(default)]
    search_status: Option<UniqueMap<Option<String>>>,
}

impl From<Option<RawLabels>> for Labels {
    fn from(raw: Option<RawLabels>) -> Self {
        let Some(raw) = raw else {
            return Self::default();
        };
        Self {
            sources_title: raw.sources_title.unwrap_or_default(),
            input_videos_title: raw.input_videos_title.unwrap_or_default(),
            search_status: raw.search_status.map_or_default(|map| {
                map.0
                    .into_iter()
                    .map(|(key, value)| (key, value.unwrap_or_default()))
                    .collect()
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LocaleLabels {
    pub labels: Labels,
    pub without_sources: [Box<str>; SearchStatus::ALL.len()],
}

impl LocaleLabels {
    fn new(labels: Labels) -> Self {
        let without_sources = SearchStatus::ALL.map(|status| {
            labels
                .search_status
                .get(status.into_str())
                .map_or_else(Box::default, |line| {
                    line.trim().replace("{sourceCount}", "0").into_boxed_str()
                })
        });
        Self {
            labels,
            without_sources,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelCatalog {
    locales: BTreeMap<String, LocaleLabels>,
    has_variants: bool,
}

impl LabelCatalog {
    pub fn load(path: &Path) -> Result<Self, Error> {
        let raw = std::fs::read_to_string(path)
            .map_err(|error| Error::Read("read label catalog", error))?;
        Self::from_yaml(&raw)
    }

    pub fn from_yaml(raw: &str) -> Result<Self, Error> {
        let locales: Option<UniqueMap<Option<RawLabels>>> =
            first_document(raw).map_err(|error| Error::Yaml("unmarshal label catalog", error))?;
        let locales: BTreeMap<String, LocaleLabels> = locales.map_or_default(|map| {
            map.0
                .into_iter()
                .map(|(locale, labels)| (locale, LocaleLabels::new(labels.into())))
                .collect()
        });
        if locales.is_empty() {
            return Err(Error::EmptyCatalog);
        }
        let has_variants = locales.keys().any(|key| key.contains('-'));
        Ok(Self {
            locales,
            has_variants,
        })
    }

    pub(super) fn has(&self, locale: &str) -> bool {
        self.locales.contains_key(locale)
    }

    pub fn resolve(&self, locale: &str, fallback: &str) -> Result<&Labels, Error> {
        self.resolve_entry(locale, fallback)
            .map(|entry| &entry.labels)
    }

    pub(super) fn resolve_entry(
        &self,
        locale: &str,
        fallback: &str,
    ) -> Result<&LocaleLabels, Error> {
        let requested = locale.trim();
        let tag = if self.has_variants {
            requested
        } else {
            let end = requested
                .bytes()
                .position(|b| matches!(b, b'-' | b'_'))
                .unwrap_or(requested.len());
            &requested[..end]
        };
        let normalized = normalize_locale(tag);
        let lookup = |key: &str| self.locales.get(key).filter(|_| !key.is_empty());
        lookup(&normalized)
            .or_else(|| {
                normalized
                    .split_once('-')
                    .and_then(|(base, _)| lookup(base))
            })
            .or_else(|| lookup(&normalize_locale(fallback.trim())))
            .ok_or_else(|| Error::LabelsNotFound(locale.to_owned()))
    }
}
