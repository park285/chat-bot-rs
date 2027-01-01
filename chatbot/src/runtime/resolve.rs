use std::fmt;
use std::num::ParseIntError;

use chatbot_platform::errorchain::Chain;
use chatbot_state::storage::statedb;
use chatbot_state::storage::webhook_inbox::resolve_dead;

use super::flags::{Kind, Spec};
use super::report;
use super::{invocation::Invocation, shutdown::finish_state};

pub(super) const COMMAND: &str = "resolve-webhook-inbox-dead";
pub(super) const DECISIVE_IDS: usize = 9;

const ALLOW_MISSING_OUTBOX: &str = "allow-missing-outbox";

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
    Spec {
        name: ALLOW_MISSING_OUTBOX,
        kind: Kind::Switch,
        usage: "답변 발송함이 없는 행도 해소",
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
    let Some(parsed) = invocation.subcommand(COMMAND, FLAGS, args) else {
        return 2;
    };
    let ids = match parse_ids(parsed.text("ids")) {
        Ok(ids) => ids,
        Err(error) => {
            report::stage(invocation.stderr, "parse dead resolution ids", &error);
            return 2;
        }
    };
    let path = invocation.state_path();
    let db = match statedb::attach(path).await {
        Ok(db) => db,
        Err(error) => {
            report::stage(invocation.stderr, "attach state database", &error);
            return 1;
        }
    };
    let outcome = resolve_dead(
        &db,
        &ids,
        parsed.text("operator"),
        parsed.switch(ALLOW_MISSING_OUTBOX),
    )
    .await
    .map_err(|error| Chain(&error).to_string());
    let resolution = match finish_state(db, outcome).await {
        Ok(resolution) => resolution,
        Err(error) => {
            report::stage_text(invocation.stderr, "resolve webhook inbox dead rows", &error);
            return 1;
        }
    };
    let line = format!(
        "dead resolution checked: target_rows={}, newly_resolved_rows={}, newly_blocked_rows={}, rows_without_outbox={}\n",
        resolution.target_rows,
        resolution.newly_resolved_rows,
        resolution.newly_blocked_rows,
        resolution.rows_without_outbox
    );
    invocation.write_report(
        "dead resolution committed, write resolution report",
        line.as_bytes(),
        0,
    )
}
