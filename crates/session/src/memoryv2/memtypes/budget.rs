pub const DEFAULT_SOFT_BUDGET_RATIO: f64 = 0.55;
pub const DEFAULT_SAFETY_MARGIN: i64 = 4096;
pub const DEFAULT_REASONING_RESERVE: i64 = 25_000;
pub const DEFAULT_NON_REASONING_RESERVE: i64 = 12_000;
pub const DEFAULT_SOFT_HEADROOM: i64 = 4000;
pub const DEFAULT_EMERGENCY_HEADROOM: i64 = 2000;
pub const DEFAULT_TARGET_TAIL_EXCHANGES: i64 = 6;
pub const DEFAULT_TARGET_TAIL_TOKENS: i64 = 2500;
pub const DEFAULT_COMPACT_MIN_REPLAY_TOKENS: i64 = 1000;
pub const DEFAULT_COMPACT_MAX_REPLAY_TOKENS: i64 = 5000;
pub const DEFAULT_MAX_SEQUENTIAL_COMPACTIONS: i64 = 2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BudgetPolicy {
    pub soft_budget_ratio: f64,
    pub safety_margin: i64,
    pub reasoning_reserve: i64,
    pub non_reasoning_reserve: i64,
    pub soft_headroom: i64,
    pub emergency_headroom: i64,
    pub target_tail_exchanges: i64,
    pub target_tail_tokens: i64,
    pub compact_min_replay_tokens: i64,
    pub compact_max_replay_tokens: i64,
    pub max_sequential_compactions: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Thresholds {
    pub hard: i64,
    pub soft: i64,
    pub emergency: i64,
}

impl Default for BudgetPolicy {
    fn default() -> Self {
        Self {
            soft_budget_ratio: DEFAULT_SOFT_BUDGET_RATIO,
            safety_margin: DEFAULT_SAFETY_MARGIN,
            reasoning_reserve: DEFAULT_REASONING_RESERVE,
            non_reasoning_reserve: DEFAULT_NON_REASONING_RESERVE,
            soft_headroom: DEFAULT_SOFT_HEADROOM,
            emergency_headroom: DEFAULT_EMERGENCY_HEADROOM,
            target_tail_exchanges: DEFAULT_TARGET_TAIL_EXCHANGES,
            target_tail_tokens: DEFAULT_TARGET_TAIL_TOKENS,
            compact_min_replay_tokens: DEFAULT_COMPACT_MIN_REPLAY_TOKENS,
            compact_max_replay_tokens: DEFAULT_COMPACT_MAX_REPLAY_TOKENS,
            max_sequential_compactions: DEFAULT_MAX_SEQUENTIAL_COMPACTIONS,
        }
    }
}

impl BudgetPolicy {
    pub fn thresholds(&self, context_window: i64, reasoning: bool) -> Thresholds {
        let reserve = if reasoning && self.reasoning_reserve > self.non_reasoning_reserve {
            self.reasoning_reserve
        } else {
            self.non_reasoning_reserve
        };
        let hard = context_window
            .wrapping_sub(reserve)
            .wrapping_sub(self.safety_margin);
        let scaled = chatbot_platform::numeric::saturating_i64(
            chatbot_platform::numeric::i64_to_f64(context_window) * self.soft_budget_ratio,
        );
        Thresholds {
            hard,
            soft: scaled.min(hard.wrapping_sub(self.soft_headroom)),
            emergency: hard.wrapping_sub(self.emergency_headroom),
        }
    }
}
