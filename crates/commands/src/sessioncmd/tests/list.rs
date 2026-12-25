use std::collections::HashMap;

use chatbot_session::memoryv2::memtypes::Timestamp;
use chatbot_session::{SessionMetadata, SessionRef};

use super::{Fixture, LIMITS, context};
use crate::sessioncmd::list::render;

const APRIL_6_1234_UTC: i64 = 1_775_478_840;

fn entry(session_id: &str) -> SessionRef {
    SessionRef {
        session_id: session_id.to_owned(),
        last_activity: Timestamp::from_unix_seconds(APRIL_6_1234_UTC).expect("timestamp"),
    }
}

#[tokio::test]
async fn list_shows_each_session_with_its_preview() {
    let fixture = Fixture::open(LIMITS).await;
    fixture.seed(1, "", "첫 번째 세션").await;
    fixture.seed(2, "", "두 번째\n세션").await;
    fixture.controller.list(&context("")).await;
    let replies = fixture.replies();
    let [reply] = replies.as_slice() else {
        panic!("expected one reply, got {replies:?}");
    };
    assert!(
        reply.starts_with("header\n[") && reply.ends_with(")\nfooter"),
        "{reply}"
    );
    assert!(reply.contains("[1] 첫 번째 세션 ("), "{reply}");
    assert!(reply.contains("[2] 두 번째 세션 ("), "{reply}");
    assert!(!reply.contains('\u{1f4cc}'), "{reply}");
    fixture.state.close().await;
}

#[tokio::test]
async fn empty_and_failed_lists_have_their_own_replies() {
    let fixture = Fixture::open(LIMITS).await;
    fixture.controller.list(&context("")).await;
    fixture
        .exec("DROP TABLE session_catalog_index", Vec::new())
        .await;
    fixture.controller.list(&context("")).await;
    assert_eq!(fixture.replies(), ["empty", "list_failed"]);
    fixture.state.close().await;
}

#[test]
fn list_lines_fall_back_and_shorten_in_kst() {
    let long = "가".repeat(45);
    let metadata = HashMap::from([
        (
            "with-preview".to_owned(),
            SessionMetadata {
                seq: 7,
                preview: long,
                ..SessionMetadata::default()
            },
        ),
        (
            "blank-preview".to_owned(),
            SessionMetadata {
                seq: 8,
                preview: "\u{200b} ".to_owned(),
                ..SessionMetadata::default()
            },
        ),
    ]);
    let refs = [
        entry("with-preview"),
        entry("blank-preview"),
        entry("01ARZ3NDEKTSV4RRFFQ69G5FAV"),
        entry(" "),
    ];
    let want = [
        format!("[7] {}\u{2026} (04-06 21:34)", "가".repeat(40)),
        "[8] blank-pr\u{2026} (04-06 21:34)".to_owned(),
        "[0] 01ARZ3ND\u{2026} (04-06 21:34)".to_owned(),
        "[0] unknown (04-06 21:34)".to_owned(),
    ];
    let mut output = String::new();
    render(&mut output, &refs, &metadata);
    assert_eq!(output, want.join("\n"));
}
