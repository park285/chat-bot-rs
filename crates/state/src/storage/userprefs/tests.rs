use std::assert_matches;
use std::sync::Arc;

use super::{Error, Preferences, Store};
use crate::testsupport::TempState;

const USER: &str = "user-1";

async fn open() -> (TempState, Store) {
    let state = TempState::open().await;
    let store = Store::new(Arc::clone(&state.db));
    (state, store)
}

async fn preferences(store: &Store, user: &str) -> Preferences {
    store.preferences(user).await.expect("read preferences")
}

#[tokio::test]
async fn unknown_and_blank_users_get_the_defaults() {
    let (state, store) = open().await;
    let defaults = Preferences {
        thread_replies_enabled: true,
        persona_id: String::new(),
    };
    assert_eq!(preferences(&store, USER).await, defaults);
    assert_eq!(preferences(&store, " \t ").await, defaults);
    state.close().await;
}

#[tokio::test]
async fn thread_reply_preference_persists() {
    let (state, store) = open().await;
    store
        .set_thread_replies_enabled(USER, false)
        .await
        .expect("disable thread replies");
    assert!(
        !preferences(&store, &format!(" {USER} "))
            .await
            .thread_replies_enabled
    );
    state.close().await;
}

#[tokio::test]
async fn persona_round_trips_trimmed_and_resets_to_default() {
    let (state, store) = open().await;
    for (write, want) in [
        ("sosuke", "sosuke"),
        ("miku", "miku"),
        ("  sosuke\t", "sosuke"),
        ("", ""),
    ] {
        store
            .set_persona_id(USER, write)
            .await
            .expect("set persona");
        assert_eq!(
            preferences(&store, USER).await.persona_id,
            want,
            "{write:?}"
        );
    }
    state.close().await;
}

#[tokio::test]
async fn persona_and_thread_preferences_do_not_overwrite_each_other() {
    let (state, store) = open().await;
    store
        .set_thread_replies_enabled(USER, false)
        .await
        .expect("disable thread replies");
    store
        .set_persona_id(USER, "miku")
        .await
        .expect("set persona");
    assert!(!preferences(&store, USER).await.thread_replies_enabled);
    store
        .set_thread_replies_enabled(USER, true)
        .await
        .expect("enable thread replies");
    let want = Preferences {
        thread_replies_enabled: true,
        persona_id: "miku".to_owned(),
    };
    assert_eq!(preferences(&store, USER).await, want);
    state.close().await;
}

#[tokio::test]
async fn writes_for_a_blank_user_are_rejected() {
    let (state, store) = open().await;
    let persona = store.set_persona_id(" \t ", "sosuke").await;
    let thread = store.set_thread_replies_enabled("", false).await;
    assert_matches!(persona, Err(Error::MissingUserId), "{persona:?}");
    assert_matches!(thread, Err(Error::MissingUserId), "{thread:?}");
    state.close().await;
}

#[tokio::test]
async fn the_persona_column_keeps_its_migration_contract() {
    let (state, _store) = open().await;
    let column = state
        .db
        .read(|connection| {
            connection
                .query_row(
                    "SELECT type, \"notnull\", dflt_value FROM pragma_table_info('user_preferences') WHERE name = 'persona_id'",
                    [],
                    |row| Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?, row.get::<_, Option<String>>(2)?)),
                )
                .map_err(Error::sql("read column contract"))
        })
        .await
        .expect("read persona column");
    assert_eq!(column, ("TEXT".to_owned(), true, Some("''".to_owned())));
    state.close().await;
}
