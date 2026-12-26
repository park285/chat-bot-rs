use std::sync::Arc;
use std::time::{Duration, Instant};

use chatbot_emoticon::fixture::{sample_pack, sync_fixture_pack};
use chatbot_emoticon::parse::EmoticonCommand;
use chatbot_emoticon::{
    DEFAULT_RATE_LIMIT, DeliverySettlement, Emoticons, Settings, StoredDelivery,
};
use chatbot_features::types::IncomingMessage;
use chatbot_features::types::MessageContext;
use chatbot_inbox::{Outcome, Processing};
use chatbot_state::testsupport::TempState;
use chatbot_state::testsupport::logs::Logs;

use super::fixture::{Fixture, ROOM, Setup, message};
use super::{Transport, bodies, meta, replies, sent};
use crate::commands::emoticon::emoticon;
use crate::reply::Replies;
use crate::scope::Attribution;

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
        &MessageContext {
            canonical_message_id: "list-message".into(),
            ..threaded()
        },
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

async fn selected_reply(state: &TempState) -> chatbot_features::types::ImageReplyCommand {
    use chatbot_emoticon::Store;
    let store = Store::new(Arc::clone(&state.db), Settings::default(), None).with_picker(|_| 0);
    let selection = store.prepare("packcon", "썰스").await.expect("prepare");
    let image = store
        .select(&selection, &meta().room_id)
        .await
        .expect("select");
    let StoredDelivery::Prepared(first) = store
        .prepare_delivery(&meta(), &image)
        .await
        .expect("persist before sending")
    else {
        panic!("prepared selection");
    };
    first
}

#[tokio::test]
async fn competing_image_selections_keep_the_first_persisted_bytes_and_identity() {
    use chatbot_emoticon::Store;
    let state = TempState::open().await;
    sync_fixture_pack(&state.db, &sample_pack()).await;
    let first = selected_reply(&state).await;
    let store =
        Store::new(Arc::clone(&state.db), Settings::default(), None).with_picker(|len| len - 1);
    let selection = store.prepare("packcon", "썰스").await.expect("prepare");
    let different = store
        .select(&selection, &meta().room_id)
        .await
        .expect("other image");
    assert_ne!(first.image_data.as_ref(), different.data.as_ref());
    let raced = store
        .prepare_delivery(&meta(), &different)
        .await
        .expect("first selection wins");
    assert_eq!(raced, StoredDelivery::Prepared(first));
    state.close().await;
}

#[tokio::test]
async fn selected_image_and_request_id_survive_restart_and_pack_removal() {
    use chatbot_emoticon::{RateLimiter, Store};
    let state = TempState::open().await;
    sync_fixture_pack(&state.db, &sample_pack()).await;
    let first = selected_reply(&state).await;
    let removed = state
        .exec("DELETE FROM emoticon_packs WHERE name = 'packcon'", vec![])
        .await
        .expect("remove pack");
    assert_eq!(removed, 1);
    state.db.close().await.expect("stop");
    let reopened = Arc::new(state.reopen().await);
    let emoticons = Arc::new(Emoticons::new(
        Store::new(Arc::clone(&reopened), Settings::default(), None),
        RateLimiter::default(),
    ));
    let restored = emoticons
        .store()
        .load_delivery(&meta())
        .await
        .expect("read")
        .expect("persisted image");
    assert_eq!(restored, StoredDelivery::Prepared(first.clone()));
    let replies = replies(Transport::default());
    assert!(
        emoticon(
            &replies,
            &emoticons,
            &meta(),
            EmoticonCommand::packcon("썰스")
        )
        .await
    );
    assert_eq!(sent(&replies)[0].request_id, first.client_request_id);
    assert_eq!(sent(&replies)[0].kind, "image");
    reopened.close().await.expect("close");
}

async fn settled_outcome(replies: &Replies<Transport>, emoticons: &Arc<Emoticons>) -> Outcome {
    let processing = Processing::default();
    Attribution::Message(processing.clone())
        .scope(emoticon(
            replies,
            emoticons,
            &meta(),
            EmoticonCommand::packcon("썰스"),
        ))
        .await;
    processing.settled().await
}

#[tokio::test]
async fn an_unreadable_receipt_before_any_send_is_retried() {
    let (state, emoticons) = seeded().await;
    state
        .exec("DROP TABLE emoticon_command_replies", vec![])
        .await
        .expect("fault");
    let replies = replies(Transport::default());
    let outcome = settled_outcome(&replies, &emoticons).await;
    assert_eq!((outcome, sent(&replies).len()), (Outcome::Failed, 0));
    state.close().await;
}

#[tokio::test]
async fn an_unstored_selection_before_any_send_is_retried_and_then_sent_once() {
    let (state, emoticons) = seeded().await;
    state
        .exec(
            "CREATE TRIGGER fail_selection BEFORE INSERT ON emoticon_command_replies BEGIN SELECT RAISE(ABORT,'fixture'); END",
            vec![],
        )
        .await
        .expect("fault");
    let replies = replies(Transport::default());
    let outcome = settled_outcome(&replies, &emoticons).await;
    assert_eq!((outcome, sent(&replies).len()), (Outcome::Failed, 0));
    state
        .exec("DROP TRIGGER fail_selection", vec![])
        .await
        .expect("repair");
    let outcome = settled_outcome(&replies, &emoticons).await;
    assert_eq!((outcome, sent(&replies).len()), (Outcome::Success, 1));
    state.close().await;
}

#[tokio::test]
async fn unstored_selections_never_spend_the_senders_image_allowance() {
    let (state, emoticons) = seeded().await;
    let replies = replies(Transport::default());
    let send_as = async |id: &str| {
        let meta = MessageContext {
            canonical_message_id: id.into(),
            ..meta()
        };
        emoticon(
            &replies,
            &emoticons,
            &meta,
            EmoticonCommand::packcon("죽어"),
        )
        .await
    };
    let kinds = || -> Vec<_> { sent(&replies).into_iter().map(|sent| sent.kind).collect() };
    assert!(send_as("earlier-image").await);
    state
        .exec(
            "CREATE TRIGGER fail_selection BEFORE INSERT ON emoticon_command_replies BEGIN SELECT RAISE(ABORT,'fixture'); END",
            vec![],
        )
        .await
        .expect("fault");
    for _ in 0..=DEFAULT_RATE_LIMIT.get() {
        let outcome = settled_outcome(&replies, &emoticons).await;
        assert_eq!((outcome, kinds()), (Outcome::Failed, vec!["image"]));
    }
    state
        .exec("DROP TRIGGER fail_selection", vec![])
        .await
        .expect("repair");
    let outcome = settled_outcome(&replies, &emoticons).await;
    assert_eq!(
        (outcome, kinds()),
        (Outcome::Success, vec!["image", "image"])
    );
    assert!(send_as("over-the-limit").await);
    assert_eq!(kinds(), vec!["image", "image", "message"]);
    state.close().await;
}

#[tokio::test]
async fn terminal_emoticon_deliveries_never_resend_and_release_the_image_bytes() {
    use chatbot_emoticon::{RateLimiter, Store};
    for (settlement, stored, expected) in [
        (
            DeliverySettlement::Delivered,
            StoredDelivery::Delivered,
            Outcome::Success,
        ),
        (
            DeliverySettlement::Unknown,
            StoredDelivery::Unknown,
            Outcome::Unknown,
        ),
        (
            DeliverySettlement::Failed,
            StoredDelivery::Failed,
            Outcome::Permanent,
        ),
    ] {
        let (state, emoticons) = seeded().await;
        selected_reply(&state).await;
        emoticons
            .store()
            .settle_delivery(&meta(), settlement)
            .await
            .expect("settle");
        state.db.close().await.expect("stop");
        let reopened = Arc::new(state.reopen().await);
        let emoticons = Arc::new(Emoticons::new(
            Store::new(Arc::clone(&reopened), Settings::default(), None),
            RateLimiter::default(),
        ));
        assert_eq!(
            emoticons
                .store()
                .load_delivery(&meta())
                .await
                .expect("load"),
            Some(stored)
        );
        let replies = replies(Transport::default());
        assert_eq!(settled_outcome(&replies, &emoticons).await, expected);
        assert_eq!(sent(&replies).len(), 0);
        assert_eq!(stored_receipt(&reopened).await.1, 0);
        reopened.close().await.expect("close");
    }
}

async fn stored_receipt(db: &chatbot_state::storage::statedb::StateDb) -> (String, i64) {
    db.read(|connection| {
        connection
            .query_row(
                "SELECT state, length(data) FROM emoticon_command_replies",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|source| chatbot_emoticon::Error::Storage(source.to_string()))
    })
    .await
    .expect("receipt")
}

#[tokio::test]
async fn late_settlements_preserve_the_first_terminal_receipt() {
    let outcomes = [
        (DeliverySettlement::Retry, "prepared", None),
        (
            DeliverySettlement::Delivered,
            "handoff_completed",
            Some(StoredDelivery::Delivered),
        ),
        (
            DeliverySettlement::Unknown,
            "outcome_unknown",
            Some(StoredDelivery::Unknown),
        ),
        (
            DeliverySettlement::Failed,
            "failed",
            Some(StoredDelivery::Failed),
        ),
    ];
    for first in &outcomes {
        for late in &outcomes {
            check_settlements(first, late).await;
        }
    }
}

type SettlementCase = (DeliverySettlement, &'static str, Option<StoredDelivery>);

async fn check_settlements(first: &SettlementCase, late: &SettlementCase) {
    let (_, column, terminal) = first.2.as_ref().map_or(late, |_| first);
    let (state, emoticons) = seeded().await;
    let prepared = selected_reply(&state).await;
    let store = emoticons.store();
    store
        .settle_delivery(&meta(), first.0)
        .await
        .expect("first settlement");
    let observed = store
        .settle_delivery(&meta(), late.0)
        .await
        .expect("late settlement");
    let bytes = terminal.as_ref().map_or_else(
        || i64::try_from(prepared.image_data.len()).expect("image length"),
        |_| 0,
    );
    let expected = terminal
        .clone()
        .unwrap_or(StoredDelivery::Prepared(prepared));
    assert_eq!(observed, expected, "{first:?} then {late:?}");
    assert_stored_receipt(&state, &emoticons, expected, ((*column).to_owned(), bytes)).await;
    state.close().await;
}

async fn assert_stored_receipt(
    state: &TempState,
    emoticons: &Emoticons,
    expected: StoredDelivery,
    receipt: (String, i64),
) {
    let stored = emoticons
        .store()
        .load_delivery(&meta())
        .await
        .expect("reload");
    assert_eq!(stored, Some(expected));
    assert_eq!(stored_receipt(&state.db).await, receipt);
}

#[tokio::test]
async fn retryable_image_failure_keeps_retry_outcome_even_when_notice_fails_permanently() {
    use chatbot_features::irisreply::{FailureClass, TransportError};
    let (state, emoticons) = seeded().await;
    let transport = Transport::default();
    let mut failed_image = iris_client::ReplyAcceptedResponse::default();
    failed_image.success = true;
    failed_image.delivery = "failed".to_owned();
    failed_image.request_id = "req-img".to_owned();
    failed_image.room = "505".to_owned();
    failed_image.kind = "image".to_owned();
    transport.script().responses.push_back(Ok(failed_image));
    transport
        .script()
        .responses
        .push_back(Err(TransportError::new(
            FailureClass {
                permanent: true,
                ..FailureClass::default()
            },
            "permanent notice failure",
        )));
    let replies = replies(transport);
    let outcome = settled_outcome(&replies, &emoticons).await;
    assert_eq!(outcome, Outcome::Failed);
    let sent_items = sent(&replies);
    assert_eq!(sent_items.len(), 2);
    assert_eq!(sent_items[0].kind, "image");
    assert_eq!(sent_items[1].kind, "message");
    assert_ne!(sent_items[0].request_id, sent_items[1].request_id);
    assert!(sent_items[1].request_id.contains("emoticon_send_failed"));
    state.close().await;
}
