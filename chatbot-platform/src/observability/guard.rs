use super::family::CounterVec;
use super::labels::{CacheHit, EscalationStage, GuardDecision, GuardEvaluation, GuardSource};

pub(super) struct Guard {
    evaluations: CounterVec<(GuardSource, GuardDecision, CacheHit)>,
    escalation_fail_open: CounterVec<(EscalationStage,)>,
}

impl Default for Guard {
    fn default() -> Self {
        Self {
            evaluations: CounterVec::new(
                "chat_bot_guard_evaluations_total",
                "Prompt guard evaluations by bounded source, decision, and cache result.",
            ),
            escalation_fail_open: CounterVec::new(
                "chat_bot_guard_escalation_fail_open_total",
                "Abuse-escalation checks that let the request through because the tracker backend failed, by stage.",
            ),
        }
    }
}

impl Guard {
    pub fn evaluation(&self, evaluation: GuardEvaluation) {
        let key = (
            evaluation.source,
            evaluation.decision,
            CacheHit(evaluation.cache_hit),
        );
        self.evaluations.add(key, 1);
    }

    pub fn escalation_fail_open(&self, stage: EscalationStage) {
        self.escalation_fail_open.add((stage,), 1);
    }

    pub fn write(&self, out: &mut String) {
        self.evaluations.write(out);
        self.escalation_fail_open.write(out);
    }
}
