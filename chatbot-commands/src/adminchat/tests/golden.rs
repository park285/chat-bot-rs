use std::sync::{Arc, PoisonError};

use chatbot_admin::fixture::{Fake, SessionFault, entry, turn};
use chatbot_admin::{Role, RuntimeSummary};
use chatbot_emoticon::parse::Command;
use chatbot_session::messages::Catalog;

use super::{MESSAGES, Runtime, authorizer, context, rooms};
use crate::adminchat::{Chat, Controller};

fn build_controller(fake: Fake, rate_limit: u64) -> Controller<Runtime> {
    let catalog = Arc::new(Catalog::from_yaml(MESSAGES).expect("catalog"));
    let users = [
        ("admin-1", Role::Admin),
        ("viewer-1", Role::Viewer),
        ("op-1", Role::Operator),
    ];
    let runtime = RuntimeSummary {
        guard_enabled: true,
        transport: "h3".to_owned(),
        ..RuntimeSummary::default()
    };
    let chat = Chat::new(
        &rooms(&["room-1", " room-2 "]),
        Some(authorizer(&users, rate_limit)),
        runtime,
    );
    Controller::new(
        chat,
        catalog,
        Runtime {
            fake,
            ..Runtime::default()
        },
    )
}

#[tokio::test]
async fn admin_chat_executes_status_session_and_reset() {
    let fake = Fake {
        turns: vec![turn("user", "질문", "2026-03-13T01:00:00Z")],
        entries: vec![entry(
            "session_reset",
            "admin-1",
            ["room-1", "", "user-1"],
            "2026-03-13T01:01:00Z",
        )],
        ..Fake::default()
    };
    let recorded = fake.recorded();
    let controller = build_controller(fake, 100);
    let room = context("room-1", "admin-1");
    for line in [
        "!관리자 상태",
        "!관리자 세션 room-1 userId=user-1",
        "!관리자 세션리셋 room-1 userId=user-1",
    ] {
        let Some(Command::Admin(cmd)) = Command::parse(line) else {
            panic!("expected admin command: {line}");
        };
        controller.handle(&room, &cmd).await;
    }
    let reply_count = controller
        .runtime
        .replies
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .len();
    assert_eq!(reply_count, 3);
    let rec = recorded.lock().unwrap_or_else(PoisonError::into_inner);
    assert_eq!(rec.loads.len(), 1);
    assert_eq!(rec.resets.len(), 1);
    assert_eq!(rec.appended.len(), 1);
}

#[tokio::test]
async fn admin_chat_denies_viewer_reset() {
    let failing = build_controller(
        Fake {
            session_fault: SessionFault::Failed,
            ..Fake::default()
        },
        100,
    );
    let Some(Command::Admin(cmd)) = Command::parse("!관리자 세션리셋 room-1 userId=user-1")
    else {
        panic!("expected reset command");
    };
    failing.handle(&context("room-1", "viewer-1"), &cmd).await;
    let denied_count = failing
        .runtime
        .replies
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .len();
    assert_eq!(denied_count, 1);
    let reset_count = failing
        .runtime
        .fake
        .recorded()
        .lock()
        .expect("rec")
        .resets
        .len();
    assert_eq!(reset_count, 0);
}
