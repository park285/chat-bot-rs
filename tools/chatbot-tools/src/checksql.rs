mod rust;
mod sql;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use chatbot_platform::errorchain::Chain;

use self::sql::{Token, matches, table_name, write_target};
use crate::flags::{Flag, Options};

const INBOX_TABLE: &str = "iris_webhook_inbox";
const INBOX_OWNER_DIR: &str = "chatbot-state/src/storage/webhook_inbox/queries/";
const DDL_OPERATOR_KEYWORDS: [&str; 8] = [
    "create", "alter", "drop", "truncate", "grant", "revoke", "comment", "do",
];
const SKIPPED_DIRS: [&str; 9] = [
    "artifacts",
    "dist",
    "build",
    "node_modules",
    "target",
    "vendor",
    "docs",
    "fixtures",
    "testdata",
];
const MAX_FILE_BYTES: u64 = 8 << 20;

#[derive(Default)]
struct CheckOptions {
    root: String,
}

impl Options for CheckOptions {
    const NAME: &'static str = "check-sql";
    const FLAGS: &'static [Flag] = &[Flag {
        name: "root",
        kind: "string",
        default: "\".\"",
        usage: "검사할 저장소 루트",
    }];

    fn set(&mut self, _: &str, value: &str) -> Result<(), String> {
        value.clone_into(&mut self.root);
        Ok(())
    }
}

pub fn main(args: &[String]) -> ExitCode {
    let options = match crate::parse_flags::<CheckOptions>(args) {
        Ok((options, _)) => options,
        Err(code) => return code,
    };
    let root = if options.root.is_empty() {
        ".".to_owned()
    } else {
        options.root
    };
    let mut checker = Checker::default();
    if let Err(error) = checker.scan(Path::new(&root)) {
        eprintln!("{error}");
        return ExitCode::FAILURE;
    }
    if checker.problems != 0 {
        return ExitCode::FAILURE;
    }
    println!("SQL migration and ownership checks passed");
    ExitCode::SUCCESS
}

#[derive(Default)]
struct Checker {
    problems: usize,
    numbers: BTreeMap<String, String>,
    tables: BTreeSet<String>,
}

#[derive(Default)]
struct Sources {
    sql: Vec<String>,
    rust: Vec<String>,
}

impl Checker {
    fn report(&mut self, path: &str, line: usize, reason: &str) {
        eprintln!("{path}:{line}: {reason}");
        self.problems += 1;
    }

    fn scan(&mut self, root: &Path) -> Result<(), String> {
        let mut sources = Sources::default();
        walk(root, Path::new(""), &mut sources)?;
        for rel in &sources.sql {
            self.sql_file(rel, &read_source(root, rel)?);
        }
        for rel in &sources.rust {
            self.rust_file(root, rel, &read_source(root, rel)?);
        }
        Ok(())
    }

    fn sql_file(&mut self, rel: &str, source: &str) {
        let migration = parent_name(rel) == Some("migrations");
        if migration {
            self.migration_name(rel);
        }
        let tokens = match sql::lex(source, 1, migration) {
            Ok(tokens) => tokens,
            Err(error) => return self.report(rel, 1, &error),
        };
        if migration {
            self.collect_tables(&tokens);
            return self.migration(rel, &tokens);
        }
        for (index, token) in tokens.iter().enumerate() {
            let statement_start = index == 0 || matches(&tokens, index - 1, &[";"]);
            if !token.quoted
                && statement_start
                && DDL_OPERATOR_KEYWORDS.contains(&token.text.as_str())
            {
                self.report(rel, token.line, "runtime query contains DDL/operator SQL");
            }
            if write_target(&tokens, index).as_deref() == Some(INBOX_TABLE)
                && !rel.starts_with(INBOX_OWNER_DIR)
            {
                self.report(
                    rel,
                    token.line,
                    "runtime query writes the webhook inbox table outside its owners",
                );
            }
        }
    }

    fn migration_name(&mut self, rel: &str) {
        let name = rel.rsplit('/').next().unwrap_or(rel);
        let number = name
            .strip_suffix(".sql")
            .and_then(|stem| stem.split_once('_'))
            .filter(|(number, rest)| {
                number.len() == 4
                    && number.bytes().all(|byte| byte.is_ascii_digit())
                    && !rest.is_empty()
                    && !rest.contains('\n')
            })
            .map(|(number, _)| number.to_owned());
        let Some(number) = number else {
            return self.report(rel, 1, "migration filename must match NNNN_*.sql");
        };
        if let Some(previous) = self.numbers.get(&number).cloned() {
            return self.report(rel, 1, &format!("duplicate migration number: {previous}"));
        }
        self.numbers.insert(number, rel.to_owned());
    }

    fn collect_tables(&mut self, tokens: &[Token]) {
        for index in 0..tokens.len() {
            if matches(tokens, index, &["create", "table"]) {
                self.tables.insert(table_name(tokens, index + 2));
            }
        }
    }

    fn migration(&mut self, rel: &str, tokens: &[Token]) {
        let mut validated = BTreeSet::new();
        let mut table = String::new();
        for (index, token) in tokens.iter().enumerate() {
            if matches(tokens, index, &["alter", "table"]) {
                table = table_name(tokens, index + 2);
            } else if matches(tokens, index, &["validate", "constraint"]) {
                validated.insert(table.clone());
            } else if matches(tokens, index, &["set", "not", "null"])
                && (table.is_empty() || !validated.contains(&table))
            {
                self.report(
                    rel,
                    token.line,
                    "SET NOT NULL requires preceding VALIDATE CONSTRAINT on the same table",
                );
            }
        }
    }

    fn rust_file(&mut self, root: &Path, rel: &str, source: &str) {
        let items = rust::scan(source);
        for (target, line) in rust::includes(&items) {
            if Path::new(target)
                .extension()
                .is_none_or(|extension| extension != "sql")
            {
                continue;
            }
            let resolved = Path::new(rel)
                .parent()
                .map_or_else(PathBuf::new, Path::to_path_buf)
                .join(target);
            if !normalized(&resolved).is_some_and(|path| root.join(path).is_file()) {
                self.report(
                    rel,
                    line,
                    "Rust code includes SQL that is missing or outside the repository",
                );
            }
        }
        for (literal, line) in rust::literals(&items) {
            self.rust_literal(rel, literal, line);
        }
    }

    fn rust_literal(&mut self, rel: &str, literal: &str, line: usize) {
        let Ok(tokens) = sql::lex(literal, line, false) else {
            return;
        };
        for (index, token) in tokens.iter().enumerate() {
            let statement_start = index == 0 || matches(&tokens, index - 1, &[";"]);
            let ddl = statement_start
                && ["create", "alter", "drop"]
                    .iter()
                    .any(|verb| matches(&tokens, index, &[verb]))
                && tokens.get(index + 1).is_some_and(|object| {
                    [
                        "table",
                        "index",
                        "unique",
                        "trigger",
                        "view",
                        "temp",
                        "temporary",
                    ]
                    .contains(&object.text.as_str())
                });
            let written = write_target(&tokens, index)
                .filter(|table| self.tables.contains(table) || table == INBOX_TABLE);
            if ddl || written.is_some() {
                self.report(
                    rel,
                    token.line,
                    "runtime Rust code embeds write or DDL SQL; read it from a queries file",
                );
            }
        }
    }
}

fn parent_name(rel: &str) -> Option<&str> {
    Path::new(rel).parent()?.file_name()?.to_str()
}

fn normalized(path: &Path) -> Option<PathBuf> {
    let mut parts: Vec<&std::ffi::OsStr> = Vec::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => parts.push(part),
            Component::ParentDir => {
                parts.pop()?;
            }
            Component::CurDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    Some(parts.iter().collect())
}

fn is_test_source(rel: &str) -> bool {
    rel.split('/').any(|part| part == "tests") || rel.ends_with("/tests.rs") || rel == "tests.rs"
}

fn walk(root: &Path, rel: &Path, sources: &mut Sources) -> Result<(), String> {
    let directory = root.join(rel);
    let mut entries: Vec<_> = fs::read_dir(&directory)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|error| {
            format!(
                "scan SQL files: {}: {error}",
                directory.display(),
                error = Chain(&error)
            )
        })?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let child = rel.join(&name);
        let kind = entry
            .file_type()
            .map_err(|error| format!("scan SQL files: {error}", error = Chain(&error)))?;
        if kind.is_dir() {
            if !name.starts_with('.') && !SKIPPED_DIRS.contains(&name.as_str()) {
                walk(root, &child, sources)?;
            }
            continue;
        }
        let child = child.to_string_lossy().into_owned();
        let bucket = match Path::new(&name)
            .extension()
            .and_then(std::ffi::OsStr::to_str)
        {
            Some("sql") => &mut sources.sql,
            Some("rs") if !is_test_source(&child) => &mut sources.rust,
            _ => continue,
        };
        if kind.is_symlink() {
            return Err(format!(
                "scan SQL files: SQL/source file must not be a symlink: {child}"
            ));
        }
        bucket.push(child);
    }
    Ok(())
}

fn read_source(root: &Path, rel: &str) -> Result<String, String> {
    let data = crate::read_bounded_file(&root.join(rel), MAX_FILE_BYTES)
        .map_err(|error| format!("read SQL scan input: {rel}: {error}", error = Chain(&error)))?;
    Ok(String::from_utf8_lossy(&data).into_owned())
}
