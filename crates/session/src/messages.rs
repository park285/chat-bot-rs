mod bot;
mod inspect;
mod node;
mod specs;
#[cfg(test)]
mod tests;

use std::fs;
use std::io;
use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use thiserror::Error;

use node::{Node, Table};

pub use bot::{ContractError, check, check_scopes, contract, database_path, install};
pub use templates::{LegacyParam as Param, fill_legacy as fill};

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    root: Table,
    published: Option<Arc<bot::Published>>,
}

impl PartialEq for Catalog {
    fn eq(&self, other: &Self) -> bool {
        self.root == other.root
            && self.published.as_ref().map(|s| s.snapshot.bundle())
                == other.published.as_ref().map(|s| s.snapshot.bundle())
    }
}

impl Eq for Catalog {}

#[derive(Debug, Error)]
pub enum ParseError {
    #[error("unmarshal yaml failed")]
    Yaml(#[source] yaml_serde::Error),
    #[error("unexpected yaml root type: {0}")]
    Root(&'static str),
}

#[derive(Debug, Error)]
pub enum LoadError {
    #[error("message template path is required")]
    MissingPath,
    #[error("stat message template file")]
    Stat(#[source] io::Error),
    #[error("message template path {0:?} is not a regular file")]
    NotRegularFile(String),
    #[error("read message template file")]
    Read(#[source] io::Error),
    #[error("load message templates from path {path:?}")]
    Parse {
        path: String,
        #[source]
        source: ParseError,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("missing message template key {0:?}")]
pub struct MissingKey(pub String);

impl Catalog {
    pub fn from_path(path: &str) -> Result<Self, LoadError> {
        let path = clean_path(path.trim());
        if path == "." {
            return Err(LoadError::MissingPath);
        }
        let metadata = fs::metadata(Path::new(&path)).map_err(LoadError::Stat)?;
        if !metadata.is_file() {
            return Err(LoadError::NotRegularFile(path));
        }
        let yaml = fs::read_to_string(&path).map_err(LoadError::Read)?;
        Self::from_yaml(&yaml).map_err(|source| LoadError::Parse { path, source })
    }

    pub fn from_yaml(yaml: &str) -> Result<Self, ParseError> {
        let yaml = yaml.strip_prefix('\u{feff}').unwrap_or(yaml);
        let Some(document) = yaml_serde::Deserializer::from_str(yaml).next() else {
            return Ok(Self::default());
        };
        match Option::<Node>::deserialize(document).map_err(ParseError::Yaml)? {
            Some(Node::Table(root)) => Ok(Self {
                root,
                published: None,
            }),
            None => Ok(Self::default()),
            Some(Node::Text(_)) => Err(ParseError::Root("string")),
        }
    }

    pub fn get(&self, key: &str, params: &[Param<'_>]) -> String {
        self.get_in("", key, params)
    }

    pub fn get_in(&self, room: &str, key: &str, params: &[Param<'_>]) -> String {
        self.get_if_present(room, key, params)
            .unwrap_or_else(|| key.to_owned())
    }

    pub fn lookup(&self, key: &str) -> Option<&str> {
        if let Some(published) = &self.published {
            return published.text("", key);
        }
        match self.resolve(key)? {
            Node::Text(text) => Some(text),
            Node::Table(_) => None,
        }
    }

    pub fn child_keys(&self, key: &str) -> Option<Vec<&str>> {
        if let Some(published) = &self.published {
            return published.child_keys(key);
        }
        match self.resolve(key)? {
            Node::Table(table) => Some(table.keys().map(String::as_str).collect()),
            Node::Text(_) => None,
        }
    }

    pub fn require(&self, keys: &[&str]) -> Result<(), MissingKey> {
        match keys.iter().find(|key| self.lookup(key).is_none()) {
            Some(key) => Err(MissingKey((*key).to_owned())),
            None => Ok(()),
        }
    }

    fn resolve(&self, key: &str) -> Option<&Node> {
        if key.trim().is_empty() {
            return None;
        }
        let mut parts = key.split('.');
        let first = self.root.get(parts.next()?)?;
        parts.try_fold(first, |node, part| match node {
            Node::Table(table) => table.get(part),
            Node::Text(_) => None,
        })
    }
}

fn clean_path(path: &str) -> String {
    let rooted = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if rooted => {}
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if rooted {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_owned()
    } else {
        joined
    }
}
