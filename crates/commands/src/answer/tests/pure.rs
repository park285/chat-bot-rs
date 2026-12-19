use chatbot_provider::ai::{Message, Role};

use super::super::context::insert_context;

#[test]
fn context_messages_split_instructions_from_data() {
    let mut messages = vec![
        Message::new(Role::System, "s"),
        Message::new(Role::User, "u1"),
        Message::new(Role::Assistant, "a"),
        Message::new(Role::User, "u2"),
    ];
    insert_context(
        &mut messages,
        &[
            Message::new(Role::Developer, "d"),
            Message::new(Role::User, "ctx"),
        ],
    );
    let contents: Vec<&str> = messages
        .iter()
        .map(|message| message.content.as_str())
        .collect();
    assert_eq!(contents, ["s", "d", "u1", "a", "ctx", "u2"]);
}
