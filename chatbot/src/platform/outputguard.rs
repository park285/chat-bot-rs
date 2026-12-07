mod fragments;
mod inspection;
mod protected;
mod rules;
mod surfaces;
#[cfg(test)]
mod tests;
mod token;
mod work;

use std::fmt;

use thiserror::Error;

use self::inspection::{Inspection, inspection_limit};
use self::protected::ProtectedIndex;

const MAX_OUTPUT_BYTES: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Decision {
    Allow,
    Block,
}

impl Decision {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Allow => "allow",
            Self::Block => "block",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReasonCode {
    RoleBlock,
    SecretPattern,
    ProtectedTextOverlap,
    DecodeIncomplete,
    OutputOversize,
}

impl ReasonCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RoleBlock => "role_block",
            Self::SecretPattern => "secret_pattern",
            Self::ProtectedTextOverlap => "protected_text_overlap",
            Self::DecodeIncomplete => "decode_incomplete",
            Self::OutputOversize => "output_oversize",
        }
    }
}

impl fmt::Display for ReasonCode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evaluation {
    pub reason_codes: Vec<ReasonCode>,
    pub rule_ids: Vec<&'static str>,
    pub output_bytes: usize,
}

impl Evaluation {
    const fn new(output_bytes: usize) -> Self {
        Self {
            reason_codes: Vec::new(),
            rule_ids: Vec::new(),
            output_bytes,
        }
    }

    pub const fn decision(&self) -> Decision {
        if self.reason_codes.is_empty() {
            Decision::Allow
        } else {
            Decision::Block
        }
    }

    fn add_reason(&mut self, reason: ReasonCode) {
        if !self.reason_codes.contains(&reason) {
            self.reason_codes.push(reason);
        }
    }

    fn add_rule(&mut self, id: &'static str, reason: ReasonCode) {
        if !self.rule_ids.contains(&id) {
            self.rule_ids.push(id);
        }
        self.add_reason(reason);
    }

    fn into_result(self) -> Result<(), Restricted> {
        match self.decision() {
            Decision::Allow => Ok(()),
            Decision::Block => Err(Restricted(self)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restricted(Evaluation);

impl Restricted {
    pub const fn evaluation(&self) -> &Evaluation {
        &self.0
    }
}

impl fmt::Display for Restricted {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let reasons: Vec<&str> = self
            .0
            .reason_codes
            .iter()
            .map(|reason| reason.as_str())
            .collect();
        write!(
            formatter,
            "reason_codes=[{}] rule_ids=[{}]: outputguard: generated answer contains restricted output",
            reasons.join(" "),
            self.0.rule_ids.join(" ")
        )
    }
}

impl std::error::Error for Restricted {}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
#[error("outputguard: invalid protected texts")]
pub struct InvalidProtectedTexts;

pub fn check(text: &str) -> Evaluation {
    evaluate(text, None)
}

pub fn validate(text: &str) -> Result<(), Restricted> {
    check(text).into_result()
}

pub struct ProtectedGuard {
    index: ProtectedIndex,
}

impl ProtectedGuard {
    pub fn bind<S: AsRef<str>>(protected_texts: &[S]) -> Result<Self, InvalidProtectedTexts> {
        ProtectedIndex::new(protected_texts).map(|index| Self { index })
    }

    pub fn check(&self, text: &str) -> Evaluation {
        evaluate(text, Some(&self.index))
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

fn evaluate(text: &str, index: Option<&ProtectedIndex>) -> Evaluation {
    let mut evaluation = Evaluation::new(text.len());
    if text.len() > MAX_OUTPUT_BYTES {
        evaluation.add_reason(ReasonCode::OutputOversize);
        return evaluation;
    }
    Inspection::new(index, inspection_limit(text)).run(text, &mut evaluation);
    evaluation
}
