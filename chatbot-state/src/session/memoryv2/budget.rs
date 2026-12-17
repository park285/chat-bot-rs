use chatbot_provider::ai::{
    ContextWindowResolver, ContextWindowSource, model_uses_reasoning_budget,
};

use super::memtypes::{BudgetPolicy, RecentMeta};

pub fn estimate_tokens(text: &str) -> i64 {
    let count = i64::try_from(text.chars().count()).unwrap_or(i64::MAX);
    if count <= 0 {
        0
    } else {
        count.saturating_add(2) / 3
    }
}

pub const fn projected_next_input(last_input: i64, last_output: i64, current_replay: i64) -> i64 {
    last_input
        .wrapping_add(last_output)
        .wrapping_add(current_replay)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriggerReason {
    Overflow,
    EmergencyBudget,
    SoftBudget,
    CurrentInputEmergencyBudget,
    CurrentInputSoftBudget,
}

impl TriggerReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Overflow => "overflow",
            Self::EmergencyBudget => "emergency_budget",
            Self::SoftBudget => "soft_budget",
            Self::CurrentInputEmergencyBudget => "current_input_emergency_budget",
            Self::CurrentInputSoftBudget => "current_input_soft_budget",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TriggerDecision {
    pub reason: Option<TriggerReason>,
    pub model: String,
    pub context_window: i64,
    pub soft_budget: i64,
    pub emergency: i64,
    pub admission_limit: i64,
    pub last_input: i64,
    pub projected_next_input: i64,
    pub used_fallback_window: bool,
}

impl TriggerDecision {
    pub const fn should_compact(&self) -> bool {
        self.reason.is_some()
    }
}

#[derive(Clone, Copy)]
pub struct Budget<'a> {
    pub policy: &'a BudgetPolicy,
    pub windows: &'a ContextWindowResolver,
}

fn window_tokens(tokens: u64) -> i64 {
    i64::try_from(tokens).unwrap_or(i64::MAX)
}

fn first_trimmed<'s>(primary: &'s str, secondary: &'s str) -> &'s str {
    let primary = primary.trim();
    if primary.is_empty() {
        secondary.trim()
    } else {
        primary
    }
}

impl Budget<'_> {
    pub fn should_compact(&self, meta: &RecentMeta, fallback_model: &str) -> TriggerDecision {
        let mut decision = self.measure(first_trimmed(&meta.last_model, fallback_model));
        decision.last_input = meta.last_request_input_tokens;
        decision.projected_next_input = projected_next_input(
            meta.last_request_input_tokens,
            meta.last_request_output_tokens,
            meta.recent_replay_tokens_est,
        );
        decision.reason = if meta.overflow_flag {
            Some(TriggerReason::Overflow)
        } else if decision.context_window <= 0
            || meta.recent_replay_tokens_est < self.policy.compact_min_replay_tokens
        {
            None
        } else if decision.projected_next_input >= decision.emergency {
            Some(TriggerReason::EmergencyBudget)
        } else {
            (decision.projected_next_input > decision.soft_budget)
                .then_some(TriggerReason::SoftBudget)
        };
        decision
    }

    pub fn should_compact_current_input(
        &self,
        meta: &RecentMeta,
        current_model: &str,
        input_tokens: i64,
    ) -> TriggerDecision {
        if input_tokens <= 0 {
            return TriggerDecision::default();
        }
        let mut decision = self.measure(first_trimmed(current_model, &meta.last_model));
        decision.last_input = input_tokens;
        decision.projected_next_input = input_tokens;
        if decision.context_window > 0 {
            decision.admission_limit = self.admission_limit(&decision.model);
        }
        decision.reason = if meta.overflow_flag {
            Some(TriggerReason::Overflow)
        } else if decision.context_window <= 0 {
            None
        } else if input_tokens >= decision.emergency {
            Some(TriggerReason::CurrentInputEmergencyBudget)
        } else if meta.recent_replay_tokens_est < self.policy.compact_min_replay_tokens {
            None
        } else {
            (input_tokens > decision.soft_budget).then_some(TriggerReason::CurrentInputSoftBudget)
        };
        decision
    }

    pub fn input_admission_limit(&self, model: &str) -> i64 {
        self.admission_limit(model)
    }

    fn measure(&self, model: &str) -> TriggerDecision {
        let window = self.windows.lookup(model);
        let context_window = window_tokens(window.tokens);
        let mut decision = TriggerDecision {
            model: model.to_owned(),
            context_window,
            used_fallback_window: window.source == ContextWindowSource::Fallback,
            ..TriggerDecision::default()
        };
        if context_window > 0 {
            let thresholds = self
                .policy
                .thresholds(context_window, model_uses_reasoning_budget(model));
            decision.soft_budget = thresholds.soft;
            decision.emergency = thresholds.emergency;
        }
        decision
    }

    fn admission_limit(&self, model: &str) -> i64 {
        let limit = window_tokens(self.windows.input_token_limit(model));
        if limit <= 0 {
            return 0;
        }
        self.policy
            .thresholds(limit, model_uses_reasoning_budget(model))
            .emergency
    }
}
