use chatbot_platform::promptguard::CheckError;
use chatbot_state::prompt::PromptError;
use thiserror::Error;

use crate::persona::RegistryError;

#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum SetupError {
    #[error("load composer prompt")]
    Prompt(#[source] PromptError),
    #[error("composer prompt {0:?} is blank")]
    Blank(&'static str),
    #[error("load persona developer prompts")]
    Personas(#[source] RegistryError),
}

#[derive(Clone, Debug, PartialEq, Error)]
pub enum ComposeError {
    #[error("screen prompt bundle")]
    Guard(#[source] CheckError),
    #[error("render time context")]
    Template(#[source] PromptError),
    #[error("current time is outside the supported range")]
    Clock,
}
