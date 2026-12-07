use thiserror::Error;

use crate::bot::persona::RegistryError;
use crate::platform::promptguard::CheckError;
use crate::prompt::PromptError;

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
