use std::sync::Arc;
use std::time::{Duration, Instant};

use super::fixture::{Fixture, ROOM, Setup, message};
use super::{Transport, bodies, meta, replies, sent};
use crate::bot::emoticon::tests::support::{sample_pack, sync_fixture_pack};
use crate::bot::emoticon::{Emoticons, Settings};
use crate::bot::parse::EmoticonCommand;
use crate::bot::service::commands::emoticon::emoticon;
use crate::bot::types::IncomingMessage;
use crate::bot::types::MessageContext;
use crate::inbox::Processing;
use crate::tests::support::TempState;
use crate::tests::support::logs::Logs;

const SEND_FAILED: &str = "이모티콘을 전송하지 못했습니다. 잠시 후 다시 시도해주세요.";
const NOT_READY: &str = "이모티콘 데이터가 아직 준비되지 않았습니다.";

fn threaded() -> MessageContext {
    MessageContext {
        thread_id: "thread-7".to_owned(),
        thread_scope: 2,
        thread_replies: Some(true),
        ..meta()
    }
}

async fn seeded() -> (TempState, Arc<Emoticons>) {
    let state = TempState::open().await;
    sync_fixture_pack(&state.db, &sample_pack()).await;
    let emoticons = Arc::new(Emoticons::open(
        Arc::clone(&state.db),
        Settings::default(),
        None,
    ));
    (state, emoticons)
}

#[tokio::test]
async fn images_and_texts_are_always_sent_to_the_room_root() {
    let (state, emoticons) = seeded().await;
    let replies = replies(Transport::default());
    let image = emoticon(
        &replies,
        &emoticons,
        &threaded(),
        EmoticonCommand::packcon("죽어"),
    )
    .await;
    let listed = emoticon(
        &replies,
        &emoticons,
        &threaded(),
        EmoticonCommand::packcon("목록"),
    )
    .await;
    let delivered: Vec<_> = sent(&replies)
        .into_iter()
        .map(|sent| (sent.kind, sent.room, sent.thread_id))
        .collect();
    let root = |kind| (kind, "505".to_owned(), String::new());
    assert_eq!((image, listed), (true, true));
    assert_eq!(delivered, vec![root("image"), root("message")]);
    state.close().await;
}

#[tokio::test]
async fn a_failed_image_send_is_logged_without_the_user_and_answered_with_text() {
    let (state, emoticons) = seeded().await;
    let replies = replies(Transport::failing([true]));
    let (logs, guard) = Logs::capture();
    let delivered = emoticon(
        &replies,
        &emoticons,
        &meta(),
        EmoticonCommand::packcon("죽어"),
    )
    .await;
    drop(guard);
    assert!(delivered);
    assert_eq!(
        bodies(&replies),
        vec![String::new(), SEND_FAILED.to_owned()]
    );
    assert_eq!(logs.count("send_emoticon_image_failed"), 1);
    logs.assert_absent(&["12345"]);
    state.close().await;
}

#[tokio::test]
async fn a_missing_pack_answers_that_emoticons_are_not_ready() {
    let state = TempState::open().await;
    let emoticons = Arc::new(Emoticons::open(
        Arc::clone(&state.db),
        Settings::default(),
        None,
    ));
    let replies = replies(Transport::default());
    emoticon(&replies, &emoticons, &meta(), EmoticonCommand::packcon("")).await;
    assert_eq!(bodies(&replies), vec![NOT_READY.to_owned()]);
    state.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn warmup_fills_the_cache_and_stops_cleanly() {
    let (state, emoticons) = seeded().await;
    let warmup = emoticons.start_warmup();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !warmup.is_finished() && Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert!(
        warmup
            .stop(tokio::time::Instant::now() + Duration::from_secs(5))
            .await
    );
    assert_eq!(emoticons.store().stats().entries, 4);
    state.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_warmup_before_it_runs_still_joins() {
    let state = TempState::open().await;
    let emoticons = Arc::new(Emoticons::open(
        Arc::clone(&state.db),
        Settings::default(),
        None,
    ));
    let warmup = emoticons.start_warmup();
    assert!(
        warmup
            .stop(tokio::time::Instant::now() + Duration::from_secs(5))
            .await
    );
    state.close().await;
}

#[tokio::test]
async fn a_threaded_command_reaches_the_handler_and_answers_at_the_root() {
    let fixture = Fixture::start(Setup::default()).await;
    sync_fixture_pack(&fixture.state.db, &sample_pack()).await;
    let threaded = IncomingMessage {
        thread_id: "thread-7".to_owned(),
        thread_scope: 2,
        ..message("301", "!팩콘 죽어")
    };
    fixture
        .service
        .handle_incoming(&Processing::default(), threaded)
        .await;
    fixture
        .until(|fixture| !fixture.iris.sent().is_empty())
        .await;
    let delivered: Vec<_> = fixture
        .iris
        .sent()
        .into_iter()
        .map(|sent| (sent.kind, sent.room, sent.thread_id))
        .collect();
    assert_eq!(delivered, vec![("image", ROOM.to_owned(), String::new())]);
    fixture.close().await;
}
