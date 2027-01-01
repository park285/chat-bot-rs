use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum Decision {
    Allow,
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, strum::Display, strum::IntoStaticStr)]
#[strum(const_into_str, serialize_all = "snake_case")]
pub enum ReasonCode {
    RoleBlock,
    SecretPattern,
    ProtectedTextOverlap,
    DecodeIncomplete,
    OutputOversize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Evaluation {
    pub reason_codes: Vec<ReasonCode>,
    pub rule_ids: Vec<&'static str>,
    pub output_bytes: usize,
}

impl Evaluation {
    pub(super) const fn new(output_bytes: usize) -> Self {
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

    pub(super) fn add_reason(&mut self, reason: ReasonCode) {
        if !self.reason_codes.contains(&reason) {
            self.reason_codes.push(reason);
        }
    }

    pub(super) fn add_rule(&mut self, id: &'static str, reason: ReasonCode) {
        if !self.rule_ids.contains(&id) {
            self.rule_ids.push(id);
        }
        self.add_reason(reason);
    }

    pub(super) fn into_result(self) -> Result<(), Restricted> {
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
            .map(ReasonCode::into_str)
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
