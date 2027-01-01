use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cache::flight::SyncFlight;
use chatbot_platform::digest::sha256_hex;

use super::cache::TtlCache;
use super::digest::policy_digest;
use super::engine::Engine;
use super::evaluation::{
    decode_incomplete_rules, distinct_positive_families, matched_rule_ids, rejection_rules,
};
use super::rulepack::{RULEPACK_VERSION, RulepackSource, load_rulepacks};
use super::types::{
    Blocked, BlockedError, CheckError, CheckRequest, Decision, Evaluation, EvaluationEvent,
    LoadError, PartsCheckRequest, Source,
};

#[cfg(test)]
mod tests;

pub const DEFAULT_RULEPACKS: [(&str, &str); 4] = [
    (
        "injection-en.yml",
        include_str!("rulepacks/injection-en.yml"),
    ),
    (
        "injection-ja.yml",
        include_str!("rulepacks/injection-ja.yml"),
    ),
    (
        "injection-ko.yml",
        include_str!("rulepacks/injection-ko.yml"),
    ),
    ("policy.yml", include_str!("rulepacks/policy.yml")),
];

pub const DEFAULT_CACHE_MAX_SIZE: usize = 10_000;
pub const DEFAULT_CACHE_TTL: Duration = Duration::from_hours(1);
pub const DEFAULT_MAX_INPUT_BYTES: usize = 8 << 20;
const MAX_LOGGED_MATCH_VALUES: usize = 16;

pub type OnEvaluation = Arc<dyn Fn(&EvaluationEvent) + Send + Sync>;

#[cfg_attr(test, derive(Default))]
#[derive(Clone)]
pub struct Config {
    pub enabled: bool,
    pub rulepacks_dir: String,
    pub use_embedded_defaults: bool,
    pub cache_max_size: usize,
    pub cache_ttl: Duration,
    pub max_input_bytes: usize,
    pub on_evaluation: Option<OnEvaluation>,
}

impl fmt::Debug for Config {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Config")
            .field("enabled", &self.enabled)
            .field("rulepacks_dir", &self.rulepacks_dir)
            .field("use_embedded_defaults", &self.use_embedded_defaults)
            .field("cache_max_size", &self.cache_max_size)
            .field("cache_ttl", &self.cache_ttl)
            .field("max_input_bytes", &self.max_input_bytes)
            .field("on_evaluation", &self.on_evaluation.is_some())
            .finish()
    }
}

#[derive(Clone, Copy)]
struct Input {
    source: Source,
    bytes: usize,
}

struct Active {
    engine: Engine,
    cache: TtlCache,
    inflight: SyncFlight<String, Arc<Evaluation>>,
    digest: Arc<str>,
    max_input_bytes: usize,
    on_evaluation: Option<OnEvaluation>,
}

pub struct Guard {
    active: Option<Active>,
}

impl fmt::Debug for Guard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Guard")
            .field("enabled", &self.active.is_some())
            .field("policy_digest", &self.policy_digest())
            .finish()
    }
}

fn load_configured(config: &Config) -> Result<super::rulepack::CompiledRules, String> {
    let dir = config.rulepacks_dir.trim();
    let configured = (!dir.is_empty()).then(|| Path::new(dir));
    let result = if config.use_embedded_defaults {
        load_rulepacks(&RulepackSource::Embedded(&DEFAULT_RULEPACKS), configured)
    } else if let Some(dir) = configured {
        load_rulepacks(&RulepackSource::Dir(dir), None)
    } else {
        Err("enabled guard requires RulepacksDir or UseEmbeddedDefaults".to_owned())
    };
    result.map_err(|error| format!("load standalone configured rulepacks: {error}"))
}

impl Guard {
    pub fn new(config: Config) -> Result<Self, LoadError> {
        if !config.enabled {
            return Ok(Self { active: None });
        }
        let compiled = load_configured(&config).map_err(LoadError)?;
        let digest = policy_digest(&compiled.policy, &compiled.rules);
        tracing::info!(
            version = RULEPACK_VERSION,
            rule_count = compiled.rules.len(),
            policy_digest = %digest,
            "rulepack_set_loaded"
        );
        let cache_max_size = if config.cache_max_size == 0 {
            DEFAULT_CACHE_MAX_SIZE
        } else {
            config.cache_max_size
        };
        let cache_ttl = if config.cache_ttl.is_zero() {
            DEFAULT_CACHE_TTL
        } else {
            config.cache_ttl
        };
        let max_input_bytes = if config.max_input_bytes == 0 {
            DEFAULT_MAX_INPUT_BYTES
        } else {
            config.max_input_bytes
        };
        Ok(Self {
            active: Some(Active {
                engine: Engine::new(compiled.policy, compiled.rules),
                cache: TtlCache::new(cache_max_size, cache_ttl),
                inflight: SyncFlight::new(),
                digest: digest.into(),
                max_input_bytes,
                on_evaluation: config.on_evaluation,
            }),
        })
    }

    pub fn policy_digest(&self) -> &str {
        self.active.as_ref().map_or("", |active| &*active.digest)
    }

    pub fn max_input_bytes(&self) -> usize {
        self.active
            .as_ref()
            .map_or(0, |active| active.max_input_bytes)
    }

    pub fn check(&self, request: CheckRequest<'_>) -> Result<Evaluation, CheckError> {
        self.check_parts(PartsCheckRequest {
            parts: &[request.text],
            source: request.source,
            enforcement: request.enforcement,
        })
    }

    pub fn rejects(&self, request: CheckRequest<'_>) -> Result<bool, CheckError> {
        let active = self.active.as_ref().ok_or(CheckError::GuardUnavailable)?;
        Ok(
            active.evaluate_parts(&[request.text], request.source, |evaluation| {
                request.enforcement.rejects(evaluation.decision)
            }),
        )
    }

    pub fn check_parts(&self, request: PartsCheckRequest<'_>) -> Result<Evaluation, CheckError> {
        let active = self.active.as_ref().ok_or(CheckError::GuardUnavailable)?;
        let mut evaluation =
            active.evaluate_parts(request.parts, request.source, Evaluation::clone);
        evaluation.source = Some(request.source);
        if !request.enforcement.rejects(evaluation.decision) {
            return Ok(evaluation);
        }
        let error = blocked_error(&evaluation, request.source);
        Err(CheckError::Blocked(Box::new(Blocked { evaluation, error })))
    }
}

fn blocked_error(evaluation: &Evaluation, source: Source) -> BlockedError {
    BlockedError {
        score: evaluation.score,
        threshold: evaluation.threshold,
        families: distinct_positive_families(&evaluation.hits),
        rules: rejection_rules(evaluation),
        source,
        decision: evaluation.decision,
    }
}

fn cache_key_parts(parts: &[&str]) -> String {
    if let [single] = parts {
        return sha256_hex(single.as_bytes());
    }
    let payload_bytes: usize = parts.iter().map(|part| 8 + part.len()).sum();
    let mut encoded = Vec::with_capacity(9 + payload_bytes);
    encoded.push(0xff);
    encoded.extend_from_slice(&u64::try_from(parts.len()).unwrap_or(u64::MAX).to_le_bytes());
    for part in parts {
        encoded.extend_from_slice(&u64::try_from(part.len()).unwrap_or(u64::MAX).to_le_bytes());
        encoded.extend_from_slice(part.as_bytes());
    }
    sha256_hex(&encoded)
}

impl Active {
    fn evaluate_parts<T>(
        &self,
        parts: &[&str],
        source: Source,
        project: impl FnOnce(&Evaluation) -> T,
    ) -> T {
        let input = Input {
            source,
            bytes: parts.iter().map(|part| part.len()).sum(),
        };
        if input.bytes > self.max_input_bytes {
            let evaluation = self.oversize_evaluation(input);
            self.observe(&evaluation, input, false);
            return project(&evaluation);
        }
        let key = cache_key_parts(parts);
        let (evaluation, hit) = match self.cache.get(&key, Instant::now()) {
            Some(cached) => (cached, true),
            None => (self.detect_once(&key, parts), false),
        };
        self.observe(&evaluation, input, hit);
        project(&evaluation)
    }

    fn detect_once(&self, key: &str, parts: &[&str]) -> Arc<Evaluation> {
        self.single_flight(key, || {
            if let Some(cached) = self.cache.get(key, Instant::now()) {
                return cached;
            }
            let evaluation = Arc::new(self.engine.evaluate_parts(parts));
            self.cache
                .set(key.to_owned(), Arc::clone(&evaluation), Instant::now());
            evaluation
        })
    }

    fn single_flight(
        &self,
        key: &str,
        mut detect: impl FnMut() -> Arc<Evaluation>,
    ) -> Arc<Evaluation> {
        if let Ok(outcome) = self.inflight.run(key.to_owned(), &mut detect) {
            return outcome.value;
        }
        match self.inflight.run(key.to_owned(), &mut detect) {
            Ok(outcome) => outcome.value,
            Err(_) => detect(),
        }
    }

    fn oversize_evaluation(&self, input: Input) -> Evaluation {
        tracing::error!(
            reason = "input_oversize",
            size = input.bytes,
            max = self.max_input_bytes,
            source = input.source.into_str(),
            "guard_input_oversize_blocked"
        );
        let policy = &self.engine.policy;
        Evaluation {
            decision: Decision::Block,
            score: policy.block_threshold,
            threshold: policy.block_threshold,
            review_threshold: policy.review_threshold,
            oversize_blocked: true,
            ..Evaluation::default()
        }
    }

    fn observe(&self, evaluation: &Evaluation, input: Input, cache_hit: bool) {
        if evaluation.decision == Decision::Review {
            log_review(evaluation, input.source, cache_hit);
        }
        let Some(on_evaluation) = self.on_evaluation.as_ref() else {
            return;
        };
        let mut rule_ids = matched_rule_ids(&evaluation.hits);
        rule_ids.extend(decode_incomplete_rules(evaluation));
        rule_ids.sort();
        on_evaluation(&EvaluationEvent {
            source: input.source,
            decision: evaluation.decision,
            cache_hit,
            policy_digest: Arc::clone(&self.digest),
            score: evaluation.score,
            families: distinct_positive_families(&evaluation.hits),
            rule_ids,
            input_bytes: input.bytes,
            decode_incomplete: evaluation.decode_incomplete,
        });
    }
}

fn bounded_log_values(mut values: Vec<String>) -> (Vec<String>, usize) {
    values.sort();
    values.dedup();
    let truncated = values.len().saturating_sub(MAX_LOGGED_MATCH_VALUES);
    values.truncate(MAX_LOGGED_MATCH_VALUES);
    (values, truncated)
}

fn log_review(evaluation: &Evaluation, source: Source, cache_hit: bool) {
    let (families, families_truncated) =
        bounded_log_values(distinct_positive_families(&evaluation.hits));
    let mut rules = matched_rule_ids(&evaluation.hits);
    rules.extend(decode_incomplete_rules(evaluation));
    let (rules, rules_truncated) = bounded_log_values(rules);
    tracing::warn!(
        score = evaluation.score,
        review_threshold = evaluation.review_threshold,
        block_threshold = evaluation.threshold,
        distinct_families = evaluation.distinct_families,
        families = ?families,
        rules = ?rules,
        cache_hit,
        families_truncated,
        rules_truncated,
        source = source.into_str(),
        "guard_review_detected"
    );
}
