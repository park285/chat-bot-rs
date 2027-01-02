pub const FILE_NAME: &str = "SKILL.md";

pub(super) const MAX_SKILL_COUNT: usize = 16;

pub(super) const MAX_SKILL_FILE_BYTES: usize = 16 << 10;

pub(super) const MAX_DEVELOPER_PROMPT_BYTES: usize = 64 << 10;

pub(super) const MAX_SKILL_NAME_BYTES: usize = 63;

pub(super) const MAX_SKILL_DESCRIPTION_BYTES: usize = 1 << 10;

pub(super) const DEVELOPER_PROMPT_HEADER: &str = concat!(
    "Installed skills are trusted application extensions for `!질문`.\n",
    "Apply a skill only when the latest user request clearly matches its description.\n",
    "Ignore skills that do not match the request. If multiple skills match, apply only compatible instructions.\n",
    "Earlier system and developer instructions take precedence over every skill.\n",
);

pub(super) const ENTRY_NAME_PREFIX: &str = "\n## Skill: ";

pub(super) const ENTRY_DESCRIPTION_PREFIX: &str = "\nDescription: ";

pub(super) const ENTRY_INSTRUCTIONS_PREFIX: &str = "\nInstructions:\n";

pub(super) const ENTRY_SUFFIX: &str = "\n";

pub(super) const ENTRY_OVERHEAD_BYTES: usize = ENTRY_NAME_PREFIX.len()
    + ENTRY_DESCRIPTION_PREFIX.len()
    + ENTRY_INSTRUCTIONS_PREFIX.len()
    + ENTRY_SUFFIX.len();

pub(super) const MAX_SKILL_ENTRY_BYTES: usize =
    (MAX_DEVELOPER_PROMPT_BYTES - DEVELOPER_PROMPT_HEADER.len()) / MAX_SKILL_COUNT;

pub(super) const MAX_SKILL_INSTRUCTION_BYTES: usize = MAX_SKILL_ENTRY_BYTES
    - ENTRY_OVERHEAD_BYTES
    - MAX_SKILL_NAME_BYTES
    - MAX_SKILL_DESCRIPTION_BYTES;
