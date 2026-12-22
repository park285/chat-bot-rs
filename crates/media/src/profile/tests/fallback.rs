use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};

use chatbot_state::testsupport::TempState;
use iris_client::{
    MemberListResponse, NicknameHistoryEntry, NicknameHistorySearchMatch,
    NicknameHistorySearchResponse, RoomEventRecord,
};

use sqlitedb::rusqlite;

use super::super::{
    IrisLookup, Lookup, LookupError, NicknameProjection, ProjectionError, ProjectionStore,
    RoomDirectory, SearchSnapshot,
};
use super::{Directory, ROOM, Requests, guard};

const NAME: &str = "카푸";
const ABSENT: &str = "없는닉";

struct Setup<D> {
    state: TempState,
    projection: NicknameProjection,
    lookup: IrisLookup<D>,
    requests: Requests,
}

impl Setup<Directory> {
    async fn open(search: NicknameHistorySearchResponse) -> Self {
        let directory = Directory {
            search,
            ..Directory::default()
        };
        let requests = Arc::clone(&directory.requests);
        Self::over(directory, requests).await
    }
}

impl<D: RoomDirectory> Setup<D> {
    async fn over(directory: D, requests: Requests) -> Self {
        let state = TempState::open().await;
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

fn renamed(user_id: i64, previous: &str, current: &str) -> NicknameHistorySearchMatch {
    let mut entry = NicknameHistoryEntry::default();
    entry.previous_display_name = previous.to_owned();
    entry.current_display_name = current.to_owned();
    entry.source_log_id = user_id;
    entry.created_at_ms = 1_700_000_000_000 + user_id;
    let mut found = NicknameHistorySearchMatch::default();
    found.user_id = user_id;
    found.latest_nickname = current.to_owned();
    found.history = vec![entry];
    found
}

fn response(complete: bool, users: i64) -> NicknameHistorySearchResponse {
    let matches = (1..=users)
        .map(|user_id| renamed(user_id, "알파", NAME))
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
async fn expired_marker_falls_back_to_iris() {
    let setup = Setup::open(response(true, 1)).await;
    setup.mark_absent(ABSENT).await;
    assert_eq!((setup.found(ABSENT).await, setup.searches()), (0, 0));
    setup
        .exec("UPDATE nickname_projection_negative_queries SET expires_at = 0")
        .await;
    assert_eq!((setup.found(ABSENT).await, setup.searches()), (1, 1));
    setup.close().await;
}

fn broken() -> ProjectionError {
    ProjectionError::Sql("projection test", rusqlite::Error::InvalidQuery)
}

#[derive(Default)]
struct Faulty {
    negative_fails: bool,
    writes: Arc<AtomicUsize>,
}

impl ProjectionStore for Faulty {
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

struct RenameLog {
    head: Arc<AtomicI64>,
    requests: Requests,
}

impl RoomDirectory for RenameLog {
    type Error = std::io::Error;

    fn members(
        &self,
        _: i64,
    ) -> impl Future<Output = Result<MemberListResponse, Self::Error>> + Send {
        ready(Ok(MemberListResponse::default()))
    }

    fn members_refreshing_profile(
        &self,
        _: i64,
        _: i64,
    ) -> impl Future<Output = Result<MemberListResponse, Self::Error>> + Send {
        ready(Ok(MemberListResponse::default()))
    }

    fn latest_nickname_events(
        &self,
        _: i64,
        _: i64,
        _: u64,
    ) -> impl Future<Output = Result<Vec<RoomEventRecord>, Self::Error>> + Send {
        ready(Ok(Vec::new()))
    }

    fn search_nickname_exact(
        &self,
        _: i64,
        name: &str,
        _: u64,
    ) -> impl Future<Output = Result<NicknameHistorySearchResponse, Self::Error>> + Send {
        guard(&self.requests).push(vec![name.to_owned()]);
        let mut search = response(true, 0);
        search.durable_head_source_log_id = self.head.load(Ordering::SeqCst);
        search.matches = [(1, "알파", NAME), (2, "베타", NAME)]
            .into_iter()
            .filter(|(_, previous, current)| [*previous, *current].contains(&name))
            .map(|(user_id, previous, current)| renamed(user_id, previous, current))
            .collect();
        ready(Ok(search))
    }
}

async fn rename_log() -> (Setup<RenameLog>, Arc<AtomicI64>) {
    let head = Arc::new(AtomicI64::new(7));
    let requests = Requests::default();
    let directory = RenameLog {
        head: Arc::clone(&head),
        requests: Arc::clone(&requests),
    };
    (Setup::over(directory, requests).await, head)
}

#[tokio::test]
async fn searching_one_name_never_hides_users_of_another_name() {
    let (setup, _) = rename_log().await;
    assert_eq!(setup.found("알파").await, 1);
    assert_eq!((setup.found(NAME).await, setup.searches()), (2, 2));
    setup.close().await;
}

#[tokio::test]
async fn an_unrelated_search_after_a_new_event_does_not_revive_older_results() {
    let (setup, head) = rename_log().await;
    assert_eq!(setup.found("알파").await, 1);
    head.store(8, Ordering::SeqCst);
    let advanced = setup.projection.advance_head(ROOM, 8).await;
    advanced.expect("advance head");
    assert_eq!(setup.found(ABSENT).await, 0);
    assert_eq!((setup.found(NAME).await, setup.searches()), (2, 3));
    setup.close().await;
}
