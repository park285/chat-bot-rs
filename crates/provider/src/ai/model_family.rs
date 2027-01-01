use chatbot_platform::plaintext;

pub(super) const GPT56_PREFIX: &str = "gpt-5.6";

pub(super) const CLAUDE_PREFIX: &str = "claude-";

pub(super) const REASONING_HINTS: [&str; 3] = ["thinking", "reasoning", "codex"];

pub fn is_gpt56_family(model: &str) -> bool {
    normalized_model(model).starts_with(GPT56_PREFIX)
}

pub fn is_claude_family(model: &str) -> bool {
    normalized_model(model).starts_with(CLAUDE_PREFIX)
}

pub fn model_uses_reasoning_budget(model: &str) -> bool {
    let normalized = normalized_model(model);
    !normalized.is_empty()
        && (normalized.starts_with(GPT56_PREFIX)
            || normalized.starts_with(CLAUDE_PREFIX)
            || REASONING_HINTS.iter().any(|hint| normalized.contains(hint)))
}

pub(super) fn normalized_model(model: &str) -> String {
    plaintext::lower(model.trim())
}
