mod error;
mod frontmatter;
mod load;

#[cfg(test)]
mod tests;

use std::sync::LazyLock;

use regex::Regex;

pub use error::{Error, FileError, Invalid, NameError, RegistryError};

pub const FILE_NAME: &str = "SKILL.md";

const MAX_SKILL_COUNT: usize = 16;
const MAX_SKILL_FILE_BYTES: usize = 16 << 10;
const MAX_DEVELOPER_PROMPT_BYTES: usize = 64 << 10;
const MAX_SKILL_NAME_BYTES: usize = 63;
const MAX_SKILL_DESCRIPTION_BYTES: usize = 1 << 10;

const DEVELOPER_PROMPT_HEADER: &str = concat!(
    "Installed skills are trusted application extensions for `!질문`.\n",
    "Apply a skill only when the latest user request clearly matches its description.\n",
    "Ignore skills that do not match the request. If multiple skills match, apply only compatible instructions.\n",
    "Earlier system and developer instructions take precedence over every skill.\n",
);

const ENTRY_NAME_PREFIX: &str = "\n## Skill: ";
const ENTRY_DESCRIPTION_PREFIX: &str = "\nDescription: ";
const ENTRY_INSTRUCTIONS_PREFIX: &str = "\nInstructions:\n";
const ENTRY_SUFFIX: &str = "\n";

const ENTRY_OVERHEAD_BYTES: usize = ENTRY_NAME_PREFIX.len()
    + ENTRY_DESCRIPTION_PREFIX.len()
    + ENTRY_INSTRUCTIONS_PREFIX.len()
    + ENTRY_SUFFIX.len();
const MAX_SKILL_ENTRY_BYTES: usize =
    (MAX_DEVELOPER_PROMPT_BYTES - DEVELOPER_PROMPT_HEADER.len()) / MAX_SKILL_COUNT;
const MAX_SKILL_INSTRUCTION_BYTES: usize = MAX_SKILL_ENTRY_BYTES
    - ENTRY_OVERHEAD_BYTES
    - MAX_SKILL_NAME_BYTES
    - MAX_SKILL_DESCRIPTION_BYTES;

static SKILL_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-z0-9]+(?:-[a-z0-9]+)*$").expect("skill name pattern compiles")
});

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Definition {
    pub name: String,
    pub description: String,
    pub instructions: String,
}

impl Definition {
    fn validated(self) -> Result<Self, Invalid> {
        let definition = Self {
            name: self.name.trim().to_owned(),
            description: self
                .description
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" "),
            instructions: self.instructions.trim().to_owned(),
        };
        validate_name(&definition.name).map_err(Invalid::Name)?;
        if definition.description.is_empty() {
            return Err(Invalid::BlankDescription);
        }
        if definition.description.len() > MAX_SKILL_DESCRIPTION_BYTES {
            return Err(Invalid::DescriptionTooLong);
        }
        if definition.instructions.is_empty() {
            return Err(Invalid::BlankInstructions);
        }
        if definition.instructions.len() > MAX_SKILL_INSTRUCTION_BYTES {
            return Err(Invalid::InstructionsTooLong);
        }
        if definition.description.contains('\0') || definition.instructions.contains('\0') {
            return Err(Invalid::Nul);
        }
        Ok(definition)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Registry {
    definitions: Vec<Definition>,
    developer_prompt: String,
}

impl Registry {
    pub fn new(definitions: Vec<Definition>) -> Result<Self, RegistryError> {
        if definitions.len() > MAX_SKILL_COUNT {
            return Err(RegistryError::TooMany);
        }
        let mut definitions = definitions
            .into_iter()
            .enumerate()
            .map(|(index, definition)| {
                definition
                    .validated()
                    .map_err(|invalid| RegistryError::Validate(index, invalid))
            })
            .collect::<Result<Vec<_>, _>>()?;
        definitions.sort_by(|left, right| left.name.cmp(&right.name));
        if let Some([_, repeated]) = definitions
            .array_windows()
            .find(|[first, second]| first.name == second.name)
        {
            return Err(RegistryError::Duplicate(repeated.name.clone()));
        }
        let developer_prompt = developer_prompt(&definitions)?;
        Ok(Self {
            definitions,
            developer_prompt,
        })
    }

    pub fn load_dir(raw_dir: &str) -> Result<Self, Error> {
        load::load_dir(raw_dir)
    }

    pub fn definitions(&self) -> &[Definition] {
        &self.definitions
    }

    pub fn developer_prompt(&self) -> &str {
        &self.developer_prompt
    }
}

fn validate_name(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Blank);
    }
    if name.len() > MAX_SKILL_NAME_BYTES {
        return Err(NameError::TooLong);
    }
    if !SKILL_NAME.is_match(name) {
        return Err(NameError::Pattern(name.to_owned()));
    }
    Ok(())
}

fn developer_prompt(definitions: &[Definition]) -> Result<String, RegistryError> {
    if definitions.is_empty() {
        return Ok(String::new());
    }
    let mut prompt = String::from(DEVELOPER_PROMPT_HEADER);
    for definition in definitions {
        for part in [
            ENTRY_NAME_PREFIX,
            &definition.name,
            ENTRY_DESCRIPTION_PREFIX,
            &definition.description,
            ENTRY_INSTRUCTIONS_PREFIX,
            &definition.instructions,
            ENTRY_SUFFIX,
        ] {
            prompt.push_str(part);
        }
    }
    if prompt.len() > MAX_DEVELOPER_PROMPT_BYTES {
        return Err(RegistryError::PromptTooLarge);
    }
    Ok(prompt.trim().to_owned())
}
