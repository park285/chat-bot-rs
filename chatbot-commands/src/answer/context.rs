use chatbot_provider::ai::{Message, Role};

pub const fn is_instruction(role: Role) -> bool {
    matches!(role, Role::System | Role::Developer)
}

pub fn insert_context(messages: &mut Vec<Message>, extra: &[Message]) {
    let (instructions, data): (Vec<Message>, Vec<Message>) = extra
        .iter()
        .cloned()
        .partition(|message| is_instruction(message.role));
    if !instructions.is_empty() {
        let at = messages
            .iter()
            .position(|message| !is_instruction(message.role))
            .unwrap_or(messages.len());
        messages.splice(at..at, instructions);
    }
    if !data.is_empty() {
        let at = messages
            .iter()
            .rposition(|message| message.role == Role::User)
            .unwrap_or(messages.len());
        messages.splice(at..at, data);
    }
}
