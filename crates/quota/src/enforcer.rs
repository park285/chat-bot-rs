use std::sync::Arc;
use std::time::SystemTime;

use chatbot_features::types::date_only;
use chatbot_state::storage::statedb::StateDb;
use sqlitedb::rusqlite::OptionalExtension;
use time::Date;

use super::day::kst_today;
use super::error::Error;
use super::model::Snapshot;
use super::queries;

pub struct Enforcer {
    pub(super) db: Arc<StateDb>,
    pub(super) limit: i64,
    pub(super) clock: fn() -> SystemTime,
}

impl Enforcer {
    pub fn new(db: Arc<StateDb>, limit: i64) -> Self {
        Self {
            db,
            limit,
            clock: SystemTime::now,
        }
    }

    pub const fn limit(&self) -> i64 {
        self.limit
    }

    pub async fn snapshot(&self, user_id: &str) -> Result<Snapshot, Error> {
        let today = kst_today((self.clock)());
        let used = self.usage(user_id, today).await?;
        Ok(Snapshot {
            used,
            limit: self.limit,
            used_date: today,
        })
    }

    pub async fn usage(&self, user_id: &str, date: Date) -> Result<i64, Error> {
        let (user_id, date) = (user_id.to_owned(), date_only(date));
        self.db
            .read(move |connection| {
                connection
                    .query_row(queries::GET_USAGE, (user_id, date), |row| row.get(0))
                    .optional()
                    .map(Option::unwrap_or_default)
                    .map_err(Error::sql("select image_quota_usage"))
            })
            .await
    }
}
