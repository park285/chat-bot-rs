use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use chatbot_platform::errorchain::Chain;
use chatbot_platform::plaintext;
use chatbot_platform::yamldoc::UniqueMap;

use super::super::policy::{CompiledPolicy, PolicyInput, SegmentKind, View};
use super::compile::compile_rules;
use super::lint::lint_rulepack;
use super::{CompiledRule, RULEPACK_VERSION, check_unique_ids};

const KIND_POLICY: &str = "policy";
const KIND_RULES: &str = "rules";

#[derive(Debug, Default)]
pub struct Present<T> {
    pub present: bool,
    pub value: T,
}

impl<'de, T: Deserialize<'de> + Default> Deserialize<'de> for Present<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Option::<T>::deserialize(deserializer).map(|value| Self {
            present: true,
            value: value.unwrap_or_default(),
        })
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawRulepack {
    #[serde(default)]
    pub version: Option<i64>,
    #[serde(default)]
    pub kind: Present<String>,
    #[serde(default)]
    pub policy: Present<RawPolicy>,
    #[serde(default)]
    pub rules: Present<Vec<RawRule>>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawPolicy {
    #[serde(default)]
    pub review_threshold: Option<f64>,
    #[serde(default)]
    pub block_threshold: Option<f64>,
    #[serde(default)]
    pub min_block_families: Option<i64>,
    #[serde(default)]
    pub segment_multipliers: Option<UniqueMap<f64>>,
    #[serde(default)]
    pub view_multipliers: Option<UniqueMap<f64>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawRule {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub family: String,
    #[serde(default, rename = "type")]
    pub rule_type: String,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub view: String,
    #[serde(default)]
    pub segments: Vec<String>,
    #[serde(default)]
    pub pattern: String,
    #[serde(default)]
    pub phrases: Vec<String>,
    #[serde(default)]
    pub weight: f64,
    #[serde(default)]
    pub match_mode: String,
    #[serde(default)]
    pub max_occurrences: i64,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub sentence_break: i64,
}

impl RawPolicy {
    fn entries(map: Option<&UniqueMap<f64>>) -> Vec<(String, f64)> {
        let mut entries: Vec<(String, f64)> = map.map_or_else(Vec::new, |map| {
            map.0
                .iter()
                .map(|(key, value)| (key.clone(), *value))
                .collect()
        });
        entries.sort_by(|left, right| left.0.cmp(&right.0));
        entries
    }

    fn compile(&self) -> CompiledPolicy {
        let segments = Self::entries(self.segment_multipliers.as_ref());
        let views = Self::entries(self.view_multipliers.as_ref());
        CompiledPolicy::compile(&PolicyInput {
            review_threshold: self.review_threshold.unwrap_or_default(),
            block_threshold: self.block_threshold.unwrap_or_default(),
            min_block_families: self.min_block_families.unwrap_or_default(),
            segment_multipliers: &segments,
            view_multipliers: &views,
        })
    }

    fn validate(&self) -> Result<(), String> {
        let review = self.review_threshold.unwrap_or_default();
        let block = self.block_threshold.unwrap_or_default();
        let thresholds_valid = review.is_finite()
            && block.is_finite()
            && review > 0.0
            && block > 0.0
            && review <= block;
        if !thresholds_valid {
            return Err("invalid v3 review/block thresholds".to_owned());
        }
        if self.min_block_families.unwrap_or_default() <= 0 {
            return Err("min_block_families must be positive".to_owned());
        }
        for (name, value) in Self::entries(self.segment_multipliers.as_ref()) {
            if SegmentKind::parse(&name).is_none() || !value.is_finite() || value <= 0.0 {
                return Err(format!("invalid segment multiplier {name:?}"));
            }
        }
        for (name, value) in Self::entries(self.view_multipliers.as_ref()) {
            if View::parse(&name).is_none() || !value.is_finite() || value <= 0.0 {
                return Err(format!("invalid view multiplier {name:?}"));
            }
        }
        Ok(())
    }
}

pub struct LoadedFile {
    pub(super) path: String,
    raw: RawRulepack,
}

impl LoadedFile {
    fn kind(&self) -> String {
        plaintext::lower(self.raw.kind.value.trim())
    }

    fn validate(&self) -> Result<(), String> {
        let path = &self.path;
        if self.raw.version.unwrap_or_default() != RULEPACK_VERSION {
            return Err(format!(
                "{path}: v3 set cannot contain version {}",
                self.raw.version.unwrap_or_default()
            ));
        }
        let kind = self.kind();
        if !self.raw.kind.present || (kind != KIND_POLICY && kind != KIND_RULES) {
            return Err(format!("{path}: rulepack v3 requires kind policy or rules"));
        }
        let (has_policy, has_rules) = (self.raw.policy.present, self.raw.rules.present);
        if kind == KIND_POLICY && (!has_policy || has_rules) {
            return Err(format!(
                "{path}: policy file must contain policy and cannot contain rules"
            ));
        }
        if kind == KIND_RULES && (has_policy || !has_rules) {
            return Err(format!(
                "{path}: rules file must contain rules and cannot contain policy"
            ));
        }
        Ok(())
    }

    fn compile_rules(&self) -> Result<Vec<CompiledRule>, String> {
        compile_rules(&self.raw.rules.value).map_err(|error| format!("{}: {error}", self.path))
    }
}

pub struct CompiledRules {
    pub policy: CompiledPolicy,
    pub rules: Vec<CompiledRule>,
}

pub fn decode_file(path: &str, source: &str) -> Result<LoadedFile, String> {
    let mut documents = yaml_serde::Deserializer::from_str(source);
    let Some(first) = documents.next() else {
        return Err(format!("load rulepack {path}: parse rulepack: EOF"));
    };
    let raw = RawRulepack::deserialize(first).map_err(|error| {
        format!(
            "load rulepack {path}: parse rulepack: {error}",
            error = Chain(&error)
        )
    })?;
    if documents.next().is_some() {
        return Err(format!(
            "load rulepack {path}: multiple YAML documents are unsupported"
        ));
    }
    lint_rulepack(source, &raw)
        .map_err(|error| format!("load rulepack {path}: lint rulepack: {error}"))?;
    Ok(LoadedFile {
        path: path.to_owned(),
        raw,
    })
}

pub fn decode_embedded(files: &[(&str, &str)]) -> Result<Vec<LoadedFile>, String> {
    files
        .iter()
        .map(|(name, source)| decode_file(&format!("rulepacks/{name}"), source))
        .collect()
}

pub fn decode_dir(dir: &Path) -> Result<Vec<LoadedFile>, String> {
    let mut paths = Vec::new();
    if walk_rulepack_files(dir, &mut paths).is_err() {
        paths.clear();
    }
    if paths.is_empty() {
        return Err(format!("no rulepacks found in {}", dir.display()));
    }
    paths.sort_by(|left, right| {
        left.as_os_str()
            .as_encoded_bytes()
            .cmp(right.as_os_str().as_encoded_bytes())
    });
    paths
        .iter()
        .map(|path| {
            let display = path.display().to_string();
            let source = read_rulepack_file(path)
                .map_err(|error| format!("read rulepack {display}: {error}"))?;
            decode_file(&display, &source)
        })
        .collect()
}

fn walk_rulepack_files(dir: &Path, paths: &mut Vec<PathBuf>) -> std::io::Result<()> {
    let metadata = fs::symlink_metadata(dir)?;
    if !metadata.is_dir() {
        if is_rulepack_name(dir) {
            paths.push(dir.to_path_buf());
        }
        return Ok(());
    }
    let mut entries: Vec<_> = fs::read_dir(dir)?.collect::<Result<_, _>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        if entry.file_type()?.is_dir() {
            walk_rulepack_files(&entry.path(), paths)?;
        } else if is_rulepack_name(&entry.path()) {
            paths.push(entry.path());
        }
    }
    Ok(())
}

fn is_rulepack_name(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .to_lowercase()
            .rsplit_once('.')
            .is_some_and(|(_, extension)| extension == "yml" || extension == "yaml")
    })
}

fn read_rulepack_file(path: &Path) -> Result<String, String> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| format!("stat file: {error}", error = Chain(&error)))?;
    if metadata.file_type().is_symlink() {
        return Err(format!(
            "rulepack {:?} is a symlink",
            path.display().to_string()
        ));
    }
    fs::read_to_string(path).map_err(|error| format!("read file: {error}", error = Chain(&error)))
}

pub fn compile_set(files: &[LoadedFile]) -> Result<CompiledRules, String> {
    let Some(first) = files.first() else {
        return Err("rulepack set is empty".to_owned());
    };
    let version = first.raw.version.unwrap_or_default();
    if version != RULEPACK_VERSION {
        return Err("rulepack version must be 3".to_owned());
    }
    if files
        .iter()
        .any(|file| file.raw.version.unwrap_or_default() != version)
    {
        return Err("mixed rulepack versions are unsupported".to_owned());
    }
    let mut policy_file = None;
    for file in files {
        file.validate()
            .map_err(|error| format!("validate V3 file: {error}"))?;
        if file.kind() == KIND_POLICY {
            if policy_file.is_some() {
                return Err("rulepack v3 requires exactly one policy file".to_owned());
            }
            policy_file = Some(file);
        }
    }
    let policy_file = policy_file.ok_or("rulepack v3 requires exactly one policy file")?;
    let raw_policy = &policy_file.raw.policy.value;
    raw_policy
        .validate()
        .map_err(|error| format!("{}: {error}", policy_file.path))?;
    let rules = collect_rules(files.iter().filter(|file| file.kind() == KIND_RULES))?;
    if rules.is_empty() {
        return Err("rulepack v3 requires at least one rule".to_owned());
    }
    Ok(CompiledRules {
        policy: raw_policy.compile(),
        rules,
    })
}

fn collect_rules<'f>(
    files: impl Iterator<Item = &'f LoadedFile>,
) -> Result<Vec<CompiledRule>, String> {
    let mut rules = Vec::new();
    let mut seen = HashSet::new();
    for file in files {
        let compiled = file.compile_rules()?;
        check_unique_ids(&mut seen, &compiled).map_err(|error| format!("add rule ids: {error}"))?;
        rules.extend(compiled);
    }
    rules.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(rules)
}

pub fn compile_overlay(files: &[LoadedFile]) -> Result<Vec<CompiledRule>, String> {
    for file in files {
        file.validate()
            .map_err(|error| format!("validate V3 file: {error}"))?;
        if file.kind() != KIND_RULES {
            return Err(format!("{}: v3 overlay must be rules-only", file.path));
        }
    }
    let rules = collect_rules(files.iter())?;
    if rules.is_empty() {
        return Err("rulepack v3 overlay requires at least one rule".to_owned());
    }
    Ok(rules)
}

pub fn combine(base: CompiledRules, overlay: Vec<CompiledRule>) -> Result<CompiledRules, String> {
    let mut rules = base.rules;
    rules.extend(overlay);
    check_unique_ids(&mut HashSet::new(), &rules)
        .map_err(|error| format!("add rule ids: {error}"))?;
    rules.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(CompiledRules {
        policy: base.policy,
        rules,
    })
}

pub enum RulepackSource<'a> {
    Embedded(&'a [(&'a str, &'a str)]),
    Dir(&'a Path),
}

pub fn load_rulepacks(
    base: &RulepackSource<'_>,
    overlay: Option<&Path>,
) -> Result<CompiledRules, String> {
    let files = match base {
        RulepackSource::Embedded(files) => decode_embedded(files),
        RulepackSource::Dir(dir) => decode_dir(dir),
    }
    .map_err(|error| format!("decode rulepack source: {error}"))?;
    let set = compile_set(&files).map_err(|error| format!("compile rulepack set: {error}"))?;
    let Some(dir) = overlay else {
        return Ok(set);
    };
    let overlay_files =
        decode_dir(dir).map_err(|error| format!("load configured V3 overlay: {error}"))?;
    let overlay = compile_overlay(&overlay_files)
        .map_err(|error| format!("load configured V3 overlay: {error}"))?;
    combine(set, overlay).map_err(|error| format!("combine V3 sets: {error}"))
}
