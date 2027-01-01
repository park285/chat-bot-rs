use chatbot_provider::ai::{Message, Role};
use chatbot_session::prompt::Store;

use crate::persona::Registry;

use super::error::SetupError;

const SYSTEM: &str = "bot.system";
const STRUCTURED_SYSTEM: &str = "bot.structured.system";
const DEVELOPER: &str = "bot.structured.developer";
const FINAL_OUTPUT_RULES: &str = "bot.final_output_rules";
const GUIDANCE: [&str; 2] = [
    "bot.structured.developer_guidance.context",
    "bot.structured.developer_guidance.constraints",
];
const GUIDANCE_TITLE: &str = "Answering guidance:";

pub(super) struct Prefix {
    pub(super) messages: Vec<Message>,
    pub(super) personas: Registry,
}

pub(super) fn load(prompts: &Store, personas: &Store, skill: &str) -> Result<Prefix, SetupError> {
    let developer = instruction(prompts, DEVELOPER)?;
    let personas = Registry::new(personas, &developer).map_err(SetupError::Personas)?;
    let system = [
        instruction(prompts, SYSTEM)?,
        instruction(prompts, STRUCTURED_SYSTEM)?,
    ];
    let mut guidance = vec![GUIDANCE_TITLE.to_owned()];
    for key in GUIDANCE {
        guidance.push(instruction(prompts, key)?);
    }
    let mut messages = vec![
        Message::new(Role::System, system.join("\n")),
        Message::new(Role::Developer, developer),
        Message::new(Role::Developer, instruction(prompts, FINAL_OUTPUT_RULES)?),
        Message::new(Role::Developer, guidance.join("\n\n")).cached(),
    ];
    let skill = skill.trim();
    if !skill.is_empty() {
        messages.push(Message::new(Role::Developer, skill).cached());
    }
    Ok(Prefix { messages, personas })
}

fn instruction(prompts: &Store, key: &'static str) -> Result<String, SetupError> {
    let text = prompts.instruction(key).map_err(SetupError::Prompt)?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(SetupError::Blank(key));
    }
    Ok(trimmed.to_owned())
}
