use std::collections::HashMap;
use std::path::Path;

use chatbot_platform::yamldoc::{UniqueMap, first_document};
use serde::Deserialize;

use super::Error;
use super::renderer::locale_candidates;
use super::text;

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
            sources_title: text(raw.sources_title),
            input_videos_title: text(raw.input_videos_title),
            search_status: raw.search_status.map_or_default(|map| {
                map.0
                    .into_iter()
                    .map(|(key, value)| (key, text(value)))
                    .collect()
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelCatalog {
    locales: HashMap<String, Labels>,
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
        let locales: HashMap<String, Labels> = locales.map_or_default(|map| {
            map.0
                .into_iter()
                .map(|(locale, labels)| (locale, labels.into()))
                .collect()
        });
        if locales.is_empty() {
            return Err(Error::EmptyCatalog);
        }
        Ok(Self { locales })
    }

    pub(super) fn has(&self, locale: &str) -> bool {
        self.locales
            .contains_key(&super::renderer::normalize_locale(locale))
    }

    pub fn resolve(&self, locale: &str, fallback: &str) -> Result<&Labels, Error> {
        locale_candidates(locale, fallback)
            .iter()
            .find_map(|candidate| self.locales.get(candidate))
            .ok_or_else(|| Error::LabelsNotFound(locale.to_owned()))
    }
}
