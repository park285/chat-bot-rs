use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use thiserror::Error;

use crate::platform::jsonstrict;

const MAX_SCHEMA_BYTES: u64 = 1 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SchemaStore {
    dir: PathBuf,
}

#[derive(Debug, Error)]
pub enum SchemaError {
    #[error("schema store dir is required")]
    MissingDir,
    #[error("stat schema store dir {}", dir.display())]
    Dir {
        dir: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("schema store dir {} is not a directory", .0.display())]
    NotDir(PathBuf),
    #[error("schema name is required")]
    MissingName,
    #[error("schema name {0:?} must not contain path separators")]
    PathSeparator(String),
    #[error("read schema {name:?}")]
    Read {
        name: String,
        #[source]
        source: io::Error,
    },
    #[error("schema {0:?} exceeds {MAX_SCHEMA_BYTES} bytes")]
    TooLarge(String),
    #[error("unmarshal schema {name:?}")]
    Json {
        name: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("schema {0:?} is empty")]
    Empty(String),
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
