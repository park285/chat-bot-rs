mod error;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use sqlitedb::WriteOptions;
use sqlitedb::rusqlite::{OptionalExtension, ToSql, params};

use crate::storage::statedb::StateDb;

pub use error::Error;

const GET_SQL: &str = include_str!("userprefs/queries/get_preferences.sql");
const SET_THREAD_REPLIES_SQL: &str =
    include_str!("userprefs/queries/set_thread_replies_enabled.sql");
const SET_PERSONA_SQL: &str = include_str!("userprefs/queries/set_persona_id.sql");

const THREAD_REPLIES: Upsert = Upsert {
    sql: SET_THREAD_REPLIES_SQL,
    action: "upsert thread reply preference",
};
const PERSONA: Upsert = Upsert {
    sql: SET_PERSONA_SQL,
    action: "upsert persona preference",
};

#[derive(Clone, Copy)]
struct Upsert {
    sql: &'static str,
    action: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preferences {
    pub thread_replies_enabled: bool,
    pub persona_id: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            thread_replies_enabled: true,
            persona_id: String::new(),
        }
    }
}

#[derive(Clone)]
pub struct Store {
    db: Arc<StateDb>,
}

impl Store {
    pub const fn new(db: Arc<StateDb>) -> Self {
        Self { db }
    }

    pub async fn preferences(&self, user_id: &str) -> Result<Preferences, Error> {
        let user_id = user_id.trim();
        if user_id.is_empty() {
            return Ok(Preferences::default());
        }
        let user_id = user_id.to_owned();
        self.db
            .read(move |connection| {
                connection
                    .query_row(GET_SQL, [user_id], |row| {
                        Ok(Preferences {
                            thread_replies_enabled: row.get(0)?,
                            persona_id: row.get(1)?,
                        })
                    })
                    .optional()
                    .map(Option::unwrap_or_default)
                    .map_err(Error::sql("query user preferences"))
            })
            .await
    }

    pub async fn set_thread_replies_enabled(
        &self,
        user_id: &str,
        enabled: bool,
    ) -> Result<(), Error> {
        self.upsert(user_id, THREAD_REPLIES, enabled).await
    }

    pub async fn set_persona_id(&self, user_id: &str, persona_id: &str) -> Result<(), Error> {
        self.upsert(user_id, PERSONA, persona_id.trim().to_owned())
            .await
    }

    async fn upsert<V>(&self, user_id: &str, upsert: Upsert, value: V) -> Result<(), Error>
    where
        V: ToSql + Send + 'static,
    {
        let user_id = user_id.trim();
        if user_id.is_empty() {
            return Err(Error::MissingUserId);
        }
        let user_id = user_id.to_owned();
        self.db
            .write(WriteOptions::default(), move |tx| {
                tx.execute(upsert.sql, params![user_id, value, tx.now_ms()])
                    .map(drop)
                    .map_err(Error::sql(upsert.action))
            })
            .await
            .map_err(Error::from_write)
    }
}
