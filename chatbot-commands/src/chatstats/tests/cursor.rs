use std::time::Duration;

use chatbot_platform::errorchain::Chain;
use chatbot_state::testsupport::TempState;
use sqlitedb::rusqlite;
use tokio::time::Instant;

use crate::chatstats::{CursorUpdate, CursorWrite, Scope, SummaryCursors};

fn update(scope: &Scope, cursor: i64, kind: CursorWrite) -> CursorUpdate {
    CursorUpdate {
        scope: scope.clone(),
        cursor,
        kind,
    }
}

fn deadline() -> Instant {
    Instant::now() + Duration::from_secs(5)
}

type Row = (String, String, String, i64, i64);

async fn rows(state: &TempState) -> Vec<Row> {
    state
        .db
        .read(|connection| {
            let mut statement = connection.prepare(
                "SELECT room_id, user_id, thread_id, last_message_id, updated_at FROM chat_summary_cursors ORDER BY room_id, user_id, thread_id",
            )?;
            let rows = statement
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))?
                .collect::<Result<Vec<Row>, rusqlite::Error>>()?;
            Ok::<_, sqlitedb::Error>(rows)
        })
        .await
        .expect("read cursor rows")
}

#[tokio::test]
async fn advancing_is_monotonic_and_rebasing_overwrites() {
    let state = TempState::open().await;
    let cursors = SummaryCursors::new(state.db.clone());
    let scope = Scope::new("room", "user", "");
    for (cursor, kind, expected) in [
        (100, CursorWrite::Advance, 100),
        (90, CursorWrite::Advance, 100),
        (110, CursorWrite::Advance, 110),
        (80, CursorWrite::Rebase, 80),
    ] {
        cursors
            .write(&update(&scope, cursor, kind), deadline())
            .await
            .expect("write cursor");
        assert_eq!(
            cursors.load(&scope).await.expect("load cursor"),
            Some(expected)
        );
    }
}

#[tokio::test]
async fn rows_keep_the_stored_schema_and_skip_unaddressable_scopes() {
    let state = TempState::open().await;
    let cursors = SummaryCursors::new(state.db.clone());
    let threaded = Scope::new(" 1 ", " 7 ", " 99 ");
    let root = Scope::new("1", "7", "");
    cursors
        .write(&update(&threaded, 5, CursorWrite::Advance), deadline())
        .await
        .expect("threaded");
    cursors
        .write(&update(&root, 6, CursorWrite::Advance), deadline())
        .await
        .expect("root");
    cursors
        .write(&update(&root, 0, CursorWrite::Rebase), deadline())
        .await
        .expect("zero cursor");
    cursors
        .write(
            &update(&Scope::new("", "7", ""), 9, CursorWrite::Advance),
            deadline(),
        )
        .await
        .expect("no room");
    cursors
        .write(
            &update(&Scope::new("1", " ", ""), 9, CursorWrite::Advance),
            deadline(),
        )
        .await
        .expect("no user");
    let stored = rows(&state).await;
    let keys = stored
        .iter()
        .map(|(room, user, thread, cursor, _)| format!("{room}/{user}/{thread}={cursor}"))
        .collect::<Vec<_>>();
    assert_eq!(keys, ["1/7/=6", "1/7/99=5"]);
    assert!(stored.iter().all(|row| row.4 > 1_600_000_000_000));
    assert_eq!(
        cursors.load(&Scope::new("1", "", "")).await.expect("load"),
        None
    );
    assert_eq!(
        cursors.load(&Scope::new("2", "7", "")).await.expect("load"),
        None
    );
}

#[tokio::test]
async fn expired_write_deadline_fails_without_touching_the_row() {
    let state = TempState::open().await;
    let cursors = SummaryCursors::new(state.db.clone());
    let scope = Scope::new("1", "7", "");
    cursors
        .write(&update(&scope, 5, CursorWrite::Advance), deadline())
        .await
        .expect("first");
    let expired = Instant::now()
        .checked_sub(Duration::from_secs(1))
        .expect("past instant");
    let error = cursors
        .write(&update(&scope, 9, CursorWrite::Advance), expired)
        .await
        .expect_err("expired deadline");
    assert!(
        Chain(&error)
            .to_string()
            .starts_with("store cursor: upsert chat_summary_cursors: "),
        "{error}"
    );
    assert_eq!(cursors.load(&scope).await.expect("load"), Some(5));
}
