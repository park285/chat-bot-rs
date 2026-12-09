use std::io::{self, Write};
use std::path::PathBuf;

use chatbot::platform::errorchain::Chain;
use chatbot::storage::statedb::StateDb;
use sqlitedb::rusqlite::types::ValueRef;

const OUTPUT_LIMIT: usize = 64 << 20;

#[derive(Debug)]
enum StateError {
    Db(sqlitedb::Error),
    Query(sqlitedb::rusqlite::Error),
    Rows(sqlitedb::rusqlite::Error),
    TooLarge,
}

impl From<sqlitedb::Error> for StateError {
    fn from(error: sqlitedb::Error) -> Self {
        Self::Db(error)
    }
}

impl From<sqlitedb::rusqlite::Error> for StateError {
    fn from(error: sqlitedb::rusqlite::Error) -> Self {
        Self::Query(error)
    }
}

impl std::fmt::Display for StateError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Db(error) => write!(
                formatter,
                "query state database: {error}",
                error = Chain(error)
            ),
            Self::Query(error) => write!(
                formatter,
                "query state database: {error}",
                error = Chain(error)
            ),
            Self::Rows(error) => {
                write!(formatter, "read state rows: {error}", error = Chain(error))
            }
            Self::TooLarge => write!(
                formatter,
                "read state rows: output exceeds {OUTPUT_LIMIT} bytes"
            ),
        }
    }
}

pub async fn query(path: &str, query: &str) -> Result<(), String> {
    let db = StateDb::attach(PathBuf::from(path))
        .await
        .map_err(|error| format!("attach state database: {error}", error = Chain(&error)))?;
    let query = query.to_owned();
    let rows = db.read(move |connection| rows(connection, &query)).await;
    let closed = db.close().await;
    let printed = rows.map_err(|error| error.to_string()).and_then(|output| {
        let mut out = io::stdout().lock();
        out.write_all(&output)
            .and_then(|()| out.flush())
            .map_err(|error| format!("write state rows: {error}", error = Chain(&error)))
    });
    match (printed, closed) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(error)) => Err(Chain(&error).to_string()),
        (Err(error), Err(closing)) => Err(format!("{error}\n{closing}", closing = Chain(&closing))),
    }
}

fn rows(connection: &sqlitedb::rusqlite::Connection, query: &str) -> Result<Vec<u8>, StateError> {
    let mut statement = connection.prepare(query)?;
    let columns = statement.column_count();
    let mut rows = statement.query([])?;
    let mut output = Vec::new();
    while let Some(row) = rows.next().map_err(StateError::Rows)? {
        for index in 0..columns {
            if index > 0 {
                output.push(b'|');
            }
            append(&mut output, row.get_ref(index).map_err(StateError::Rows)?);
        }
        output.push(b'\n');
        if output.len() > OUTPUT_LIMIT {
            return Err(StateError::TooLarge);
        }
    }
    Ok(output)
}

fn append(output: &mut Vec<u8>, value: ValueRef<'_>) {
    match value {
        ValueRef::Null => {}
        ValueRef::Integer(number) => output.extend_from_slice(number.to_string().as_bytes()),
        ValueRef::Real(number) => {
            output.extend_from_slice(number.to_string().as_bytes());
        }
        ValueRef::Text(bytes) | ValueRef::Blob(bytes) => output.extend_from_slice(bytes),
    }
}
