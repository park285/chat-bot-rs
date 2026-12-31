#[cfg(test)]
mod tests;

use llm::openai::stream;

use super::error::{Error, Malformed};

pub const MAX_TEXT_BYTES: usize = 1 << 20;
const REFUSAL_CODES: [&str; 2] = ["moderation_blocked", "image_content_policy_violation"];

impl From<stream::Error> for Error {
    fn from(error: stream::Error) -> Self {
        match error {
            stream::Error::Event => Self::Malformed(Malformed::Event),
            stream::Error::Order => Self::Malformed(Malformed::EventOrder),
            stream::Error::Delta => Self::Malformed(Malformed::Delta),
            stream::Error::Failed { reason, .. } => Self::StreamFailed(reason),
        }
    }
}

pub fn refusal_from_code(code: Option<&str>) -> Option<String> {
    code.filter(|code| REFUSAL_CODES.contains(code))
        .map(str::to_owned)
}

#[derive(Debug, Default)]
pub struct Bounded(String);

impl Bounded {
    pub fn push(&mut self, delta: &str) -> Result<(), Error> {
        if delta.len() > MAX_TEXT_BYTES - self.0.len() {
            return Err(Error::OutputTooLarge);
        }
        self.0.push_str(delta);
        Ok(())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }
}
