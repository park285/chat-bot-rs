mod evaluation;
mod fragments;
mod inspection;
mod protected;
mod rules;
mod surfaces;
#[cfg(test)]
mod tests;
mod work;

use std::fmt;

pub use evaluation::{Decision, Evaluation, ReasonCode, Restricted};
pub use protected::InvalidProtectedTexts;

use self::inspection::{Inspection, inspection_limit};
use self::protected::ProtectedIndex;

const MAX_OUTPUT_BYTES: usize = 1 << 20;

pub struct ProtectedGuard {
    index: ProtectedIndex,
}

impl ProtectedGuard {
    pub fn bind<S: AsRef<str>>(protected_texts: &[S]) -> Result<Self, InvalidProtectedTexts> {
        ProtectedIndex::new(protected_texts).map(|index| Self { index })
    }

    pub fn check(&self, text: &str) -> Evaluation {
        let mut evaluation = Evaluation::new(text.len());
        if text.len() > MAX_OUTPUT_BYTES {
            evaluation.add_reason(ReasonCode::OutputOversize);
            return evaluation;
        }
        Inspection::new(&self.index, inspection_limit(text)).run(text, &mut evaluation);
        evaluation
    }

    pub fn validate(&self, text: &str) -> Result<(), Restricted> {
        self.check(text).into_result()
    }
}

impl fmt::Debug for ProtectedGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ProtectedGuard(redacted)")
    }
}
