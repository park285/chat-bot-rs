use std::array;
use std::sync::atomic::{AtomicU64, Ordering};

use super::labels::GroundingStatus;
use super::text::{self, Family};

const TOOL_CALLS: Family = Family::counter(
    "chat_bot_web_search_tool_calls_total",
    "Provider web_search tool calls observed in completion responses.",
);
const GROUNDING: Family = Family::counter(
    "chat_bot_web_search_grounding_total",
    "Pre-generation web search grounding calls by outcome.",
);

pub(super) struct WebSearch {
    tool_calls: AtomicU64,
    grounding: [AtomicU64; 3],
}

impl Default for WebSearch {
    fn default() -> Self {
        Self {
            tool_calls: AtomicU64::new(0),
            grounding: array::from_fn(|_| AtomicU64::new(0)),
        }
    }
}

impl WebSearch {
    pub fn calls(&self, calls: u64) {
        self.tool_calls.fetch_add(calls, Ordering::Relaxed);
    }

    pub fn grounding(&self, status: GroundingStatus) {
        self.grounding[status as usize].fetch_add(1, Ordering::Relaxed);
    }

    pub fn write(&self, out: &mut String) {
        text::counter(out, &TOOL_CALLS, self.tool_calls.load(Ordering::Relaxed));
        GROUNDING.header(out);
        for (status, count) in GroundingStatus::ALL.iter().zip(&self.grounding) {
            let labels = text::labels(&[("status", status.as_str())]);
            let value = count.load(Ordering::Relaxed).to_string();
            text::sample(out, GROUNDING.name, &labels, &value);
        }
    }
}
