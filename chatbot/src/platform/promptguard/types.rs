use std::fmt;

use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    #[default]
    Allow,
    Review,
    Block,
}

impl Decision {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Review => "review",
            Self::Block => "block",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    UserPrompt,
    PromptBundle,
    SessionPatch,
    SessionContext,
    ChatLog,
    WebSearchResult,
    ImagePrompt,
}

impl Source {
    pub const ALL: [Self; 7] = [
        Self::UserPrompt,
        Self::PromptBundle,
        Self::SessionPatch,
        Self::SessionContext,
        Self::ChatLog,
        Self::WebSearchResult,
        Self::ImagePrompt,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UserPrompt => "user_prompt",
            Self::PromptBundle => "prompt_bundle",
            Self::SessionPatch => "session_patch",
            Self::SessionContext => "session_context",
            Self::ChatLog => "chat_log",
            Self::WebSearchResult => "web_search_result",
            Self::ImagePrompt => "image_prompt",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Enforcement {
    Observe,
    Interactive,
    Persistent,
}

impl Enforcement {
    pub const fn rejects(self, decision: Decision) -> bool {
        match self {
            Self::Observe => false,
            Self::Interactive => matches!(decision, Decision::Block),
            Self::Persistent => matches!(decision, Decision::Review | Decision::Block),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CheckRequest<'t> {
    pub text: &'t str,
    pub source: Source,
    pub enforcement: Enforcement,
}

#[derive(Clone, Copy, Debug)]
pub struct PartsCheckRequest<'t> {
    pub parts: &'t [&'t str],
    pub source: Source,
    pub enforcement: Enforcement,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EvaluationEvent {
    pub source: Option<Source>,
    pub decision: Decision,
    pub cache_hit: bool,
    pub policy_digest: String,
    pub score: f64,
    pub families: Vec<String>,
    pub rule_ids: Vec<String>,
    pub input_bytes: usize,
    pub decode_incomplete: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Match {
    pub id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub family: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub action: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub view: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub segment: String,
    #[serde(skip)]
    pub(super) span: Vec<u8>,
    pub weight: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Evaluation {
    pub decision: Decision,
    pub score: f64,
    pub hits: Vec<Match>,
    pub threshold: f64,
    pub review_threshold: f64,
    pub distinct_families: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Source>,
    pub oversize_blocked: bool,
    pub decode_incomplete: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub decode_limits: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct BlockedError {
    pub score: f64,
    pub threshold: f64,
    pub families: Vec<String>,
    pub rules: Vec<String>,
    pub source: Option<Source>,
    pub decision: Decision,
}

impl fmt::Display for BlockedError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "promptguard: input blocked by injection guard (score={:.2}, threshold={:.2})",
            self.score, self.threshold
        )
    }
}

impl std::error::Error for BlockedError {}

#[derive(Clone, Debug, PartialEq)]
pub enum CheckError {
    GuardUnavailable,
    Blocked(Box<Blocked>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Blocked {
    pub evaluation: Evaluation,
    pub error: BlockedError,
}

impl fmt::Display for CheckError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GuardUnavailable => formatter.write_str("promptguard: guard unavailable"),
            Self::Blocked(blocked) => blocked.error.fmt(formatter),
        }
    }
}

impl std::error::Error for CheckError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadError(pub(super) String);

impl fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "promptguard: load rulepacks: {}", self.0)
    }
}

impl std::error::Error for LoadError {}
