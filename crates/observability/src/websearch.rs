use std::sync::atomic::{AtomicU64, Ordering};

use super::text::{self, Family};

const TOOL_CALLS: Family = Family::counter(
    "chat_bot_web_search_tool_calls_total",
    "Provider web_search tool calls observed in completion responses.",
);

#[derive(Default)]
pub struct WebSearch {
    tool_calls: AtomicU64,
}

impl WebSearch {
    pub fn calls(&self, calls: u64) {
        self.tool_calls.fetch_add(calls, Ordering::Relaxed);
    }

    pub fn write(&self, out: &mut String) {
        text::counter(out, &TOOL_CALLS, self.tool_calls.load(Ordering::Relaxed));
    }
}
