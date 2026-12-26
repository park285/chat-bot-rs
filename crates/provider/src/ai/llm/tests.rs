use super::{
    InstructionProfile, OutputError, SequenceError, SequenceViolation, adapt_instruction_messages,
};
use crate::ai::{Message, Role};

const PROFILES: [(InstructionProfile, Role); 2] = [
    (InstructionProfile::OpenAi, Role::Developer),
    (InstructionProfile::System, Role::System),
];

fn message(role: Role, content: &str, cached: bool) -> Message {
    Message {
        role,
        content: content.to_owned(),
        cache_breakpoint: cached,
    }
}

fn plain(role: Role, content: &str) -> Message {
    message(role, content, false)
}

#[test]
fn layers_are_labelled_per_profile() {
    let messages = [
        plain(Role::System, "invariant one"),
        plain(Role::System, "invariant two"),
        plain(Role::Developer, "developer one"),
        plain(Role::Developer, "developer two"),
        plain(Role::User, "question"),
        plain(Role::Assistant, "answer"),
    ];
    for (profile, role) in PROFILES {
        let want = vec![
            plain(
                role,
                "[APPLICATION INVARIANTS]\ninvariant one\n\ninvariant two",
            ),
            plain(
                role,
                "[DEVELOPER INSTRUCTIONS]\ndeveloper one\n\ndeveloper two",
            ),
            plain(Role::User, "question"),
            plain(Role::Assistant, "answer"),
        ];
        assert_eq!(
            adapt_instruction_messages(&messages, profile),
            Ok(want),
            "{profile:?}"
        );
    }
}

#[test]
fn cache_breakpoints_survive_every_profile() {
    for (system, developer) in [(false, false), (true, false), (false, true), (true, true)] {
        let messages = [
            message(Role::System, "invariant", system),
            message(Role::Developer, "developer", developer),
            message(Role::User, "question", true),
            plain(Role::Assistant, "answer"),
        ];
        for (profile, role) in PROFILES {
            let want = vec![
                message(role, "[APPLICATION INVARIANTS]\ninvariant", system),
                message(role, "[DEVELOPER INSTRUCTIONS]\ndeveloper", developer),
                message(Role::User, "question", true),
                plain(Role::Assistant, "answer"),
            ];
            assert_eq!(adapt_instruction_messages(&messages, profile), Ok(want));
        }
    }
}

#[test]
fn every_profile_splits_layers_at_each_cache_breakpoint() {
    let messages = [
        message(Role::System, "invariant one", true),
        plain(Role::System, "invariant two"),
        message(Role::System, "invariant three", true),
        message(Role::Developer, "persona-independent", true),
        message(Role::Developer, "persona-specific", true),
        plain(Role::Developer, "runtime context"),
        message(Role::User, "question", true),
    ];
    for (profile, role) in PROFILES {
        let want = vec![
            message(role, "[APPLICATION INVARIANTS]\ninvariant one", true),
            message(role, "invariant two\n\ninvariant three", true),
            message(role, "[DEVELOPER INSTRUCTIONS]\npersona-independent", true),
            message(role, "persona-specific", true),
            plain(role, "runtime context"),
            message(Role::User, "question", true),
        ];
        assert_eq!(
            adapt_instruction_messages(&messages, profile),
            Ok(want),
            "{profile:?}"
        );
    }
}

#[test]
fn profiles_omit_a_missing_section() {
    for (profile, role) in PROFILES {
        for (input, content) in [
            (Role::System, "[APPLICATION INVARIANTS]\ninvariant"),
            (Role::Developer, "[DEVELOPER INSTRUCTIONS]\ninvariant"),
        ] {
            let got = adapt_instruction_messages(&[plain(input, "invariant")], profile);
            assert_eq!(got, Ok(vec![plain(role, content)]), "{input:?} {profile:?}");
        }
    }
}

#[test]
fn blank_layers_are_omitted() {
    let messages = [
        message(Role::System, " \t\n", true),
        message(Role::Developer, "", true),
        plain(Role::User, "question"),
    ];
    for (profile, _) in PROFILES {
        let got = adapt_instruction_messages(&messages, profile);
        assert_eq!(got, Ok(vec![plain(Role::User, "question")]), "{profile:?}");
    }
}

#[test]
fn adapting_history_preserves_whitespace_and_empty_turns() {
    let messages = [
        plain(Role::User, "  질문  "),
        message(Role::Assistant, " \n ", true),
    ];
    for (profile, _) in PROFILES {
        assert_eq!(
            adapt_instruction_messages(&messages, profile).unwrap(),
            messages
        );
    }
}

#[test]
fn out_of_order_instructions_are_rejected() {
    let cases = [
        (
            Role::Developer,
            Role::System,
            SequenceViolation::InvariantAfterDeveloper,
        ),
        (
            Role::User,
            Role::System,
            SequenceViolation::InvariantAfterHistory,
        ),
        (
            Role::Assistant,
            Role::Developer,
            SequenceViolation::DeveloperAfterHistory,
        ),
    ];
    for (first, second, violation) in cases {
        let messages = [plain(first, "first"), plain(second, "second")];
        let want = Err(SequenceError {
            index: 1,
            violation,
        });
        for (profile, _) in PROFILES {
            assert_eq!(adapt_instruction_messages(&messages, profile), want);
        }
    }
    let error = SequenceError {
        index: 3,
        violation: SequenceViolation::InvariantAfterDeveloper,
    };
    assert_eq!(
        error.to_string(),
        "llm: invalid instruction sequence: invariant at index 3 follows developer"
    );
}

#[test]
fn output_errors_keep_their_text() {
    assert_eq!(OutputError::Empty.to_string(), "llm: openai empty output");
    assert_eq!(
        OutputError::Refusal.to_string(),
        "llm: openai refusal output"
    );
}
