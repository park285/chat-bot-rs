use chatbot_observability::analytics::{Billing, Observation, Outcome, Recorder, Usage};

use chatbot_provider::ai::attempt::Abandonment;
use chatbot_provider::ai::{CompletionResult, TokenUsage};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Receipt {
    pub usage: TokenUsage,
    pub usage_reported: bool,
    pub input_reported: bool,
    pub billing: Billing,
    pub additional_cost_unknown: bool,
    pub model: String,
    pub search_requests: i64,
}

impl Receipt {
    pub fn new(model: &str) -> Self {
        Self {
            model: model.trim().to_owned(),
            ..Self::default()
        }
    }

    pub fn capture_usage(&mut self, usage: Option<&llm::openai::wire::ResponseUsage>) {
        let usage = usage.map_or_default(llm::Usage::from);
        self.usage = chatbot_provider::ai::token_usage(usage);
        self.usage_reported = usage.input.is_some() && usage.output.is_some();
    }

    pub fn adopt_model(&mut self, model: &str) {
        let model = model.trim();
        if !model.is_empty() {
            model.clone_into(&mut self.model);
        }
    }

    pub fn completion(&self) -> CompletionResult {
        CompletionResult {
            usage: self.usage,
            usage_reported: self.usage_reported,
            usage_fields: chatbot_provider::ai::UsageFields {
                original_input: if self.input_reported {
                    chatbot_provider::ai::InputAccounting::Included
                } else {
                    chatbot_provider::ai::InputAccounting::Missing {
                        included: self.usage.input,
                    }
                },
                total_derived: false,
            },
            billing: self.billing.clone(),
            additional_cost_unknown: self.additional_cost_unknown,
            model: self.model.clone(),
            web_search_calls: self.search_requests,
            ..CompletionResult::default()
        }
    }

    pub fn progress_score(&self) -> (bool, bool, i64, i64) {
        let usage = &self.usage;
        let tokens = usage
            .input
            .saturating_add(usage.output)
            .saturating_add(usage.reasoning_output)
            .max(usage.total);
        (
            self.usage_reported,
            self.input_reported,
            tokens,
            self.search_requests,
        )
    }

    const fn usage(&self) -> Usage {
        let usage = self.usage;
        Usage {
            reported: self.usage_reported,
            input: usage.input,
            output: usage.output,
            cached_input: usage.cached_input,
            cache_write: usage.cache_write,
            reasoning_output: usage.reasoning_output,
        }
    }
}

pub struct Meter<'a> {
    recorder: Option<&'a dyn Recorder>,
    observation: Option<Observation>,
    abandonment: Abandonment,
    pub receipt: Receipt,
}

impl<'a> Meter<'a> {
    pub const fn start(
        recorder: Option<&'a dyn Recorder>,
        observation: Observation,
        receipt: Receipt,
        abandonment: Abandonment,
    ) -> Self {
        Self {
            recorder,
            observation: Some(observation),
            abandonment,
            receipt,
        }
    }

    pub fn finish(mut self, succeeded: bool) {
        self.record(if succeeded {
            Outcome::Succeeded
        } else {
            Outcome::Failed
        });
    }

    fn record(&mut self, outcome: Outcome) {
        let Some(mut observation) = self.observation.take() else {
            return;
        };
        let receipt = &self.receipt;
        if !receipt.model.is_empty() {
            observation.model.clone_from(&receipt.model);
        }
        observation.billing = receipt.billing.clone();
        observation.additional_cost_unknown = receipt.additional_cost_unknown;
        observation.search_requests = receipt.search_requests;
        let observation = observation.finish(receipt.usage(), outcome);
        tracing::info!(
            provider = observation.provider.as_str(),
            operation = observation.operation.as_str(),
            model = observation.model.as_str(),
            outcome = outcome.into_str(),
            input_tokens = observation.usage.input,
            output_tokens = observation.usage.output,
            cached_input_tokens = observation.usage.cached_input,
            reasoning_tokens = observation.usage.reasoning_output,
            elapsed_ms = u64::try_from(observation.duration.as_millis()).unwrap_or(u64::MAX),
            "llm_usage"
        );
        if let Some(recorder) = self.recorder {
            recorder.record(observation);
        }
    }
}

impl Drop for Meter<'_> {
    fn drop(&mut self) {
        let outcome = self.abandonment.outcome();
        self.record(outcome);
    }
}
