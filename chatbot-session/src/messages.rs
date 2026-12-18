mod node;
#[cfg(test)]
mod tests;

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use serde::Deserialize;
use thiserror::Error;

use node::{Node, Table};

pub type Param<'a> = (&'a str, &'a dyn fmt::Display);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Catalog {
    root: Table,
}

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
            Some(Node::Table(root)) => Ok(Self { root }),
            None => Ok(Self::default()),
            Some(Node::Text(_)) => Err(ParseError::Root("string")),
        }
    }

    pub fn get(&self, key: &str, params: &[Param<'_>]) -> String {
        let Some(template) = self.lookup(key) else {
            return key.to_owned();
        };
        fill(template, params)
    }

    pub fn lookup(&self, key: &str) -> Option<&str> {
        match self.resolve(key)? {
            Node::Text(text) => Some(text),
            Node::Table(_) => None,
        }
    }

    pub fn child_keys(&self, key: &str) -> Option<Vec<&str>> {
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

pub fn fill(template: &str, params: &[Param<'_>]) -> String {
    let longest = params.iter().map(|(name, _)| name.len()).max().unwrap_or(0);
    let mut text = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        text.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let value = after
            .bytes()
            .take(longest + 1)
            .position(|byte| byte == b'}')
            .and_then(|close| {
                let name = &after[..close];
                let (_, value) = params.iter().find(|(candidate, _)| *candidate == name)?;
                Some((close, value))
            });
        if let Some((close, value)) = value {
            text.push_str(&value.to_string());
            rest = &after[close + 1..];
        } else {
            text.push('{');
            rest = after;
        }
    }
    text.push_str(rest);
    text
}
