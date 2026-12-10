use std::collections::{BTreeMap, HashMap};

use super::{CLAUDE_PREFIX, GPT56_PREFIX, normalized_model};

const GPT56_WINDOW: u64 = 257_000;
const CLAUDE_WINDOW: u64 = 300_000;
const GEMINI3_WINDOW: u64 = 272_000;
const GPT5_WINDOW: u64 = 272_000;
const GEMINI_CLAUDE_WINDOW: u64 = 200_000;
const GEMINI4_INPUT_LIMIT: u64 = 1_048_576;
const GEMINI4_OUTPUT_RESERVE: u64 = 65_536;

const KNOWN_WINDOWS: [(&str, u64); 14] = [
    ("gemini-4-argon", 272_000),
    ("gemini-4-carbon", 272_000),
    ("gemini-4-neon", 272_000),
    ("gpt-5.1-codex-max", GPT5_WINDOW),
    ("gpt-5.1-codex-mini", GPT5_WINDOW),
    ("gpt-5.2", GPT5_WINDOW),
    ("gpt-5.2-codex", GPT5_WINDOW),
    ("gpt-5.3", GPT5_WINDOW),
    ("gpt-5.3-codex", GPT5_WINDOW),
    ("gpt-5.3-codex-spark", GPT5_WINDOW),
    ("gpt-5.5", GPT5_WINDOW),
    ("gpt-5.4", GPT5_WINDOW),
    ("gpt-5.4-mini", GPT5_WINDOW),
    ("gpt-5.4-nano", GPT5_WINDOW),
];

const KNOWN_PREFIXES: [(&str, u64); 10] = [
    (GPT56_PREFIX, GPT56_WINDOW),
    ("gpt-5.3", GPT5_WINDOW),
    ("gpt-5.5", GPT5_WINDOW),
    ("gpt-5.4", GPT5_WINDOW),
    ("gpt-5.2", GPT5_WINDOW),
    ("gpt-5.1", GPT5_WINDOW),
    ("gemini-claude-opus-", GEMINI_CLAUDE_WINDOW),
    ("gemini-claude-sonnet-", GEMINI_CLAUDE_WINDOW),
    ("gemini-3.", GEMINI3_WINDOW),
    (CLAUDE_PREFIX, CLAUDE_WINDOW),
];

const KNOWN_INPUT_LIMITS: [(&str, u64); 3] = [
    ("gemini-4-argon", GEMINI4_INPUT_LIMIT),
    (
        "gemini-4-carbon",
        GEMINI4_INPUT_LIMIT - GEMINI4_OUTPUT_RESERVE,
    ),
    (
        "gemini-4-neon",
        GEMINI4_INPUT_LIMIT - GEMINI4_OUTPUT_RESERVE,
    ),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ContextWindowSource {
    Known,
    Override,
    Fallback,
}

impl ContextWindowSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Known => "known",
            Self::Override => "override",
            Self::Fallback => "fallback",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextWindow {
    pub tokens: u64,
    pub source: ContextWindowSource,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ContextWindowResolver {
    overrides: HashMap<String, u64>,
    fallback: u64,
}

impl ContextWindowResolver {
    pub fn new(overrides: &BTreeMap<String, u64>, fallback: Option<u64>) -> Self {
        Self {
            overrides: overrides
                .iter()
                .map(|(model, window)| (normalized_model(model), *window))
                .collect(),
            fallback: fallback.unwrap_or(0),
        }
    }

    pub fn lookup(&self, model: &str) -> ContextWindow {
        let normalized = normalized_model(model);
        self.resolve(&normalized)
    }

    pub fn input_token_limit(&self, model: &str) -> u64 {
        let normalized = normalized_model(model);
        let window = self.resolve(&normalized);
        if window.source != ContextWindowSource::Known {
            return window.tokens;
        }
        find(&KNOWN_INPUT_LIMITS, &normalized).unwrap_or(window.tokens)
    }

    fn resolve(&self, normalized: &str) -> ContextWindow {
        let (tokens, source) = if normalized.is_empty() {
            (self.fallback, ContextWindowSource::Fallback)
        } else if let Some(window) = self.overrides.get(normalized) {
            (*window, ContextWindowSource::Override)
        } else if let Some(window) = find(&KNOWN_WINDOWS, normalized).or_else(|| {
            KNOWN_PREFIXES
                .iter()
                .find(|(prefix, _)| normalized.starts_with(prefix))
                .map(|(_, window)| *window)
        }) {
            (window, ContextWindowSource::Known)
        } else {
            (self.fallback, ContextWindowSource::Fallback)
        };
        ContextWindow { tokens, source }
    }
}

fn find(table: &[(&str, u64)], normalized: &str) -> Option<u64> {
    table
        .iter()
        .find(|(model, _)| *model == normalized)
        .map(|(_, window)| *window)
}
