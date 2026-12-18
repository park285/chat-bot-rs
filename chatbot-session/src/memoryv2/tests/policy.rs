use std::collections::BTreeMap;

use chatbot_provider::ai::{ContextWindowResolver, model_uses_reasoning_budget};

use super::super::memtypes::{BudgetPolicy, CanonicalState, Item, RecentMeta, Thresholds};
use super::super::{
    Budget, PRIORITY_HIGH, PRIORITY_NORMAL, PrefixTargets, PrunePolicy, STATUS_ACTIVE,
    STATUS_RESOLVED, TriggerReason, choose_prefix_to_compact, estimate_tokens,
    projected_next_input, prune_state,
};
use super::turn;

const UNKNOWN_MODEL: &str = "unknown-model";
const TERRA: &str = "gpt-5.6-terra";

fn fallback(window: u64) -> ContextWindowResolver {
    ContextWindowResolver::new(&BTreeMap::new(), Some(window))
}

fn usage(input: i64, output: i64, replay: i64) -> RecentMeta {
    RecentMeta {
        last_request_input_tokens: input,
        last_request_output_tokens: output,
        recent_replay_tokens_est: replay,
        ..RecentMeta::default()
    }
}

fn tight_policy() -> BudgetPolicy {
    BudgetPolicy {
        soft_budget_ratio: 0.5,
        safety_margin: 0,
        non_reasoning_reserve: 0,
        soft_headroom: 0,
        emergency_headroom: 1000,
        compact_min_replay_tokens: 1000,
        ..BudgetPolicy::default()
    }
}

#[test]
fn default_thresholds_and_projection_are_pinned() {
    let policy = BudgetPolicy::default();
    assert_eq!(
        policy.thresholds(100_000, false),
        Thresholds {
            hard: 83_904,
            soft: 55_000,
            emergency: 81_904
        }
    );
    assert_eq!(
        policy.thresholds(100_000, true),
        Thresholds {
            hard: 70_904,
            soft: 55_000,
            emergency: 68_904
        }
    );
    assert_eq!(projected_next_input(2100, 400, 300), 2800);
}

#[test]
fn should_compact_applies_soft_budget_and_replay_minimum() {
    let policy = BudgetPolicy::default();
    let windows = fallback(32_000);
    let budget = Budget {
        policy: &policy,
        windows: &windows,
    };
    let cases = [
        (usage(10_000, 300, 1000), None),
        (usage(10_500, 500, 1000), Some(TriggerReason::SoftBudget)),
        (usage(12_000, 0, 999), None),
        (usage(11_000, 600, 1000), Some(TriggerReason::SoftBudget)),
    ];
    for (meta, want) in cases {
        assert_eq!(budget.should_compact(&meta, UNKNOWN_MODEL).reason, want);
    }
    let overflow = RecentMeta {
        overflow_flag: true,
        ..usage(1, 0, 0)
    };
    assert_eq!(
        budget.should_compact(&overflow, UNKNOWN_MODEL).reason,
        Some(TriggerReason::Overflow)
    );
}

#[test]
fn should_compact_reports_fallback_and_unknown_windows() {
    let policy = BudgetPolicy::default();
    let windows = fallback(54_321);
    let budget = Budget {
        policy: &policy,
        windows: &windows,
    };
    let decision = budget.should_compact(&usage(1000, 0, 1200), "");
    assert!(decision.used_fallback_window);
    assert_eq!(decision.context_window, 54_321);

    let unknown = fallback(0);
    let budget = Budget {
        policy: &policy,
        windows: &unknown,
    };
    let huge = usage(999_999, 999_999, 999_999);
    let decision = budget.should_compact(&huge, UNKNOWN_MODEL);
    assert!(!decision.should_compact() && decision.context_window == 0);
    let current = budget.should_compact_current_input(&huge, UNKNOWN_MODEL, 999_999);
    assert!(!current.should_compact() && current.context_window == 0);

    let overflow = RecentMeta {
        overflow_flag: true,
        ..usage(1, 0, 0)
    };
    for decision in [
        budget.should_compact(&overflow, UNKNOWN_MODEL),
        budget.should_compact_current_input(&overflow, UNKNOWN_MODEL, 1),
    ] {
        assert_eq!(decision.reason, Some(TriggerReason::Overflow));
        assert_eq!(decision.context_window, 0);
    }
}

#[test]
fn terra_soft_and_emergency_boundaries_are_pinned() {
    let policy = BudgetPolicy {
        safety_margin: 0,
        non_reasoning_reserve: 0,
        ..BudgetPolicy::default()
    };
    assert_eq!(
        policy.thresholds(257_000, model_uses_reasoning_budget(TERRA)),
        Thresholds {
            hard: 232_000,
            soft: 141_350,
            emergency: 230_000
        }
    );
    let windows = ContextWindowResolver::default();
    let budget = Budget {
        policy: &policy,
        windows: &windows,
    };
    let at_soft = budget.should_compact(&usage(140_350, 0, 1000), TERRA);
    assert_eq!(
        (at_soft.context_window, at_soft.soft_budget, at_soft.reason),
        (257_000, 141_350, None)
    );
    let above = budget.should_compact(&usage(140_351, 0, 1000), TERRA);
    assert_eq!(above.reason, Some(TriggerReason::SoftBudget));
    assert_eq!(above.projected_next_input, 141_351);

    let short = usage(0, 0, policy.compact_min_replay_tokens - 1);
    let below = budget.should_compact_current_input(&short, TERRA, 229_999);
    assert_eq!((below.emergency, below.reason), (230_000, None));
    assert_eq!(
        budget
            .should_compact_current_input(&short, TERRA, 230_000)
            .reason,
        Some(TriggerReason::CurrentInputEmergencyBudget)
    );
}

#[test]
fn terra_uses_default_reasoning_reserve() {
    let policy = BudgetPolicy::default();
    assert_eq!(
        policy.thresholds(257_000, model_uses_reasoning_budget(TERRA)),
        Thresholds {
            hard: 227_904,
            soft: 141_350,
            emergency: 225_904
        }
    );
    let windows = ContextWindowResolver::default();
    let budget = Budget {
        policy: &policy,
        windows: &windows,
    };
    let short = usage(0, 0, policy.compact_min_replay_tokens - 1);
    assert_eq!(
        budget
            .should_compact_current_input(&short, TERRA, 225_903)
            .reason,
        None
    );
    assert_eq!(
        budget
            .should_compact_current_input(&short, TERRA, 225_904)
            .reason,
        Some(TriggerReason::CurrentInputEmergencyBudget)
    );
}

#[test]
fn current_input_uses_actual_input_and_current_model() {
    let policy = tight_policy();
    let windows = fallback(32_000);
    let budget = Budget {
        policy: &policy,
        windows: &windows,
    };
    let replayed = usage(1, 0, 5000);
    assert_eq!(
        budget
            .should_compact_current_input(&replayed, UNKNOWN_MODEL, 6000)
            .reason,
        None
    );
    assert_eq!(
        budget
            .should_compact_current_input(&replayed, UNKNOWN_MODEL, 17_000)
            .reason,
        Some(TriggerReason::CurrentInputSoftBudget)
    );
    let short = usage(0, 0, 999);
    assert_eq!(
        budget
            .should_compact_current_input(&short, UNKNOWN_MODEL, 31_500)
            .reason,
        Some(TriggerReason::CurrentInputEmergencyBudget)
    );
    let known = ContextWindowResolver::default();
    let budget = Budget {
        policy: &policy,
        windows: &known,
    };
    let snapshot = RecentMeta {
        last_model: "claude-opus-4-1".to_owned(),
        ..short
    };
    let decision = budget.should_compact_current_input(&snapshot, "gpt-5.5", 271_800);
    assert_eq!(
        decision.reason,
        Some(TriggerReason::CurrentInputEmergencyBudget)
    );
    assert_eq!(
        (decision.model.as_str(), decision.context_window),
        ("gpt-5.5", 272_000)
    );
}

#[test]
fn prefix_keeps_tail_and_returns_oversized_heads() {
    let tail = [
        turn(1, 1, 400),
        turn(2, 1, 200),
        turn(3, 2, 500),
        turn(4, 2, 300),
        turn(5, 3, 400),
        turn(6, 3, 300),
    ];
    let targets = |tail_exchanges, tail_tokens, min_replay, max_replay| PrefixTargets {
        tail_exchanges,
        tail_tokens,
        min_replay,
        max_replay,
    };
    let first = choose_prefix_to_compact(&tail, targets(2, 1500, 500, 2000));
    let ids: Vec<i64> = first.turns.iter().map(|turn| turn.turn_id).collect();
    assert_eq!((ids, first.replay), (vec![1, 2], 600));

    let single = [turn(1, 1, 6000), turn(2, 2, 300), turn(3, 2, 300)];
    let oversized = choose_prefix_to_compact(&single, targets(1, 1000, 1000, 5000));
    assert_eq!((oversized.turns.len(), oversized.replay), (1, 6000));

    let pair = [
        turn(1, 1, 2600),
        turn(2, 1, 2600),
        turn(3, 2, 300),
        turn(4, 2, 300),
    ];
    let exchange = choose_prefix_to_compact(&pair, targets(1, 1000, 1000, 5000));
    assert_eq!((exchange.turns.len(), exchange.replay), (2, 5200));
}

#[test]
fn estimator_counts_characters_by_three() {
    assert_eq!(estimate_tokens(""), 0);
    assert_eq!(estimate_tokens("abcdef"), 2);
    assert_eq!(estimate_tokens("안녕하세요"), 2);
}

#[test]
fn prune_archives_overflowing_active_items() {
    let fact = |id: &str, status: &str, priority: &str, touched| Item {
        id: id.to_owned(),
        text: id.to_owned(),
        status: status.to_owned(),
        priority: priority.to_owned(),
        last_touched_turn_id: touched,
        evidence_turn_ids: Vec::new(),
    };
    let mut state = CanonicalState {
        facts: vec![
            fact("fact_001", STATUS_ACTIVE, PRIORITY_HIGH, 9),
            fact("fact_002", STATUS_ACTIVE, PRIORITY_NORMAL, 8),
            fact("fact_003", STATUS_ACTIVE, PRIORITY_NORMAL, 7),
            fact("fact_004", STATUS_RESOLVED, PRIORITY_NORMAL, 6),
        ],
        ..CanonicalState::default()
    };
    prune_state(
        &mut state,
        PrunePolicy {
            active_cap: 1,
            inactive_cap: 1,
        },
    );
    let kept: Vec<(&str, &str)> = state
        .facts
        .iter()
        .map(|item| (item.id.as_str(), item.status.as_str()))
        .collect();
    assert_eq!(
        kept,
        [("fact_001", STATUS_ACTIVE), ("fact_004", STATUS_RESOLVED)]
    );
}
