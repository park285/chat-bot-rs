use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::{Duration, Instant};

use chatbot_state::testsupport::TempState;

use crate::emoticon::fixture::sample_pack;
use crate::emoticon::{
    DEFAULT_RATE_LIMIT, DEFAULT_RATE_WINDOW, Emoticons, PreparedPack, RateLimiter, Request,
    Response, Settings, Store, sync_pack,
};

fn req(query: &str, room: &str, user: &str, at: Instant) -> Request {
    Request {
        pack: "packcon",
        query: query.to_owned(),
        sub_arg: String::new(),
        room: room.to_owned(),
        user: user.to_owned(),
        at,
    }
}

#[tokio::test]
async fn emoticon_pack_sync_respond_and_manifest_bounds_hold() {
    let state = TempState::open().await;
    let source = tempfile::tempdir().expect("tempdir");
    sample_pack().write(source.path());
    let pack =
        PreparedPack::from_dir("packcon", &source.path().join("packcon")).expect("prepare pack");
    sync_pack(&state.db, pack).await.expect("sync sample pack");

    let store = Store::new(Arc::clone(&state.db), Settings::default(), None);
    let emoticons = Emoticons::new(
        store,
        RateLimiter::new(DEFAULT_RATE_LIMIT, DEFAULT_RATE_WINDOW),
    );
    let now = Instant::now();
    let reply = emoticons.respond(&req("죽어", "r1", "u1", now)).await;
    assert!(matches!(reply, Response::Image(_)), "{reply:?}");

    let help = emoticons.respond(&req("목록", "r1", "u1", now)).await;
    assert!(matches!(help, Response::Text(_)), "{help:?}");

    let oversized = tempfile::tempdir().expect("oversized");
    let big_manifest = format!(
        "{{\"version\":1,\"pad\":\"{}\"}}",
        "a".repeat((1 << 20) + 16)
    );
    std::fs::write(oversized.path().join("manifest.json"), big_manifest).expect("write manifest");
    assert!(PreparedPack::from_dir("big", oversized.path()).is_err());

    let limited = Emoticons::new(
        Store::new(Arc::clone(&state.db), Settings::default(), None),
        RateLimiter::new(NonZeroUsize::new(1).expect("one"), Duration::from_secs(60)),
    );
    let first = limited.respond(&req("죽어", "r2", "u2", now)).await;
    assert!(matches!(first, Response::Image(_)));
    let second = limited.respond(&req("죽어", "r2", "u2", now)).await;
    assert!(matches!(second, Response::Text(_)));
    state.close().await;
}
