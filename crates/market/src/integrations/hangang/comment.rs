use std::hash::{BuildHasher, RandomState};
use std::path::Path;

use chatbot_platform::yamldoc::first_document;
use serde::Deserialize;

use super::error::CommentsError;

#[derive(Default, Deserialize)]
struct RawConfig {
    #[serde(default)]
    common: Option<Vec<Option<String>>>,
    #[serde(default)]
    ranges: Option<Vec<Option<RawRange>>>,
}

#[derive(Deserialize)]
struct RawRange {
    #[serde(default)]
    min_temp: Option<f64>,
    #[serde(default)]
    max_temp: Option<f64>,
    #[serde(default)]
    comments: Option<Vec<Option<String>>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct CommentRange {
    min_temp: Option<f64>,
    max_temp: Option<f64>,
    comments: Vec<String>,
}

impl CommentRange {
    fn contains(&self, temp: f64) -> bool {
        !(self.min_temp.is_some_and(|min| temp < min)
            || self.max_temp.is_some_and(|max| temp >= max))
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommentPicker {
    common: Vec<String>,
    ranges: Vec<CommentRange>,
}

impl CommentPicker {
    pub fn from_yaml(raw: &str) -> Result<Self, CommentsError> {
        Self::parse(raw).map_err(CommentsError::Decode)
    }

    pub fn load(path: &Path) -> Result<Self, CommentsError> {
        let raw = std::fs::read_to_string(path).map_err(CommentsError::Read)?;
        Self::parse(&raw).map_err(CommentsError::LoadPath)
    }

    fn parse(raw: &str) -> Result<Self, yaml_serde::Error> {
        let config = first_document::<RawConfig>(raw)?.unwrap_or_default();
        let ranges: Vec<CommentRange> = config
            .ranges
            .unwrap_or_default()
            .into_iter()
            .flatten()
            .map(|range| CommentRange {
                min_temp: range.min_temp,
                max_temp: range.max_temp,
                comments: texts(range.comments),
            })
            .collect();
        Ok(Self {
            common: texts(config.common),
            ranges,
        })
    }

    pub fn pick(&self, temp: f64) -> Option<&str> {
        self.pick_with(temp, random_index)
    }

    pub fn pick_with(&self, temp: f64, choose: impl FnOnce(usize) -> usize) -> Option<&str> {
        let pool = self.pool(temp);
        if pool.is_empty() {
            return None;
        }
        Some(pool[choose(pool.len())])
    }

    fn pool(&self, temp: f64) -> Vec<&str> {
        let matched = self
            .ranges
            .iter()
            .find(|range| range.contains(temp))
            .map_or(&[][..], |range| range.comments.as_slice());
        matched
            .iter()
            .chain(&self.common)
            .map(String::as_str)
            .collect()
    }
}

fn texts(values: Option<Vec<Option<String>>>) -> Vec<String> {
    values.unwrap_or_default().into_iter().flatten().collect()
}

fn random_index(len: usize) -> usize {
    usize::try_from(RandomState::new().hash_one(len) % len as u64).unwrap_or_default()
}
