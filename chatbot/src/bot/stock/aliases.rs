use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::Deserialize;

use super::Resolution;
use super::normalize::{MAX_QUERY_CHARS, MAX_SYMBOL_BYTES, is_symbol, normalize_name, search_key};
use crate::integrations::tossinvest::Market;
use crate::platform::jsonstrict::{self, JsonObject};

const SCHEMA_VERSION: i64 = 2;
pub(super) const RULEPACK: &[u8] = include_bytes!("assets/aliases.json");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rulepack {
    pub(super) schema_version: i64,
    pub(super) rules: Vec<JsonObject<Rule>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rule {
    pub(super) symbol: String,
    pub(super) name: String,
    pub(super) market: String,
    pub(super) aliases: Vec<String>,
}

#[derive(Debug)]
pub enum AliasError {
    Decode(serde_json::Error),
    Schema(i64),
    NoRules,
    Rule {
        index: usize,
        reason: RuleError,
    },
    DuplicateSymbol {
        index: usize,
        symbol: String,
    },
    DuplicateAlias {
        index: usize,
        alias: String,
        symbol: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RuleError {
    InvalidSymbol(String),
    SymbolTooLong(String),
    EmptyName,
    UnsupportedMarket(String),
    NoAliases,
    EmptyAlias(usize),
    AliasTooLong(usize),
}

impl fmt::Display for RuleError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidSymbol(symbol) => write!(formatter, "invalid symbol {symbol:?}"),
            Self::SymbolTooLong(symbol) => {
                write!(
                    formatter,
                    "symbol {symbol:?} exceeds {MAX_SYMBOL_BYTES} bytes"
                )
            }
            Self::EmptyName => formatter.write_str("empty name"),
            Self::UnsupportedMarket(market) => write!(formatter, "unsupported market {market:?}"),
            Self::NoAliases => formatter.write_str("no aliases"),
            Self::EmptyAlias(index) => write!(formatter, "alias {index} is empty"),
            Self::AliasTooLong(index) => {
                write!(formatter, "alias {index} exceeds {MAX_QUERY_CHARS} runes")
            }
        }
    }
}

impl fmt::Display for AliasError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Decode(_) => formatter.write_str("decode stock alias rulepack"),
            Self::Schema(version) => {
                write!(
                    formatter,
                    "unsupported stock alias rulepack schema {version}"
                )
            }
            Self::NoRules => formatter.write_str("stock alias rulepack has no rules"),
            Self::Rule { index, reason } => {
                write!(formatter, "validate stock alias rule {index}: {reason}")
            }
            Self::DuplicateSymbol { index, symbol } => {
                write!(
                    formatter,
                    "stock alias rule {index} duplicates symbol {symbol}"
                )
            }
            Self::DuplicateAlias {
                index,
                alias,
                symbol,
            } => write!(
                formatter,
                "stock alias rule {index} duplicates alias {alias:?} for {symbol}"
            ),
        }
    }
}

impl std::error::Error for AliasError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Decode(error) => Some(error),
            _ => None,
        }
    }
}

pub(super) fn decode(json: &[u8]) -> Result<Rulepack, AliasError> {
    let JsonObject(rulepack) =
        jsonstrict::from_slice::<JsonObject<Rulepack>>(json).map_err(AliasError::Decode)?;
    if rulepack.schema_version != SCHEMA_VERSION {
        return Err(AliasError::Schema(rulepack.schema_version));
    }
    if rulepack.rules.is_empty() {
        return Err(AliasError::NoRules);
    }
    Ok(rulepack)
}

pub(super) fn validate_rule(rule: &Rule) -> Result<Resolution, RuleError> {
    let symbol = rule.symbol.trim().to_ascii_uppercase();
    let name = rule.name.trim();
    if !is_symbol(&symbol) {
        return Err(RuleError::InvalidSymbol(rule.symbol.clone()));
    }
    if symbol.len() > MAX_SYMBOL_BYTES {
        return Err(RuleError::SymbolTooLong(rule.symbol.clone()));
    }
    if name.is_empty() {
        return Err(RuleError::EmptyName);
    }
    let market = Market::parse(&rule.market)
        .ok_or_else(|| RuleError::UnsupportedMarket(rule.market.clone()))?;
    if rule.aliases.is_empty() {
        return Err(RuleError::NoAliases);
    }
    for (index, alias) in rule.aliases.iter().enumerate() {
        let alias = alias.trim();
        if alias.is_empty() {
            return Err(RuleError::EmptyAlias(index));
        }
        if alias.chars().nth(MAX_QUERY_CHARS).is_some() {
            return Err(RuleError::AliasTooLong(index));
        }
    }
    Ok(Resolution {
        symbol,
        name: name.to_owned(),
        market,
    })
}

#[derive(Debug, Default)]
pub(super) struct Aliases {
    by_name: HashMap<String, Vec<Resolution>>,
    by_symbol: HashMap<String, Resolution>,
    names_by_symbol: HashMap<String, Vec<String>>,
}

impl Aliases {
    pub(super) fn embedded() -> Result<Self, AliasError> {
        Self::parse(RULEPACK)
    }

    pub(super) fn parse(json: &[u8]) -> Result<Self, AliasError> {
        let rulepack = decode(json)?;
        Ok(Self::from_index(alias_index(&rulepack)?))
    }

    fn from_index(index: AliasIndex) -> Self {
        let mut aliases = Self::default();
        for (alias, candidates) in index {
            let key = search_key(&alias);
            for candidate in &candidates {
                aliases
                    .by_symbol
                    .insert(normalize_name(&candidate.symbol), candidate.clone());
                aliases
                    .names_by_symbol
                    .entry(candidate.symbol.clone())
                    .or_default()
                    .push(key.clone());
            }
            aliases.by_name.entry(key).or_default().extend(candidates);
        }
        for candidates in aliases.by_name.values_mut() {
            *candidates = unique(std::mem::take(candidates));
        }
        aliases
            .by_name
            .retain(|key, _| !aliases.by_symbol.contains_key(key));
        aliases
    }

    pub(super) fn by_symbol(&self, key: &str) -> Option<&Resolution> {
        self.by_symbol.get(key)
    }

    pub(super) fn by_name(&self, key: &str) -> &[Resolution] {
        self.by_name.get(key).map_or(&[], Vec::as_slice)
    }

    pub(super) fn names_for(&self, symbol: &str) -> &[String] {
        self.names_by_symbol.get(symbol).map_or(&[], Vec::as_slice)
    }
}

type AliasIndex = HashMap<String, Vec<Resolution>>;

fn alias_index(rulepack: &Rulepack) -> Result<AliasIndex, AliasError> {
    let mut index = AliasIndex::new();
    let mut symbols = HashSet::with_capacity(rulepack.rules.len());
    for (rule_index, JsonObject(rule)) in rulepack.rules.iter().enumerate() {
        let resolution = validate_rule(rule).map_err(|reason| AliasError::Rule {
            index: rule_index,
            reason,
        })?;
        let symbol_key = normalize_name(&resolution.symbol);
        if symbols.contains(&symbol_key) {
            return Err(AliasError::DuplicateSymbol {
                index: rule_index,
                symbol: resolution.symbol,
            });
        }
        let name = (normalize_name(&rule.name) != symbol_key).then_some(&rule.name);
        for raw in name.into_iter().chain(&rule.aliases) {
            let entry = index.entry(normalize_name(raw)).or_default();
            if entry
                .iter()
                .any(|known| known.symbol == resolution.symbol && known.market == resolution.market)
            {
                return Err(AliasError::DuplicateAlias {
                    index: rule_index,
                    alias: raw.clone(),
                    symbol: resolution.symbol,
                });
            }
            entry.push(resolution.clone());
        }
        symbols.insert(symbol_key);
    }
    for symbol in &symbols {
        index.remove(symbol);
    }
    Ok(index)
}

pub(super) fn unique<T: Borrow<Resolution>>(mut candidates: Vec<T>) -> Vec<T> {
    fn key(candidate: &impl Borrow<Resolution>) -> (Market, &str) {
        let resolution = candidate.borrow();
        (resolution.market, resolution.symbol.as_str())
    }
    candidates.sort_by(|left, right| key(left).cmp(&key(right)));
    candidates.dedup_by(|right, left| key(&*right) == key(&*left));
    candidates
}
