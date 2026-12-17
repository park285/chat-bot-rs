use std::ops::{Add, AddAssign};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TokenUsage {
    pub input: i64,
    pub output: i64,
    pub total: i64,
    pub cached_input: i64,
    pub cache_write: i64,
    pub reasoning_output: i64,
    pub tool_use_input: i64,
}

impl TokenUsage {
    #[must_use]
    pub const fn with_total(mut self) -> Self {
        if self.total <= 0 {
            self.total = self.input.saturating_add(self.output);
        }
        self
    }
}

impl Add for TokenUsage {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            input: self.input.saturating_add(other.input),
            output: self.output.saturating_add(other.output),
            total: self.total.saturating_add(other.total),
            cached_input: self.cached_input.saturating_add(other.cached_input),
            cache_write: self.cache_write.saturating_add(other.cache_write),
            reasoning_output: self.reasoning_output.saturating_add(other.reasoning_output),
            tool_use_input: self.tool_use_input.saturating_add(other.tool_use_input),
        }
    }
}

impl AddAssign for TokenUsage {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}
