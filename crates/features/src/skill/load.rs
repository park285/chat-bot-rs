use std::fs::{self, DirEntry, File};
use std::io::Read;
use std::path::Path;

use super::{
    FILE_NAME, MAX_SKILL_COUNT, MAX_SKILL_FILE_BYTES, Registry,
    definition::{Definition, validate_name},
    error::{Error, FileError},
    frontmatter,
};

pub(super) fn load_dir(raw_dir: &str) -> Result<Registry, Error> {
    let dir = clean(raw_dir.trim());
    if dir == "." {
        return Err(Error::DirectoryRequired);
    }
    let info = fs::symlink_metadata(&dir).map_err(Error::StatDirectory)?;
    if info.file_type().is_symlink() {
        return Err(Error::DirectorySymlink(dir));
    }
    if !info.is_dir() {
        return Err(Error::NotDirectory(dir));
    }
    let mut definitions = Vec::new();
    for entry in sorted_entries(Path::new(&dir))? {
        let Some(name) = skill_entry(&entry)? else {
            continue;
        };
        if definitions.len() >= MAX_SKILL_COUNT {
            return Err(Error::TooManyInDirectory);
        }
        let definition = load_definition(Path::new(&dir), &name).map_err(|source| Error::Load {
            skill: name,
            source,
        })?;
        definitions.push(definition);
    }
    Registry::new(definitions).map_err(Error::Build)
}

fn sorted_entries(dir: &Path) -> Result<Vec<DirEntry>, Error> {
    let mut entries = fs::read_dir(dir)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(Error::ReadDirectory)?;
    entries.sort_by_key(DirEntry::file_name);
    Ok(entries)
}

fn skill_entry(entry: &DirEntry) -> Result<Option<String>, Error> {
    let name = entry.file_name().to_string_lossy().into_owned();
    if name.starts_with('.') {
        return Ok(None);
    }
    let file_type = entry.file_type().map_err(Error::ReadDirectory)?;
    if file_type.is_symlink() {
        return Err(Error::EntrySymlink(name));
    }
    if !file_type.is_dir() {
        return Err(Error::UnexpectedFile(name));
    }
    Ok(Some(name))
}

fn load_definition(root: &Path, directory: &str) -> Result<Definition, FileError> {
    validate_name(directory).map_err(FileError::DirectoryName)?;
    let path = root.join(directory).join(FILE_NAME);
    let info = fs::symlink_metadata(&path).map_err(FileError::Stat)?;
    if info.file_type().is_symlink() {
        return Err(FileError::Symlink);
    }
    if !info.is_file() {
        return Err(FileError::NotRegular);
    }
    let mut raw = Vec::new();
    File::open(&path)
        .map_err(FileError::Open)?
        .take(MAX_SKILL_FILE_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(FileError::Read)?;
    if raw.len() > MAX_SKILL_FILE_BYTES {
        return Err(FileError::TooLarge);
    }
    let definition = frontmatter::parse(&raw)?;
    if definition.name != directory {
        return Err(FileError::NameMismatch {
            name: definition.name,
            directory: directory.to_owned(),
        });
    }
    Ok(definition)
}

fn clean(path: &str) -> String {
    let rooted = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." if parts.last().is_some_and(|last| *last != "..") => {
                parts.pop();
            }
            ".." if rooted => {}
            _ => parts.push(part),
        }
    }
    let joined = parts.join("/");
    if rooted {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_owned()
    } else {
        joined
    }
}
