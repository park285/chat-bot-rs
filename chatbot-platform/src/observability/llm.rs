use super::family::{CounterVec, Histogram};
use super::llmmetrics::{
    FailureReason, InputTokenPreflight, InputTokenPreflightOutcome, InputTokenPreflightReason,
};
use super::text::Family;

const GENERATION_BUCKETS: [f64; 14] = [
    0.25, 0.5, 1.0, 2.0, 3.0, 5.0, 10.0, 20.0, 30.0, 60.0, 120.0, 180.0, 300.0, 600.0,
];

const GENERATION: Family = Family::histogram(
    "chat_bot_llm_generation_duration_seconds",
    concat!(
        "Latency of successful question answer generation (text and image), from generation start until the answer returns to the pipeline. ",
        "Text questions include separate web search grounding (anthropic_messages mode), per-video length estimation for YouTube inputs, ",
        "input-token preflight and pre-generation compaction, ",
        "the provider stream or completion, promise-only correction, missing input-token fill and waiting for an in-flight progress notice; ",
        "image questions include the provider completion and waiting for an in-flight progress notice, ",
        "plus per-video length estimation, input-token preflight and pre-generation compaction when YouTube video inputs are attached. ",
        "Failed, canceled and timed-out generations are not observed (see chat_bot_llm_generation_failures_total); blocked output is not observed either.",
    ),
);

type PreflightKey = (InputTokenPreflightOutcome, InputTokenPreflightReason);

pub(super) struct Llm {
    failures: CounterVec<(FailureReason,)>,
    preflight: CounterVec<PreflightKey>,
    pub(super) generation: Histogram,
}

impl Default for Llm {
    fn default() -> Self {
        let preflight = CounterVec::new(
            "chat_bot_llm_input_tokens_preflight_total",
            "Input token preflight attempts by bounded outcome and reason; excludes post-generation usage counting.",
        );
        let pairs = InputTokenPreflightOutcome::ALL
            .into_iter()
            .flat_map(|outcome| {
                InputTokenPreflightReason::ALL
                    .into_iter()
                    .filter_map(move |reason| InputTokenPreflight::new(outcome, reason))
            });
        for valid in pairs {
            preflight.add((valid.outcome(), valid.reason()), 0);
        }
        Self {
            failures: CounterVec::new(
                "chat_bot_llm_generation_failures_total",
                "LLM answer generation failures by bounded reason on the !질문 path.",
            ),
            preflight,
            generation: Histogram::new(&GENERATION_BUCKETS),
        }
    }
}

impl Llm {
    pub fn failure(&self, reason: FailureReason) {
        self.failures.add((reason,), 1);
    }

    pub fn preflight(&self, preflight: InputTokenPreflight) {
        self.preflight
            .add((preflight.outcome(), preflight.reason()), 1);
    }

    pub fn write(&self, out: &mut String) {
        self.failures.write(out);
        self.preflight.write(out);
        self.generation.write(out, &GENERATION);
    }
}
