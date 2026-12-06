use std::fmt;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::platform::jsonstrict;

const MAX_SCHEMA_BYTES: u64 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaStore {
    dir: PathBuf,
}

#[derive(Debug)]
pub enum SchemaError {
    MissingDir,
    Dir {
        dir: PathBuf,
        source: io::Error,
    },
    NotDir(PathBuf),
    MissingName,
    PathSeparator(String),
    Read {
        name: String,
        source: io::Error,
    },
    TooLarge(String),
    Json {
        name: String,
        source: serde_json::Error,
    },
    Empty(String),
}

impl fmt::Display for SchemaError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingDir => formatter.write_str("schema store dir is required"),
            Self::Dir { dir, .. } => {
                write!(formatter, "stat schema store dir {}", dir.display())
            }
            Self::NotDir(dir) => write!(
                formatter,
                "schema store dir {} is not a directory",
                dir.display()
            ),
            Self::MissingName => formatter.write_str("schema name is required"),
            Self::PathSeparator(name) => write!(
                formatter,
                "schema name {name:?} must not contain path separators"
            ),
            Self::Read { name, .. } => write!(formatter, "read schema {name:?}"),
            Self::TooLarge(name) => write!(
                formatter,
                "schema {name:?} exceeds {MAX_SCHEMA_BYTES} bytes"
            ),
            Self::Json { name, .. } => write!(formatter, "unmarshal schema {name:?}"),
            Self::Empty(name) => write!(formatter, "schema {name:?} is empty"),
        }
    }
}

impl std::error::Error for SchemaError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Dir { source, .. } | Self::Read { source, .. } => Some(source),
            Self::Json { source, .. } => Some(source),
            _ => None,
        }
    }
}

impl SchemaStore {
    pub fn from_dir(dir: &Path) -> Result<Self, SchemaError> {
        if dir.as_os_str().is_empty() || dir == Path::new(".") {
            return Err(SchemaError::MissingDir);
        }
        let metadata = fs::metadata(dir).map_err(|source| SchemaError::Dir {
            dir: dir.to_path_buf(),
            source,
        })?;
        if !metadata.is_dir() {
            return Err(SchemaError::NotDir(dir.to_path_buf()));
        }
        Ok(Self {
            dir: dir.to_path_buf(),
        })
    }

    pub fn load(&self, name: &str) -> Result<Map<String, Value>, SchemaError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(SchemaError::MissingName);
        }
        if name == "." || name == ".." || name.contains(['/', '\\']) {
            return Err(SchemaError::PathSeparator(name.to_owned()));
        }
        let raw = self.read(name)?;
        let json_error = |source| SchemaError::Json {
            name: name.to_owned(),
            source,
        };
        let schema: Map<String, Value> = jsonstrict::from_slice(&raw).map_err(json_error)?;
        if schema.is_empty() {
            return Err(SchemaError::Empty(name.to_owned()));
        }
        Ok(schema)
    }

    fn read(&self, name: &str) -> Result<Vec<u8>, SchemaError> {
        let read_error = |source| SchemaError::Read {
            name: name.to_owned(),
            source,
        };
        let file = File::open(self.dir.join(format!("{name}.json"))).map_err(read_error)?;
        let mut raw = Vec::new();
        file.take(MAX_SCHEMA_BYTES + 1)
            .read_to_end(&mut raw)
            .map_err(read_error)?;
        if u64::try_from(raw.len()).map_or(true, |len| len > MAX_SCHEMA_BYTES) {
            return Err(SchemaError::TooLarge(name.to_owned()));
        }
        Ok(raw)
    }
}
