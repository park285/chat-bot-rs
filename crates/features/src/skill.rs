mod definition;
mod error;
mod frontmatter;
mod limits;
mod load;

#[cfg(test)]
mod tests;

pub use definition::Definition;
pub use error::{Error, FileError, Invalid, NameError, RegistryError};
pub use limits::FILE_NAME;
use limits::{
    DEVELOPER_PROMPT_HEADER, ENTRY_DESCRIPTION_PREFIX, ENTRY_INSTRUCTIONS_PREFIX,
    ENTRY_NAME_PREFIX, ENTRY_SUFFIX, MAX_DEVELOPER_PROMPT_BYTES, MAX_SKILL_COUNT,
    MAX_SKILL_FILE_BYTES,
};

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
