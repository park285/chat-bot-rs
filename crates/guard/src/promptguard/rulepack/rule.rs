use super::super::pattern::Pattern;
use super::super::policy::{KindSet, View};
use super::super::program::DecodeProgram;
use super::literal_set::LiteralSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum Action {
    Score,
    Block,
}

impl Action {
    pub fn parse(value: &str) -> Option<Self> {
        match chatbot_platform::plaintext::lower(value.trim()).as_str() {
            "" | "score" => Some(Self::Score),
            "block" => Some(Self::Block),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum RuleType {
    Regex,
    Phrases,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchMode {
    Unset,
    Token,
    Substring,
}

impl MatchMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unset => "",
            Self::Token => "token",
            Self::Substring => "substring",
        }
    }
}

pub type LiteralGroups = Vec<Vec<String>>;

#[derive(Debug)]
pub struct CompiledRule {
    pub id: String,
    pub family: String,
    pub rule_type: RuleType,
    pub action: Action,
    pub view: View,
    pub segments: KindSet,
    pub pattern: Option<Pattern>,
    pub decode_programs: Vec<DecodeProgram>,
    pub phrases: Vec<String>,
    pub weight: f64,
    pub match_mode: MatchMode,
    pub max_occurrences: usize,
    pub required_literal_groups: LiteralGroups,
    pub required_literal_branches: Vec<LiteralGroups>,
    pub raw_case_prefilter: LiteralGroups,
    pub raw_case_stable_prefilter: LiteralGroups,
    pub aggregate_prefilter: Vec<String>,
    pub exclude: Vec<Pattern>,
    pub sentence_break: usize,
    pub max_match_chars: Option<usize>,
    pub mask_key: String,
    pub required_literal_masks: Vec<Vec<LiteralSet>>,
}

impl CompiledRule {
    pub const fn masks_text(&self) -> bool {
        !self.exclude.is_empty() || self.sentence_break > 0
    }

    pub fn literal_branches(&self) -> Vec<&LiteralGroups> {
        if self.view != View::Raw && !self.required_literal_branches.is_empty() {
            return self.required_literal_branches.iter().collect();
        }
        vec![&self.required_literal_groups]
    }
}
