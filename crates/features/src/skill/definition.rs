use std::sync::LazyLock;

use regex::Regex;

use super::error::{Invalid, NameError};
use super::limits::{
    MAX_SKILL_DESCRIPTION_BYTES, MAX_SKILL_INSTRUCTION_BYTES, MAX_SKILL_NAME_BYTES,
};

pub(super) static SKILL_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$").expect("skill name pattern compiles")
});

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Definition {
    pub name: String,
    pub description: String,
    pub instructions: String,
}

impl Definition {
    pub(super) fn validated(self) -> Result<Self, Invalid> {
        let definition = Self {
            name: self.name.trim().to_owned(),
            description: self
                .description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            instructions: self.instructions.trim().to_owned(),
        };
        validate_name(&definition.name).map_err(Invalid::Name)?;
        if definition.description.is_empty() {
            return Err(Invalid::BlankDescription);
        }
        if definition.description.len() > MAX_SKILL_DESCRIPTION_BYTES {
            return Err(Invalid::DescriptionTooLong);
        }
        if definition.instructions.is_empty() {
            return Err(Invalid::BlankInstructions);
        }
        if definition.instructions.len() > MAX_SKILL_INSTRUCTION_BYTES {
            return Err(Invalid::InstructionsTooLong);
        }
        if definition.description.contains('\0') || definition.instructions.contains('\0') {
            return Err(Invalid::Nul);
        }
        Ok(definition)
    }
}

pub(super) fn validate_name(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Blank);
    }
    if name.len() > MAX_SKILL_NAME_BYTES {
        return Err(NameError::TooLong);
    }
    if !SKILL_NAME.is_match(name) {
        return Err(NameError::Pattern(name.to_owned()));
    }
    Ok(())
}
