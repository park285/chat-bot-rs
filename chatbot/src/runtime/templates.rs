use std::path::{Path, PathBuf};

use chatbot_session::messages;
use templates::{Entry, Key, Scope};
use templates_sqlite::{Operation, SqliteStore};

use super::error::BoxError;
use super::invocation::Invocation;
use super::report;

const USAGE: &str = "templates init|check|status|operation ID|set BASE ID ACTOR REASON KEY FILE [ROOM]|rollback BASE ID ACTOR REASON TARGET";

pub(super) async fn run(args: &[String], invocation: &mut Invocation<'_>) -> u8 {
    let path = invocation.state_path();
    let source = invocation
        .environment
        .plain()
        .path("MESSAGES_PATH")
        .unwrap_or_else(|| PathBuf::from("configs/messages.ko.yml"));
    match execute(args, &path, &source).await {
        Ok(data) => invocation.write_report("write template status", &data, 0),
        Err(error) => {
            report::stage(invocation.stderr, "message templates", &*error);
            1
        }
    }
}

enum Command<'a> {
    Init,
    Check,
    Status,
    Operation(&'a str),
    Set {
        op: Operation,
        name: &'a str,
        file: &'a str,
        scope: Scope,
    },
    Rollback {
        op: Operation,
        target: i64,
    },
}

impl<'a> Command<'a> {
    fn parse(args: &'a [String]) -> Result<Self, BoxError> {
        let parts: Vec<&str> = args.iter().map(String::as_str).collect();
        match parts.as_slice() {
            ["init"] => Ok(Self::Init),
            ["check"] => Ok(Self::Check),
            ["status"] => Ok(Self::Status),
            ["operation", id] => Ok(Self::Operation(id)),
            ["set", base, id, actor, reason, name, file, room @ ..] if room.len() <= 1 => {
                let op = Operation {
                    expected_generation: base.parse()?,
                    id: (*id).to_owned(),
                    actor: (*actor).to_owned(),
                    reason: (*reason).to_owned(),
                };
                let scope = match room {
                    [] => Scope::Global,
                    [id] if !id.is_empty() && id.trim() == *id => Scope::Room((*id).to_owned()),
                    _ => {
                        return Err(
                            "room ID must be nonempty without surrounding whitespace".into()
                        );
                    }
                };
                Ok(Self::Set {
                    op,
                    name,
                    file,
                    scope,
                })
            }
            ["rollback", base, id, actor, reason, target] => Ok(Self::Rollback {
                op: Operation {
                    expected_generation: base.parse()?,
                    id: (*id).to_owned(),
                    actor: (*actor).to_owned(),
                    reason: (*reason).to_owned(),
                },
                target: target.parse()?,
            }),
            _ => Err(USAGE.into()),
        }
    }
}

async fn execute(args: &[String], path: &Path, source: &Path) -> Result<Vec<u8>, BoxError> {
    let command = Command::parse(args)?;
    let database = messages::database_path(path)?;
    match command {
        Command::Check => {
            let generation = messages::check(database).await?;
            Ok(format!("{{\"generation\":{generation}}}\n").into_bytes())
        }
        Command::Init => {
            messages::install(&database, source).await?;
            Ok(b"installed\n".to_vec())
        }
        command => {
            let store = SqliteStore::open(&database, messages::contract()?).await?;
            let result = edit(&store, command).await;
            let close = store.close().await;
            let mut bytes = result?;
            close?;
            bytes.push(b'\n');
            Ok(bytes)
        }
    }
}

async fn edit(store: &SqliteStore, command: Command<'_>) -> Result<Vec<u8>, BoxError> {
    let publication = match command {
        Command::Init | Command::Check => unreachable!(),
        Command::Status => {
            messages::check_scopes(store.snapshot().bundle())?;
            return Ok(serde_json::to_vec(&store.status().await?)?);
        }
        Command::Operation(id) => {
            return Ok(serde_json::to_vec(&store.operation(id).await?)?);
        }
        Command::Set {
            op,
            name,
            file,
            scope,
        } => {
            let body = std::fs::read_to_string(file)?;
            let mut bundle = store.bundle_at(op.expected_generation).await?;
            bundle.id = format!("edit/{}", op.id);
            let key = Key::new(name, "ko", "plain");
            bundle
                .entries
                .retain(|entry| entry.key != key || entry.scope != scope);
            bundle.entries.push(Entry { key, scope, body });
            messages::check_scopes(&bundle)?;
            store.publish(op, bundle).await?
        }
        Command::Rollback { op, target } => {
            messages::check_scopes(&store.bundle_at(target).await?)?;
            store.rollback(op, target).await?
        }
    };
    Ok(serde_json::to_vec(&publication)?)
}
