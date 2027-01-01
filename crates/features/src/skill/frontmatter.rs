use serde::Deserialize;
use serde::de::IgnoredAny;

use super::{definition::Definition, error::FileError};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

pub(super) fn parse(raw: &[u8]) -> Result<Definition, FileError> {
    let text = std::str::from_utf8(raw).map_err(|_| FileError::InvalidUtf8)?;
    if text.contains('\0') {
        return Err(FileError::Nul);
    }
    let text = text.replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    if lines.first() != Some(&"---") {
        return Err(FileError::MissingFrontmatter);
    }
    let closing = lines
        .iter()
        .skip(1)
        .position(|line| *line == "---")
        .map(|index| index + 1)
        .ok_or(FileError::UnclosedFrontmatter)?;
    let metadata = decode(&lines[1..closing].join("\n"))?;
    Definition {
        name: metadata.name.unwrap_or_default(),
        description: metadata.description.unwrap_or_default(),
        instructions: lines[closing + 1..].join("\n"),
    }
    .validated()
    .map_err(FileError::Invalid)
}

fn decode(frontmatter: &str) -> Result<Metadata, FileError> {
    let mut documents = yaml_serde::Deserializer::from_str(frontmatter);
    let first = documents.next().ok_or(FileError::Decode(None))?;
    let metadata =
        Option::<Metadata>::deserialize(first).map_err(|error| FileError::Decode(Some(error)))?;
    match documents.next().map(IgnoredAny::deserialize) {
        None => Ok(metadata.unwrap_or_default()),
        Some(Ok(_)) => Err(FileError::MultipleDocuments),
        Some(Err(error)) => Err(FileError::Trailing(error)),
    }
}
