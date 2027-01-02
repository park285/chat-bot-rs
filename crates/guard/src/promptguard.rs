mod aggregate;
mod automaton;
mod blocking;
mod cache;
mod decoded;
mod digest;
mod engine;
mod evaluation;
mod graph;
mod guard;
mod matching;
mod pattern;
mod policy;
mod program;
mod proof;
mod rulepack;
mod scan;
mod segments;
mod types;

#[cfg(test)]
mod tests;

pub use blocking::BlockingGuard;
pub use guard::DEFAULT_RULEPACKS;
pub use guard::{
    Config, DEFAULT_CACHE_MAX_SIZE, DEFAULT_CACHE_TTL, DEFAULT_MAX_INPUT_BYTES, Guard, OnEvaluation,
};
pub use types::{
    Blocked, BlockedError, CheckError, CheckRequest, Decision, Enforcement, Evaluation,
    EvaluationEvent, LoadError, Match, PartsCheckRequest, Source,
};
