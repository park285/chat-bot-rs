mod contract;
mod csv;
mod html;

#[cfg(test)]
mod tests;

use std::fmt;
use std::str::FromStr;

pub use contract::FileNameError;
pub use csv::ParseError as CsvParseError;

pub const MAX_SOURCE_BYTES: usize = 128 * 1024;
pub const MAX_STORED_BYTES: usize = MAX_SOURCE_BYTES + 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Html,
    Txt,
    Csv,
    Code,
}

impl Format {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Html => "html",
            Self::Txt => "txt",
            Self::Csv => "csv",
            Self::Code => "code",
        }
    }
}

impl FromStr for Format {
    type Err = Error;

    fn from_str(raw: &str) -> Result<Self, Error> {
        match raw {
            "html" => Ok(Self::Html),
            "txt" => Ok(Self::Txt),
            "csv" => Ok(Self::Csv),
            "code" => Ok(Self::Code),
            _ => Err(Error::UnsupportedFormat(raw.to_owned())),
        }
    }
}

impl fmt::Display for Format {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub format: Format,
    pub file_name: &'a str,
    pub language: &'a str,
    pub content: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    format: Format,
    file_name: String,
    content_type: &'static str,
    content: Vec<u8>,
}

impl Prepared {
    pub const fn format(&self) -> Format {
        self.format
    }

    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    pub const fn content_type(&self) -> &'static str {
        self.content_type
    }

    pub fn content(&self) -> &[u8] {
        &self.content
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    UnsupportedFormat(String),
    ContentRequired,
    ContentTooLarge(usize),
    ContentNul,
    TooManyOpenElements,
    SanitizedTooLarge,
    Csv(CsvParseError),
    CsvEmpty,
    CsvTooManyRows,
    CsvTooManyColumns(usize),
    UnsupportedCodeLanguage,
    FileName(FileNameError),
    ContentType { got: String, want: &'static str },
    ContentLength(usize),
    Binary,
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat(format) => {
                write!(formatter, "unsupported artifact format {format:?}")
            }
            Self::ContentRequired => {
                formatter.write_str("validate artifact source: content is required")
            }
            Self::ContentTooLarge(size) => write!(
                formatter,
                "validate artifact source: content is too large: {size} bytes exceeds {MAX_SOURCE_BYTES}"
            ),
            Self::ContentNul => {
                formatter.write_str("validate artifact source: content must not contain NUL")
            }
            Self::TooManyOpenElements | Self::SanitizedTooLarge => self.fmt_html(formatter),
            Self::Csv(_) | Self::CsvEmpty | Self::CsvTooManyRows | Self::CsvTooManyColumns(_) => {
                self.fmt_csv(formatter)
            }
            _ => self.fmt_restore(formatter),
        }
    }
}

impl Error {
    fn fmt_html(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("prepare artifact content: sanitize HTML artifact: ")?;
        match self {
            Self::TooManyOpenElements => formatter
                .write_str("parse fragment: html: open stack of elements exceeds 512 nodes"),
            _ => formatter.write_str("sanitized HTML is too large"),
        }
    }

    fn fmt_csv(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("prepare artifact content: normalize CSV artifact: ")?;
        match self {
            Self::Csv(error) => write!(formatter, "parse CSV: {error}"),
            Self::CsvEmpty => formatter.write_str("CSV must contain at least one row"),
            Self::CsvTooManyRows => write!(formatter, "CSV rows exceed {}", csv::MAX_ROWS),
            Self::CsvTooManyColumns(row) => {
                write!(
                    formatter,
                    "CSV row {row} columns exceed {}",
                    csv::MAX_COLUMNS
                )
            }
            _ => Ok(()),
        }
    }

    fn fmt_restore(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedCodeLanguage => {
                formatter.write_str("restore artifact contract: unsupported code language \"\"")
            }
            Self::FileName(error) => write!(formatter, "restore artifact file name: {error}"),
            Self::ContentType { got, want } => {
                write!(
                    formatter,
                    "restore artifact content type {got:?}, want {want:?}"
                )
            }
            Self::ContentLength(size) => write!(
                formatter,
                "restore artifact content length {size} is outside 1..{MAX_STORED_BYTES}"
            ),
            _ => formatter.write_str("restore artifact content must be non-binary UTF-8"),
        }
    }
}

impl std::error::Error for Error {}

pub fn prepare(request: &Request<'_>) -> Result<Prepared, Error> {
    let file_name = request.file_name.trim();
    let contract = contract::generated(request.format, request.language, file_name);
    validate_source(request.content)?;
    let file_name = contract::normalize_file_name(file_name, contract.extension);
    let content = match contract.format {
        Format::Html => html::sanitize(request.content)?,
        Format::Csv => csv::normalize(request.content)?,
        Format::Txt | Format::Code => request.content.as_bytes().to_vec(),
    };
    Ok(Prepared {
        format: contract.format,
        file_name,
        content_type: contract.content_type,
        content,
    })
}

pub fn restore(
    format: Format,
    file_name: &str,
    content_type: &str,
    content: &[u8],
) -> Result<Prepared, Error> {
    let file_name = file_name.trim();
    let contract = contract::restored(format, file_name).ok_or(Error::UnsupportedCodeLanguage)?;
    contract::validate_file_name(file_name, contract.extension).map_err(Error::FileName)?;
    if content_type.trim() != contract.content_type {
        return Err(Error::ContentType {
            got: content_type.to_owned(),
            want: contract.content_type,
        });
    }
    if content.is_empty() || content.len() > MAX_STORED_BYTES {
        return Err(Error::ContentLength(content.len()));
    }
    if std::str::from_utf8(content).is_err() || content.contains(&0) {
        return Err(Error::Binary);
    }
    Ok(Prepared {
        format,
        file_name: file_name.to_owned(),
        content_type: contract.content_type,
        content: content.to_vec(),
    })
}

fn validate_source(content: &str) -> Result<(), Error> {
    if content.is_empty() {
        return Err(Error::ContentRequired);
    }
    if content.len() > MAX_SOURCE_BYTES {
        return Err(Error::ContentTooLarge(content.len()));
    }
    if content.contains('\0') {
        return Err(Error::ContentNul);
    }
    Ok(())
}
