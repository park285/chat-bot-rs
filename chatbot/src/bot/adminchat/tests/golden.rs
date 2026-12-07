use std::sync::{Arc, PoisonError};

use serde_json::Value;

use super::{Runtime, authorizer, context, rooms};
use crate::admin::tests::golden::{Golden, problems, text};
use crate::admin::tests::support::{Fake, SessionFault};
use crate::admin::{DependencySnapshot, DependencyStatus, Role, RuntimeSummary};
use crate::bot::adminchat::{Chat, Controller};
use crate::bot::parse::Command;
use crate::messages::Catalog;

fn fake(golden: &Golden, case: &Value) -> Fake {
    let problems = problems(&case["problems"]);
    let bare = case["bare"] == true;
    Fake {
        turns: if bare {
            Vec::new()
        } else {
            Golden::turns(&golden.fixture["turns"])
        },
        entries: if bare { Vec::new() } else { golden.entries() },
        session_fault: match text(&case["sessionErr"]) {
            "busy" => SessionFault::Busy,
            "fail" | "detail" => SessionFault::Failed,
            _ => SessionFault::None,
        },
        append_fails: case["appendErr"] == true,
        list_fails: case["listErr"] == true,
        snapshot: DependencySnapshot {
            dependencies: DependencyStatus {
                valkey: true,
                state_db: problems.is_empty(),
                iris: true,
            },
            problems,
        },
        ..Fake::default()
    }
}

fn controller(golden: &Golden, case: &Value, catalog: &Arc<Catalog>) -> Controller<Runtime> {
    let users = [
        ("admin-1", Role::Admin),
        ("viewer-1", Role::Viewer),
        ("op-1", Role::Operator),
    ];
    let limit = case["rateLimit"].as_u64().unwrap_or(1000);
    let runtime = RuntimeSummary {
        guard_enabled: true,
        transport: "h3".to_owned(),
        ..RuntimeSummary::default()
    };
    let chat = Chat::new(
        &rooms(&["room-1", " room-2 "]),
        Some(authorizer(&users, limit)),
        runtime,
    );
    Controller::new(
        chat,
        Arc::clone(catalog),
        Runtime {
            fake: fake(golden, case),
            ..Runtime::default()
        },
    )
}

async fn deliver(
    controller: &Controller<Runtime>,
    at: &crate::bot::types::MessageContext,
    line: &str,
) {
    if let Some(Command::Admin(command)) = Command::parse(line) {
        controller.handle(at, &command).await;
    } else {
        controller
            .runtime
            .replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(("<not admin>".to_owned(), ""));
    }
}

fn target_rows(targets: &[crate::admin::Target]) -> Value {
    targets
        .iter()
        .map(|target| {
            serde_json::json!([
                target.room_id.as_str(),
                target.thread_id_str(),
                target.user_id.as_str()
            ])
        })
        .collect()
}

fn backend_rows(fake: &Fake) -> Value {
    let recorded = fake.recorded();
    let recorded = recorded.lock().unwrap_or_else(PoisonError::into_inner);
    let appended: Vec<Value> = recorded
        .appended
        .iter()
        .map(|event| serde_json::json!({"action": event.action, "adminUserId": event.admin_user_id, "roomId": event.room_id, "threadId": event.thread_id, "userId": event.user_id}))
        .collect();
    serde_json::json!({"loads": target_rows(&recorded.loads), "resets": target_rows(&recorded.resets), "appended": appended})
}

#[tokio::test]
async fn chat_golden_cases_replay() {
    let golden = Golden::load();
    let catalog = Arc::new(Catalog::from_yaml(super::MESSAGES).expect("catalog"));
    let mut replayed = 0;
    for case in golden.of("chat") {
        let controller = controller(&golden, case, &catalog);
        let at = context(text(&case["room"]), text(&case["user"]));
        for line in case["texts"].as_array().expect("texts") {
            deliver(&controller, &at, text(line)).await;
        }
        let replies = controller
            .runtime
            .replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let messages: Vec<&str> = replies
            .iter()
            .map(|(message, _)| message.as_str())
            .collect();
        let logs: Vec<&str> = replies.iter().map(|(_, log)| *log).collect();
        assert_eq!(
            serde_json::json!(messages),
            case["expect"]["replies"],
            "{case}"
        );
        assert_eq!(serde_json::json!(logs), case["expect"]["logs"], "{case}");
        let expected = &case["expect"];
        let want = serde_json::json!({"loads": expected["loads"], "resets": expected["resets"], "appended": expected["appended"]});
        assert_eq!(backend_rows(&controller.runtime.fake), want, "{case}");
        replayed += 1;
    }
    assert!(replayed > 80, "{replayed}");
}
