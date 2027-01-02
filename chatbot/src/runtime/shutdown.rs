use chatbot_platform::errorchain::Chain;
use chatbot_state::storage::statedb::StateDb;

pub(super) async fn finish_state<R: sqlitedb::Role, T>(
    db: StateDb<R>,
    outcome: Result<T, String>,
) -> Result<T, String> {
    let closed = db.close().await.map_err(|error| Chain(&error).to_string());
    match (outcome, closed) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(format!(
            "operation completed, close state database: {error}"
        )),
        (Err(first), Err(second)) => Err(format!("{first}\nclose state database: {second}")),
    }
}
