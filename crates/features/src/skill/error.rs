use std::fmt;
use std::io;

use thiserror::Error as DeriveError;

use super::limits::{
    FILE_NAME, MAX_DEVELOPER_PROMPT_BYTES, MAX_SKILL_COUNT, MAX_SKILL_DESCRIPTION_BYTES,
    MAX_SKILL_FILE_BYTES, MAX_SKILL_INSTRUCTION_BYTES, MAX_SKILL_NAME_BYTES,
};

#[derive(Debug, DeriveError)]
pub enum Error {
    #[error("skill directory is required")]
    DirectoryRequired,
    #[error("stat skill directory")]
    StatDirectory(#[source] io::Error),
    #[error("skill directory {0:?} must not be a symlink")]
    DirectorySymlink(String),
    #[error("skill path {0:?} is not a directory")]
    NotDirectory(String),
    #[error("read skill directory")]
    ReadDirectory(#[source] io::Error),
    #[error("skill entry {0:?} must not be a symlink")]
    EntrySymlink(String),
    #[error("skill directory contains unexpected file {0:?}")]
    UnexpectedFile(String),
    #[error("skill directory exceeds the maximum of {} skills", MAX_SKILL_COUNT)]
    TooManyInDirectory,
    #[error("load skill {skill:?}")]
    Load {
        skill: String,
        #[source]
        source: FileError,
    },
    #[error("build skill registry")]
    Build(#[source] RegistryError),
}

#[derive(Debug, DeriveError)]
pub enum FileError {
    #[error("validate directory name: {0}")]
    DirectoryName(NameError),
    #[error("stat {FILE_NAME}")]
    Stat(#[source] io::Error),
    #[error("{FILE_NAME} must not be a symlink")]
    Symlink,
    #[error("{FILE_NAME} is not a regular file")]
    NotRegular,
    #[error("open {FILE_NAME}")]
    Open(#[source] io::Error),
    #[error("{FILE_NAME} exceeds {MAX_SKILL_FILE_BYTES} bytes")]
    TooLarge,
    #[error("read {FILE_NAME}")]
    Read(#[source] io::Error),
    #[error("parse {FILE_NAME}: {FILE_NAME} is not valid UTF-8")]
    InvalidUtf8,
    #[error("parse {FILE_NAME}: {FILE_NAME} contains a NUL byte")]
    Nul,
    #[error("parse {FILE_NAME}: {FILE_NAME} must start with YAML frontmatter")]
    MissingFrontmatter,
    #[error("parse {FILE_NAME}: {FILE_NAME} frontmatter is not closed")]
    UnclosedFrontmatter,
    #[error(
        "parse {FILE_NAME}: decode {FILE_NAME} frontmatter{}",
        .0.as_ref().map_or(": EOF", |_| "")
    )]
    Decode(#[source] Option<yaml_serde::Error>),
    #[error("parse {FILE_NAME}: {FILE_NAME} frontmatter contains multiple YAML documents")]
    MultipleDocuments,
    #[error("parse {FILE_NAME}: decode trailing {FILE_NAME} frontmatter")]
    Trailing(#[source] yaml_serde::Error),
    #[error("parse {FILE_NAME}: validate {FILE_NAME}: {0}")]
    Invalid(Invalid),
    #[error("skill name {name:?} must match directory {directory:?}")]
    NameMismatch { name: String, directory: String },
}

#[derive(Debug, Clone, PartialEq, Eq, DeriveError)]
pub enum RegistryError {
    #[error("skill registry exceeds the maximum of {} skills", MAX_SKILL_COUNT)]
    TooMany,
    #[error("validate skill {0}: {1}")]
    Validate(usize, Invalid),
    #[error("skill name {0:?} is duplicated")]
    Duplicate(String),
    #[error(
        "build developer prompt: installed skill prompt exceeds {} bytes",
        MAX_DEVELOPER_PROMPT_BYTES
    )]
    PromptTooLarge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Invalid {
    Name(NameError),
    BlankDescription,
    DescriptionTooLong,
    BlankInstructions,
    InstructionsTooLong,
    Nul,
}

impl fmt::Display for Invalid {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Name(error) => write!(formatter, "validate skill name: {error}"),
            Self::BlankDescription => formatter.write_str("skill description is blank"),
            Self::DescriptionTooLong => write!(
                formatter,
                "skill description exceeds {MAX_SKILL_DESCRIPTION_BYTES} bytes"
            ),
            Self::BlankInstructions => formatter.write_str("skill instructions are blank"),
            Self::InstructionsTooLong => write!(
                formatter,
                "skill instructions exceed {MAX_SKILL_INSTRUCTION_BYTES} bytes"
            ),
            Self::Nul => formatter.write_str("skill content contains a NUL byte"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NameError {
    Blank,
    TooLong,
    Pattern(String),
}

impl fmt::Display for NameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Blank => formatter.write_str("skill name is blank"),
            Self::TooLong => write!(formatter, "skill name exceeds {MAX_SKILL_NAME_BYTES} bytes"),
            Self::Pattern(name) => write!(
                formatter,
                "skill name {name:?} must use lowercase letters, digits, and single hyphens"
            ),
        }
    }
}
