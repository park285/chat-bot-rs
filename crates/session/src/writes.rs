use chatbot_state::storage::statedb::{StateDb, Tx};
use sqlitedb::WriteOptions;
use tokio::time::Instant;

use super::error::SessionError;

pub async fn write<T, F>(
    db: &StateDb,
    deadline: Option<Instant>,
    apply: F,
) -> Result<T, SessionError>
where
    F: FnOnce(&Tx<'_>) -> Result<T, SessionError> + Send + 'static,
    T: Send + 'static,
{
    let options = WriteOptions {
        deadline,
        ..WriteOptions::default()
    };
    db.write(options, apply)
        .await
        .map_err(SessionError::from_write)
}
