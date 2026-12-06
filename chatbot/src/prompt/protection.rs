use std::fmt;

use crate::ai::{Message, Role};
use crate::platform::outputguard::{InvalidProtectedTexts, ProtectedGuard, Restricted};

#[derive(Debug)]
pub struct GenerationProtection {
    guard: ProtectedGuard,
    protected_text_count: usize,
}

#[derive(Debug)]
pub enum ProtectionError {
    NoInstructions,
    InvalidInstructions(InvalidProtectedTexts),
    Canceled,
}

impl fmt::Display for ProtectionError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoInstructions => formatter.write_str(
                "generation protection unavailable: no system or developer instructions",
            ),
            Self::InvalidInstructions(_) => {
                formatter.write_str("generation protection unavailable")
            }
            Self::Canceled => formatter.write_str("generation protection work canceled"),
        }
    }
}

impl std::error::Error for ProtectionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoInstructions | Self::Canceled => None,
            Self::InvalidInstructions(source) => Some(source),
        }
    }
}

impl GenerationProtection {
    pub fn from_messages(messages: &[Message]) -> Result<Self, ProtectionError> {
        let instructions: Vec<&str> = messages
            .iter()
            .filter(|message| matches!(message.role, Role::System | Role::Developer))
            .map(|message| message.content.as_str())
            .collect();
        Self::from_instructions(&instructions)
    }

    pub fn from_instructions<S: AsRef<str>>(instructions: &[S]) -> Result<Self, ProtectionError> {
        let protected: Vec<&str> = instructions
            .iter()
            .map(AsRef::as_ref)
            .filter(|text| !text.trim().is_empty())
            .collect();
        if protected.is_empty() {
            return Err(ProtectionError::NoInstructions);
        }
        let guard =
            ProtectedGuard::bind(&protected).map_err(ProtectionError::InvalidInstructions)?;
        Ok(Self {
            guard,
            protected_text_count: protected.len(),
        })
    }

    pub fn validate(&self, text: &str) -> Result<(), Restricted> {
        self.guard.validate(text)
    }

    pub const fn protected_text_count(&self) -> usize {
        self.protected_text_count
    }
}
