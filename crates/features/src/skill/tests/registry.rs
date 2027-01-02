use super::super::{Definition, MAX_DEVELOPER_PROMPT_BYTES, MAX_SKILL_COUNT, Registry};
use crate::skill::limits::MAX_SKILL_DESCRIPTION_BYTES;
use crate::skill::limits::MAX_SKILL_INSTRUCTION_BYTES;
use crate::skill::limits::MAX_SKILL_NAME_BYTES;

fn max_sized(index: usize) -> Definition {
    Definition {
        name: format!("{}{index:03}", "a".repeat(MAX_SKILL_NAME_BYTES - 3)),
        description: "d".repeat(MAX_SKILL_DESCRIPTION_BYTES),
        instructions: "i".repeat(MAX_SKILL_INSTRUCTION_BYTES),
    }
}

fn registry_error(definitions: Vec<Definition>) -> String {
    Registry::new(definitions)
        .err()
        .map_or_default(|error| error.to_string())
}

#[test]
fn worst_case_skill_set_fits_developer_prompt_budget() {
    let registry = Registry::new((0..MAX_SKILL_COUNT).map(max_sized).collect())
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(MAX_SKILL_INSTRUCTION_BYTES, 2947);
    assert!(registry.developer_prompt().len() <= MAX_DEVELOPER_PROMPT_BYTES);
}

#[test]
fn rejects_oversized_fields() {
    let mut description = max_sized(0);
    description.description.push('d');
    let mut instructions = max_sized(0);
    instructions.instructions.push('i');
    let mut name = max_sized(0);
    name.name = "a".repeat(MAX_SKILL_NAME_BYTES + 1);
    assert_eq!(
        [description, instructions, name].map(|definition| registry_error(vec![definition])),
        [
            "validate skill 0: skill description exceeds 1024 bytes",
            "validate skill 0: skill instructions exceed 2947 bytes",
            "validate skill 0: validate skill name: skill name exceeds 63 bytes",
        ]
    );
}

#[test]
fn rejects_duplicates_overflow_and_nul_content() {
    let skill = |name: &str, instructions: &str| Definition {
        name: name.to_owned(),
        description: "D".to_owned(),
        instructions: instructions.to_owned(),
    };
    assert_eq!(
        [
            registry_error(vec![skill("b", "I"), skill(" a ", "I"), skill("a", "I")]),
            registry_error((0..=MAX_SKILL_COUNT).map(max_sized).collect()),
            registry_error(vec![skill("a", "I\0")]),
            registry_error(vec![skill("a--b", "I")]),
        ],
        [
            "skill name \"a\" is duplicated",
            "skill registry exceeds the maximum of 16 skills",
            "validate skill 0: skill content contains a NUL byte",
            "validate skill 0: validate skill name: skill name \"a--b\" must use lowercase letters, digits, and single hyphens",
        ]
    );
    assert_eq!(Registry::new(Vec::new()), Ok(Registry::default()));
}
