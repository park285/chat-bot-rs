use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chatbot_state::testsupport::TempState;
use iris_client::{
    NicknameHistoryEntry, NicknameHistorySearchMatch, NicknameHistorySearchResponse,
};

use sqlitedb::rusqlite;

use super::super::{
    IrisLookup, Lookup, LookupError, NicknameMatch, NicknameProjection, ProjectionError,
    ProjectionStore, SearchSnapshot,
};
use super::{Directory, ROOM, Requests, guard};

const NAME: &str = "카푸";
const ABSENT: &str = "없는닉";

struct Setup {
    state: TempState,
    projection: NicknameProjection,
    lookup: IrisLookup<Directory>,
    requests: Requests,
}

impl Setup {
    async fn open(search: NicknameHistorySearchResponse) -> Self {
        let state = TempState::open().await;
        let directory = Directory {
            search,
            ..Directory::default()
        };
        let requests = Arc::clone(&directory.requests);
        let projection = NicknameProjection::new(Arc::clone(&state.db));
        let lookup = IrisLookup::with_projection(directory, projection.clone());
        Self {
            state,
            projection,
            lookup,
            requests,
        }
    }

    fn searches(&self) -> usize {
        guard(&self.requests).len()
    }

    async fn found(&self, name: &str) -> usize {
        let found = self.lookup.search_nickname_exact(ROOM, name).await;
        found.expect("search").len()
    }

    async fn mark_absent(&self, query: &str) {
        let snapshot = SearchSnapshot {
            complete: true,
            durable_head: 7,
            query: query.to_owned(),
            matches: Vec::new(),
        };
        let written = self.projection.write_through(ROOM, snapshot).await;
        written.expect("negative write-through");
    }

    async fn exec(&self, statement: &str) {
        let applied = self.state.exec(statement, Vec::new()).await;
        applied.expect("statement");
    }

    async fn close(self) {
        drop(self.lookup);
        drop(self.projection);
        self.state.close().await;
    }
}

fn response(complete: bool, users: i64) -> NicknameHistorySearchResponse {
    let matches = (1..=users)
        .map(|user_id| {
            let mut entry = NicknameHistoryEntry::default();
            entry.previous_display_name = "알파".to_owned();
            entry.current_display_name = NAME.to_owned();
            entry.source_log_id = user_id;
            entry.created_at_ms = 1_700_000_000_000 + user_id;
            let mut found = NicknameHistorySearchMatch::default();
            found.user_id = user_id;
            found.latest_nickname = NAME.to_owned();
            found.history = vec![entry];
            found
        })
        .collect();
    let mut search = NicknameHistorySearchResponse::default();
    search.complete = complete;
    search.durable_head_source_log_id = 7;
    search.matches = matches;
    search
}

#[tokio::test]
async fn negative_marker_skips_iris() {
    let setup = Setup::open(response(true, 1)).await;
    setup.mark_absent(ABSENT).await;
    assert_eq!(setup.found(ABSENT).await, 0);
    assert_eq!(setup.searches(), 0);
    setup.close().await;
}

#[tokio::test]
async fn empty_projection_hit_falls_back_to_iris() {
    let setup = Setup::open(response(true, 1)).await;
    setup.mark_absent("알파").await;
    assert_eq!(setup.found(NAME).await, 1);
    assert_eq!(setup.searches(), 1);
    setup.close().await;
}

#[tokio::test]
async fn truncated_iris_result_is_not_served_from_the_projection() {
    let setup = Setup::open(response(true, 60)).await;
    assert_eq!(setup.found(NAME).await, 50);
    assert_eq!(setup.found(NAME).await, 50);
    assert_eq!(setup.searches(), 2);
    setup.close().await;
}

#[tokio::test]
async fn incomplete_iris_response_is_an_error_not_an_empty_result() {
    let setup = Setup::open(response(false, 1)).await;
    let found = setup.lookup.search_nickname_exact(ROOM, NAME).await;
    assert!(
        matches!(found, Err(LookupError::SearchIncomplete)),
        "{found:?}"
    );
    setup.close().await;
}

#[tokio::test]
async fn expired_projection_and_marker_fall_back_to_iris() {
    let setup = Setup::open(response(true, 1)).await;
    assert_eq!(setup.found(NAME).await, 1);
    assert_eq!(setup.found(NAME).await, 1);
    assert_eq!(setup.searches(), 1);
    setup
        .exec("UPDATE nickname_projection_sync_state SET expires_at = 0")
        .await;
    assert_eq!(setup.found(NAME).await, 1);
    assert_eq!(setup.searches(), 2);
    setup.mark_absent(ABSENT).await;
    assert_eq!(setup.found(ABSENT).await, 0);
    setup
        .exec("UPDATE nickname_projection_negative_queries SET expires_at = 0")
        .await;
    assert_eq!(setup.found(ABSENT).await, 1);
    assert_eq!(setup.searches(), 3);
    setup.close().await;
}

fn broken() -> ProjectionError {
    ProjectionError::Sql("projection test", rusqlite::Error::InvalidQuery)
}

#[derive(Default)]
struct Faulty {
    lookup_fails: bool,
    negative_fails: bool,
    writes: Arc<AtomicUsize>,
}

impl ProjectionStore for Faulty {
    fn lookup(
        &self,
        _: &str,
        _: &str,
    ) -> impl Future<Output = Result<Option<Vec<NicknameMatch>>, ProjectionError>> + Send {
        ready(if self.lookup_fails {
            Err(broken())
        } else {
            Ok(None)
        })
    }

    fn negative_lookup(
        &self,
        _: &str,
        _: &str,
    ) -> impl Future<Output = Result<bool, ProjectionError>> + Send {
        ready(if self.negative_fails {
            Err(broken())
        } else {
            Ok(false)
        })
    }

    fn write_through(
        &self,
        _: &str,
        _: SearchSnapshot,
    ) -> impl Future<Output = Result<(), ProjectionError>> + Send {
        self.writes.fetch_add(1, Ordering::SeqCst);
        ready(Ok(()))
    }
}

async fn search_with(store: Faulty, complete: bool) -> (Result<usize, LookupError>, usize, usize) {
    let writes = Arc::clone(&store.writes);
    let directory = Directory {
        search: response(complete, 1),
        ..Directory::default()
    };
    let requests = Arc::clone(&directory.requests);
    let lookup = IrisLookup::with_projection(directory, store);
    let found = lookup.search_nickname_exact(ROOM, NAME).await;
    let searches = guard(&requests).len();
    (
        found.map(|found| found.len()),
        searches,
        writes.load(Ordering::SeqCst),
    )
}

#[tokio::test]
async fn projection_lookup_error_falls_back_to_iris_and_writes_through() {
    let store = Faulty {
        lookup_fails: true,
        ..Faulty::default()
    };
    let (found, searches, writes) = search_with(store, true).await;
    assert_eq!((found.expect("search"), searches, writes), (1, 1, 1));
}

#[tokio::test]
async fn negative_lookup_error_falls_back_to_iris() {
    let store = Faulty {
        negative_fails: true,
        ..Faulty::default()
    };
    let (found, searches, writes) = search_with(store, true).await;
    assert_eq!((found.expect("search"), searches, writes), (1, 1, 1));
}

#[tokio::test]
async fn incomplete_iris_response_is_never_written_through() {
    let (found, searches, writes) = search_with(Faulty::default(), false).await;
    assert!(
        matches!(found, Err(LookupError::SearchIncomplete)),
        "{found:?}"
    );
    assert_eq!((searches, writes), (1, 0));
}

fn toggling(user_id: i64, changes: i64) -> NicknameHistorySearchMatch {
    let history = (0..changes)
        .rev()
        .map(|index| {
            let other = format!("다른닉{}", index / 2);
            let (previous, current) = if index % 2 == 0 {
                (NAME.to_owned(), other)
            } else {
                (other, NAME.to_owned())
            };
            let mut entry = NicknameHistoryEntry::default();
            entry.previous_display_name = previous;
            entry.current_display_name = current;
            entry.source_log_id = 10 + index;
            entry.created_at_ms = 1_700_000_000_000 + index;
            entry
        })
        .collect();
    let mut found = NicknameHistorySearchMatch::default();
    found.user_id = user_id;
    found.latest_nickname = NAME.to_owned();
    found.history = history;
    found
}

fn renamed_once(user_id: i64, current: &str) -> NicknameHistorySearchMatch {
    let mut entry = NicknameHistoryEntry::default();
    entry.previous_display_name = NAME.to_owned();
    entry.current_display_name = current.to_owned();
    entry.source_log_id = 5000;
    entry.created_at_ms = 1_700_000_005_000;
    let mut found = NicknameHistorySearchMatch::default();
    found.user_id = user_id;
    found.latest_nickname = current.to_owned();
    found.history = vec![entry];
    found
}

#[tokio::test]
async fn long_history_is_projected_whole_so_its_oldest_names_still_match() {
    let mut search = response(true, 0);
    search.matches = vec![toggling(7, 1002), renamed_once(8, "다른닉0")];
    let setup = Setup::open(search).await;
    assert_eq!(setup.found(NAME).await, 2);
    let found = setup.lookup.search_nickname_exact(ROOM, "다른닉0").await;
    let found = found.expect("projected search");
    let users: Vec<&str> = found.iter().map(|found| found.user_id.as_str()).collect();
    assert_eq!(users, ["8", "7"]);
    assert_eq!(setup.searches(), 1);
    setup.close().await;
}
