use std::fmt;

use chatbot_platform::plaintext::{self, fold_eq_ascii};

use super::Format;

const MAX_FILE_NAME_BYTES: usize = 180;
const FORBIDDEN_FILE_NAME_CHARS: [char; 4] = ['/', '\\', '"', ';'];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Contract {
    pub(super) format: Format,
    pub(super) extension: &'static str,
    pub(super) content_type: &'static str,
}

const HTML: Contract = Contract {
    format: Format::Html,
    extension: ".html",
    content_type: "text/html",
};
const TXT: Contract = Contract {
    format: Format::Txt,
    extension: ".txt",
    content_type: "text/plain",
};
const CSV: Contract = Contract {
    format: Format::Csv,
    extension: ".csv",
    content_type: "text/csv",
};

const fn code(extension: &'static str, content_type: &'static str) -> Contract {
    Contract {
        format: Format::Code,
        extension,
        content_type,
    }
}

const CODE: [(&str, Contract); 14] = [
    ("bash", code(".sh", "text/x-shellscript")),
    ("c", code(".c", "text/x-c")),
    ("cpp", code(".cpp", "text/x-c++src")),
    ("csharp", code(".cs", "text/x-csharp")),
    ("go", code(".go", "text/x-go")),
    ("java", code(".java", "text/x-java-source")),
    ("javascript", code(".js", "text/javascript")),
    ("json", code(".json", "application/json")),
    ("markdown", code(".md", "text/markdown")),
    ("python", code(".py", "text/x-python")),
    ("rust", code(".rs", "text/x-rust")),
    ("sql", code(".sql", "application/sql")),
    ("typescript", code(".ts", "text/typescript")),
    ("yaml", code(".yaml", "application/yaml")),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileNameError {
    Required,
    TooLong,
    ForbiddenCharacter,
    ControlCharacter,
    Extension(&'static str),
}

impl fmt::Display for FileNameError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let shape = "validate file name shape";
        match self {
            Self::Required => write!(formatter, "{shape}: file name is required"),
            Self::TooLong => write!(
                formatter,
                "{shape}: file name exceeds {MAX_FILE_NAME_BYTES} bytes"
            ),
            Self::ForbiddenCharacter => {
                write!(
                    formatter,
                    "{shape}: file name contains a forbidden character"
                )
            }
            Self::ControlCharacter => write!(
                formatter,
                "{shape}: file name contains a control or bidi formatting character"
            ),
            Self::Extension(extension) => {
                write!(formatter, "file name extension must be {extension:?}")
            }
        }
    }
}

fn code_for_language(language: &str) -> Option<Contract> {
    CODE.iter()
        .find(|(name, _)| *name == language)
        .map(|(_, contract)| *contract)
}

fn code_for_file_name(file_name: &str) -> Option<Contract> {
    let extension = extension(file_name);
    CODE.iter()
        .map(|(_, contract)| *contract)
        .find(|contract| extension.eq_ignore_ascii_case(contract.extension))
}

pub(super) fn generated(format: Format, language: &str, file_name: &str) -> Contract {
    match format {
        Format::Html => HTML,
        Format::Txt => TXT,
        Format::Csv => CSV,
        Format::Code => code_for_language(&plaintext::lower(language.trim()))
            .or_else(|| code_for_file_name(file_name))
            .unwrap_or(TXT),
    }
}

pub(super) fn restored(format: Format, file_name: &str) -> Option<Contract> {
    match format {
        Format::Html => Some(HTML),
        Format::Txt => Some(TXT),
        Format::Csv => Some(CSV),
        Format::Code => code_for_file_name(file_name),
    }
}

pub(super) fn normalize_file_name(file_name: &str, expected: &'static str) -> String {
    let fallback = || format!("artifact{expected}");
    if validate_shape(file_name).is_err() {
        return fallback();
    }
    let extension = extension(file_name);
    if fold_eq_ascii(extension, expected) {
        return file_name.to_owned();
    }
    let base = file_name[..file_name.len() - extension.len()].trim();
    let normalized = format!("{base}{expected}");
    if base.is_empty() || validate_file_name(&normalized, expected).is_err() {
        return fallback();
    }
    normalized
}

pub(super) fn validate_file_name(
    file_name: &str,
    expected: &'static str,
) -> Result<(), FileNameError> {
    validate_shape(file_name)?;
    if fold_eq_ascii(extension(file_name), expected) {
        Ok(())
    } else {
        Err(FileNameError::Extension(expected))
    }
}

fn validate_shape(file_name: &str) -> Result<(), FileNameError> {
    if matches!(file_name, "" | "." | "..") {
        return Err(FileNameError::Required);
    }
    if file_name.len() > MAX_FILE_NAME_BYTES {
        return Err(FileNameError::TooLong);
    }
    if file_name.contains(FORBIDDEN_FILE_NAME_CHARS) {
        return Err(FileNameError::ForbiddenCharacter);
    }
    if file_name
        .chars()
        .any(|character| character.is_control() || is_bidi_control(character))
    {
        return Err(FileNameError::ControlCharacter);
    }
    Ok(())
}

const fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
    )
}

fn extension(file_name: &str) -> &str {
    match file_name.rfind(['.', '/']) {
        Some(index) if file_name[index..].starts_with('.') => &file_name[index..],
        _ => "",
    }
}
