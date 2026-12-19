mod load;
mod registry;

use std::fs;
use std::path::Path;

use chatbot_platform::errorchain::Chain;
use tempfile::TempDir;

use super::{Error, FILE_NAME, Registry};

fn skill_markdown(name: &str, description: &str, instructions: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n{instructions}\n")
}

fn write_file(root: &Path, directory: &str, body: &[u8]) {
    let dir = root.join(directory);
    fs::create_dir_all(&dir).unwrap_or_else(|error| panic!("create {directory}: {error}"));
    fs::write(dir.join(FILE_NAME), body)
        .unwrap_or_else(|error| panic!("write {directory}: {error}"));
}

fn write_skill(root: &Path, name: &str, description: &str, instructions: &str) {
    write_file(
        root,
        name,
        skill_markdown(name, description, instructions).as_bytes(),
    );
}

fn temp_dir() -> TempDir {
    tempfile::tempdir().unwrap_or_else(|error| panic!("tempdir: {error}"))
}

fn load(root: &Path) -> Result<Registry, Error> {
    Registry::load_dir(&root.to_string_lossy())
}

fn load_error(root: &Path) -> String {
    load(root)
        .err()
        .map_or_default(|error| Chain(&error).to_string())
}
