use std::path::{Path, PathBuf};

use thiserror::Error;

use crate::messages::{Catalog, LoadError, ParseError};

use super::template::{Template, TemplateError};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Store {
    catalog: Catalog,
}

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("prompt store path {} is not valid UTF-8", .0.display())]
    NonUtf8Path(PathBuf),
    #[error("load prompt store from path")]
    Load(#[source] LoadError),
    #[error("load prompt store from yaml")]
    Parse(#[source] ParseError),
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum PromptError {
    #[error("missing prompt template key {0:?}")]
    MissingKey(String),
    #[error("missing prompt map key {0:?}")]
    MissingMap(String),
    #[error("prompt template {key:?}")]
    Template {
        key: String,
        #[source]
        source: TemplateError,
    },
    #[error("prompt template {key:?} variables = {actual:?}, want {expected:?}")]
    Variables {
        key: String,
        actual: Vec<String>,
        expected: Vec<String>,
    },
}

impl Store {
    pub fn from_path(path: &Path) -> Result<Self, StoreError> {
        let text = path
            .to_str()
            .ok_or_else(|| StoreError::NonUtf8Path(path.to_path_buf()))?;
        Catalog::from_path(text)
            .map(|catalog| Self { catalog })
            .map_err(StoreError::Load)
    }

    pub fn from_yaml(yaml: &str) -> Result<Self, StoreError> {
        Catalog::from_yaml(yaml)
            .map(|catalog| Self { catalog })
            .map_err(StoreError::Parse)
    }

    pub fn template(&self, key: &str) -> Result<Template<'_>, PromptError> {
        let source = self
            .catalog
            .lookup(key)
            .ok_or_else(|| PromptError::MissingKey(key.to_owned()))?;
        Template::parse(source).map_err(|source| template_error(key, source))
    }

    pub fn render(&self, key: &str, values: &[(&str, &str)]) -> Result<String, PromptError> {
        self.template(key)?
            .render(values)
            .map_err(|source| template_error(key, source))
    }

    pub fn instruction(&self, key: &str) -> Result<String, PromptError> {
        self.template(key)?
            .render_static()
            .map_err(|source| template_error(key, source))
    }

    pub fn child_keys(&self, key: &str) -> Result<Vec<&str>, PromptError> {
        self.catalog
            .child_keys(key)
            .ok_or_else(|| PromptError::MissingMap(key.to_owned()))
    }

    pub fn require(&self, keys: &[&str]) -> Result<(), PromptError> {
        keys.iter().try_for_each(|key| self.template(key).map(drop))
    }

    pub fn require_instructions(&self, keys: &[&str]) -> Result<(), PromptError> {
        keys.iter()
            .try_for_each(|key| self.instruction(key).map(drop))
    }

    pub fn require_variables(&self, key: &str, names: &[&str]) -> Result<(), PromptError> {
        let actual = self.template(key)?.variables();
        let mut expected = names.to_vec();
        expected.sort_unstable();
        if actual == expected {
            return Ok(());
        }
        Err(PromptError::Variables {
            key: key.to_owned(),
            actual: actual.into_iter().map(str::to_owned).collect(),
            expected: expected.into_iter().map(str::to_owned).collect(),
        })
    }
}

fn template_error(key: &str, source: TemplateError) -> PromptError {
    PromptError::Template {
        key: key.to_owned(),
        source,
    }
}
