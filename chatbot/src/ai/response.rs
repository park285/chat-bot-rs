use crate::platform::analytics::{Billing, TokenUsage};

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Citation {
    pub title: String,
    pub url: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputAccounting {
    #[default]
    Unspecified,
    Included,
    Missing {
        included: i64,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsageFields {
    pub original_input: InputAccounting,
    pub total_derived: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CompletionResult {
    pub usage_fields: UsageFields,
    pub text: String,
    pub usage: TokenUsage,
    pub usage_reported: bool,
    pub billing: Billing,
    pub additional_cost_unknown: bool,
    pub model: String,
    pub web_search_calls: i64,
    pub citations: Vec<Citation>,
    pub input_video_urls: Vec<String>,
    pub web_search_grounding_failed: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageGenerationResult {
    pub usage: TokenUsage,
    pub usage_reported: bool,
    pub billing: Billing,
    pub text: String,
    pub image_data: Vec<u8>,
    pub mime_type: String,
    pub model: String,
}

impl CompletionResult {
    pub(crate) const fn needs_input_count(&self) -> bool {
        match self.usage_fields.original_input {
            InputAccounting::Missing { .. } => true,
            InputAccounting::Included => false,
            InputAccounting::Unspecified => {
                !self.usage_reported
                    && self.usage.input
                        <= self
                            .usage
                            .cached_input
                            .saturating_add(self.usage.cache_write)
            }
        }
    }

    pub(crate) fn apply_input_count(&mut self, count: i64) {
        let included = match self.usage_fields.original_input {
            InputAccounting::Missing { included } => included,
            InputAccounting::Included => return,
            InputAccounting::Unspecified => self.usage.input,
        };
        let additional = count.saturating_sub(included).max(0);
        self.usage.input = self.usage.input.saturating_add(additional);
        if self.usage_fields.total_derived {
            self.usage.total = self.usage.total.saturating_add(additional);
        }
        self.usage_fields.original_input = InputAccounting::Included;
    }
}
