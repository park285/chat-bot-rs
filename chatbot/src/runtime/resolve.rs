use std::fmt;
use std::num::ParseIntError;

use super::cli::Invocation;
use super::flags::{FlagSet, Kind, Spec};
use super::report;
use crate::platform::errorchain::Chain;
use crate::storage::statedb::StateDb;
use crate::storage::webhook_inbox::resolve_dead;

pub(super) const COMMAND: &str = "resolve-webhook-inbox-dead";
const STATE_DB_PATH: &str = "STATE_DB_PATH";
pub(super) const DECISIVE_IDS: usize = 9;

pub(super) const FLAGS: &[Spec] = &[
    Spec {
        name: "ids",
        kind: Kind::Text,
        usage: "해소할 iris_webhook_inbox id 1~8개(쉼표 구분)",
    },
    Spec {
        name: "operator",
        kind: Kind::Text,
        usage: "해소를 기록할 운영자 이름",
    },
];

#[derive(Debug, PartialEq, Eq)]
pub(super) enum IdError {
    Missing,
    Invalid {
        field: String,
        source: ParseIntError,
    },
}

impl std::error::Error for IdError {}

impl fmt::Display for IdError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => formatter.write_str("dead resolution requires --ids"),
            Self::Invalid { field, source } => {
                write!(formatter, "invalid dead resolution id {field:?}: {source}")
            }
        }
    }
}

pub(super) fn parse_ids(raw: &str) -> Result<Vec<i64>, IdError> {
    if raw.is_empty() {
        return Err(IdError::Missing);
    }
    let mut ids = Vec::with_capacity(DECISIVE_IDS);
    for field in raw.split(',') {
        let id = field.parse::<i64>().map_err(|source| IdError::Invalid {
            field: field.to_owned(),
            source,
        })?;
        if ids.len() < DECISIVE_IDS {
            ids.push(id);
        }
    }
    Ok(ids)
}

pub(super) async fn run(args: &[String], invocation: &mut Invocation<'_>) -> u8 {
    let set = FlagSet {
        name: COMMAND,
        specs: FLAGS,
    };
    let parsed = match set.parse(args) {
        Ok(parsed) if parsed.rest.is_empty() => parsed,
        Ok(_) => {
            let _ = invocation.stderr.write_all(set.usage().as_bytes());
            return 2;
        }
        Err(rejection) => {
            let _ = invocation
                .stderr
                .write_all(set.report(&rejection).as_bytes());
            return 2;
        }
    };
    let ids = match parse_ids(parsed.text("ids")) {
        Ok(ids) => ids,
        Err(error) => {
            report::stage(invocation.stderr, "parse dead resolution ids", &error);
            return 2;
        }
    };
    let path = invocation
        .environment
        .plain()
        .path(STATE_DB_PATH)
        .unwrap_or_default();
    let db = match StateDb::attach(path).await {
        Ok(db) => db,
        Err(error) => {
            report::stage(invocation.stderr, "attach state database", &error);
            return 1;
        }
    };
    let outcome = resolve(&db, &ids, parsed.text("operator"), invocation).await;
    let closed = db.close().await.map_err(|error| Chain(&error).to_string());
    match join(outcome, closed) {
        Ok(()) => 0,
        Err(error) => {
            report::stage_text(invocation.stderr, "resolve webhook inbox dead rows", &error);
            1
        }
    }
}

async fn resolve(
    db: &StateDb<sqlitedb::Attached>,
    ids: &[i64],
    operator: &str,
    invocation: &mut Invocation<'_>,
) -> Result<(), String> {
    let resolution = resolve_dead(db, ids, operator)
        .await
        .map_err(|error| Chain(&error).to_string())?;
    let line = format!(
        "dead resolution checked: target_rows={}, newly_resolved_rows={}, newly_blocked_rows={}\n",
        resolution.target_rows, resolution.newly_resolved_rows, resolution.newly_blocked_rows
    );
    invocation
        .stdout
        .write_all(line.as_bytes())
        .map_err(|error| Chain(&error).to_string())
}

fn join(first: Result<(), String>, second: Result<(), String>) -> Result<(), String> {
    match (first, second) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
        (Err(first), Err(second)) => Err(format!("{first}\n{second}")),
    }
}
