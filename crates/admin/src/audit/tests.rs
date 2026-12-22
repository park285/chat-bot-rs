mod listing;
mod retention;

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chatbot_state::testsupport::TempState;
use sqlitedb::WriteOptions;

use super::{AuditLog, Error, Event, ListOptions, ListPage};

const ADMIN: &str = "admin-1";
const SESSION_RESET: &str = "session_reset";
const MEMORY_DELETE: &str = "memory_delete";
const MINUTE: Duration = Duration::from_mins(1);
const HOUR: Duration = Duration::from_hours(1);

fn fixed_now() -> SystemTime {
    UNIX_EPOCH + Duration::from_hours(492_612)
}

fn event(action: &str) -> Event {
    Event {
        action: action.to_owned(),
        admin_user_id: ADMIN.to_owned(),
        ..Event::default()
    }
}

struct Fixture {
    state: TempState,
    now: SystemTime,
}

impl Fixture {
    async fn open() -> Self {
        Self {
            state: TempState::open().await,
            now: fixed_now(),
        }
    }

    fn log(&self, max_entries: u64, retention: Duration) -> AuditLog {
        AuditLog::new(Arc::clone(&self.state.db), max_entries, retention)
    }

    async fn append(&self, log: &AuditLog, event: Event, at: SystemTime) {
        let row = log.row(event, at).expect("encode audit entry");
        self.state
            .db
            .write(WriteOptions::default(), move |tx| super::append(tx, &row))
            .await
            .expect("append audit entry");
    }

    async fn list(&self, log: &AuditLog, options: ListOptions) -> ListPage {
        log.list_at(options, self.now)
            .await
            .expect("list audit entries")
    }

    async fn scalar<T>(&self, sql: &'static str) -> T
    where
        T: sqlitedb::rusqlite::types::FromSql + Send + 'static,
    {
        self.state
            .db
            .read(move |connection| {
                connection
                    .query_row(sql, [], |row| row.get(0))
                    .map_err(Error::sql("read test scalar"))
            })
            .await
            .expect("read test scalar")
    }

    async fn raw_count(&self) -> i64 {
        self.scalar("SELECT count(*) FROM chatbot_admin_audit")
            .await
    }

    async fn close(self) {
        self.state.close().await;
    }
}

fn actions(page: &ListPage) -> Vec<&str> {
    page.items.iter().map(|item| item.action.as_str()).collect()
}
