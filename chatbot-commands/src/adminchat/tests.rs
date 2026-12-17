mod golden;

use std::future::{Future, ready};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use chatbot_admin::audit::{self, ListOptions, ListPage};
use chatbot_admin::fixture::{Fake, SessionFault, entry, turn};
use chatbot_admin::{
    AuditTrail, Authorizer, DependencySnapshot, RateLimiter, Role, RuntimeSummary, SessionTargets,
    StatusSource, Target, TargetError,
};
use chatbot_features::parse::Command;
use chatbot_features::types::{MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_state::messages::Catalog;
use chatbot_state::session::Session;
use chatbot_state::testsupport::logs::Logs;

use super::{Chat, Controller};

const MESSAGES: &str = include_str!("../../../configs/messages.ko.yml");

type Sent = Vec<(String, &'static str)>;

#[derive(Default)]
struct Runtime {
    fake: Fake,
    replies: Mutex<Sent>,
}

impl PolicyReplier for Runtime {
    fn send_reply_with_policy(
        &self,
        _: &MessageContext,
        message: &str,
        policy: ReplyPolicy,
    ) -> impl Future<Output = bool> + Send {
        self.replies
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push((message.to_owned(), policy.failure_log));
        ready(true)
    }
}

impl StatusSource for Runtime {
    async fn dependency_status(&self) -> DependencySnapshot {
        self.fake.dependency_status().await
    }
}

impl SessionTargets for Runtime {
    async fn load_session_target(&self, target: &Target) -> Result<Option<Session>, TargetError> {
        self.fake.load_session_target(target).await
    }

    async fn reset_session_target(
        &self,
        target: &Target,
        event: audit::Event,
    ) -> Result<(), TargetError> {
        self.fake.reset_session_target(target, event).await
    }
}

impl AuditTrail for Runtime {
    async fn append_audit(&self, event: audit::Event) -> Result<(), audit::Error> {
        self.fake.append_audit(event).await
    }

    async fn list_audit(&self, options: ListOptions) -> Result<ListPage, audit::Error> {
        self.fake.list_audit(options).await
    }
}

fn authorizer(users: &[(&str, Role)], limit: u64) -> Arc<Authorizer> {
    let users = users.iter().map(|(id, role)| ((*id).to_owned(), *role));
    Arc::new(Authorizer::new(
        "test-token",
        users,
        RateLimiter::new(limit, Duration::from_mins(1)),
    ))
}

fn rooms(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| (*id).to_owned()).collect()
}

fn chat(users: &[(&str, Role)]) -> Option<Chat> {
    let runtime = RuntimeSummary {
        guard_enabled: true,
        transport: "h3".to_owned(),
        ..RuntimeSummary::default()
    };
    Chat::new(&rooms(&["room-1"]), Some(authorizer(users, 100)), runtime)
}

fn controller(chat: Option<Chat>, fake: Fake, catalog: Catalog) -> Controller<Runtime> {
    Controller::new(
        chat,
        Arc::new(catalog),
        Runtime {
            fake,
            ..Runtime::default()
        },
    )
}

fn context(room: &str, user: &str) -> MessageContext {
    MessageContext {
        room_id: room.to_owned(),
        user_id: user.to_owned(),
        ..MessageContext::default()
    }
}

async fn send(
    controller: &Controller<Runtime>,
    context: &MessageContext,
    text: &str,
) -> Vec<String> {
    let Some(Command::Admin(command)) = Command::parse(text) else {
        panic!("{text} is not an admin command");
    };
    controller.handle(context, &command).await;
    controller
        .runtime
        .replies
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|(message, _)| message.clone())
        .collect()
}

fn admin() -> Controller<Runtime> {
    controller(
        chat(&[("u1", Role::Admin)]),
        Fake::default(),
        Catalog::default(),
    )
}

#[test]
fn chat_needs_rooms_and_authorizer() {
    let runtime = RuntimeSummary::default;
    assert!(Chat::new(&rooms(&["  ", ""]), Some(authorizer(&[], 1)), runtime()).is_none());
    assert!(Chat::new(&rooms(&["r1"]), None, runtime()).is_none());
    let chat = Chat::new(
        &rooms(&["  ", "", "room-A", " room-B "]),
        Some(authorizer(
            &[("u1", Role::Admin), ("v1", Role::Viewer)],
            100,
        )),
        runtime(),
    )
    .expect("enabled");
    assert!(chat.room_allowed("room-A") && chat.room_allowed("  room-B  "));
    assert!(!chat.room_allowed("room-C") && !chat.room_allowed(""));
    assert_eq!(
        chat.authorize_user("  u1  ", Role::Viewer)
            .map(|principal| principal.role),
        Ok(Role::Admin)
    );
    assert!(chat.authorize_user("v1", Role::Operator).is_err());
    assert!(chat.authorize_user("unknown", Role::Viewer).is_err());
}

#[tokio::test]
async fn disabled_disallowed_and_unknown_users_get_no_reply() {
    let disabled = controller(None, Fake::default(), Catalog::default());
    assert_eq!(
        send(&disabled, &context("room-1", "u1"), "!관리자 상태").await,
        Vec::<String>::new()
    );
    let admin = admin();
    assert_eq!(
        send(&admin, &context("room-other", "u1"), "!관리자 상태").await,
        Vec::<String>::new()
    );
    assert_eq!(
        send(&admin, &context("room-1", "stranger"), "!관리자 상태").await,
        Vec::<String>::new()
    );
}

#[tokio::test]
async fn usage_and_unknown_actions_reply_with_usage() {
    let admin = admin();
    let replies = send(&admin, &context("room-1", "u1"), "!관리자 이상한").await;
    assert_eq!(replies, ["bot.admin.usage"]);
    let real = controller(
        chat(&[("u1", Role::Admin)]),
        Fake::default(),
        Catalog::from_yaml(MESSAGES).expect("catalog"),
    );
    let replies = send(&real, &context("room-1", "u1"), "!관리자").await;
    assert!(
        replies[0].starts_with("관리자 명령:\n!관리자 상태"),
        "{replies:?}"
    );
}

#[tokio::test]
async fn status_renders_dependency_snapshot() {
    let replies = send(&admin(), &context("room-1", "u1"), "!관리자 상태").await;
    assert_eq!(
        replies,
        [
            "관리자 상태: ready\n권한: u1 (admin)\n의존성: valkey=false iris=false stateDB=false\n런타임: guard=true metrics=false transport=h3\n문제: 없음"
        ]
    );
}

#[tokio::test]
async fn audit_lists_validates_and_reports_failures() {
    let fake = Fake {
        entries: vec![entry(
            "session_reset",
            "u1",
            ["", "", ""],
            "2026-03-13T01:00:00Z",
        )],
        ..Fake::default()
    };
    let listed = controller(chat(&[("u1", Role::Admin)]), fake, Catalog::default());
    let replies = send(&listed, &context("room-1", "u1"), "!관리자 감사 limit=5").await;
    assert!(
        replies[0].starts_with("관리자 감사: returned=1 total=1"),
        "{replies:?}"
    );
    let invalid = send(&admin(), &context("room-1", "u1"), "!관리자 감사 limit=-1").await;
    assert_eq!(
        invalid,
        ["admin audit command: limit must be a positive integer\nbot.admin.errors.invalid"]
    );
    let failing = controller(
        chat(&[("u1", Role::Admin)]),
        Fake {
            list_fails: true,
            ..Fake::default()
        },
        Catalog::default(),
    );
    let failed = send(&failing, &context("room-1", "u1"), "!관리자 감사").await;
    assert_eq!(
        failed,
        ["admin audit command: 감사 로그 조회 실패: admin audit log unavailable"]
    );
}

#[tokio::test]
async fn session_lookup_requires_room_and_user() {
    let fake = Fake {
        turns: vec![turn("user", "질문", "2026-03-13T01:00:00Z")],
        ..Fake::default()
    };
    let admin = controller(chat(&[("u1", Role::Admin)]), fake, Catalog::default());
    let at = context("room-1", "u1");
    assert_eq!(
        send(&admin, &at, "!관리자 세션").await[0],
        "admin session command: roomId is required\nbot.admin.errors.invalid"
    );
    assert_eq!(
        send(&admin, &at, "!관리자 세션 target-room").await[1],
        "admin session command: userId is required"
    );
    let found = send(&admin, &at, "!관리자 세션 target-room userId=u1").await;
    assert_eq!(
        found[2],
        "세션 조회: room=target-room thread= user=u1 returned=1 total=1 offset=0 limit=10\n1. 2026-03-13T01:00:00Z user: 질문"
    );
}

#[tokio::test]
async fn session_reset_requires_operator_and_records_audit() {
    let viewer = controller(
        chat(&[("v1", Role::Viewer)]),
        Fake::default(),
        Catalog::default(),
    );
    let denied = send(
        &viewer,
        &context("room-1", "v1"),
        "!관리자 세션리셋 target-room",
    )
    .await;
    assert_eq!(
        denied,
        ["admin session_reset command: bot.admin.errors.forbidden"]
    );
    let fake = Fake::default();
    let recorded = fake.recorded();
    let operator = controller(chat(&[("op1", Role::Operator)]), fake, Catalog::default());
    let done = send(
        &operator,
        &context("room-1", "op1"),
        "!관리자 세션리셋 target-room t1 u2",
    )
    .await;
    assert_eq!(done, ["세션 리셋 완료: room=target-room thread=t1 user=u2"]);
    let recorded = recorded.lock().expect("recorded");
    assert_eq!(recorded.resets.len(), 1);
    assert_eq!(recorded.appended[0].action, "session_reset");
    assert_eq!(recorded.appended[0].admin_user_id, "op1");
}

#[tokio::test]
async fn backend_failures_are_reported_without_detail() {
    for (text, fault, reply) in [
        (
            "!관리자 세션 roomId=r1 userId=u1",
            SessionFault::Failed,
            "admin session command: 세션 조회 실패: session target unavailable",
        ),
        (
            "!관리자 세션리셋 r1 userId=u1",
            SessionFault::Failed,
            "admin session_reset command: 세션 리셋 실패: session target unavailable",
        ),
        (
            "!관리자 세션리셋 r1 userId=u1",
            SessionFault::Busy,
            "admin session_reset command: 세션 리셋 실패: session target busy",
        ),
    ] {
        let admin = controller(
            chat(&[("admin1", Role::Admin)]),
            Fake {
                session_fault: fault,
                ..Fake::default()
            },
            Catalog::default(),
        );
        let (logs, _guard) = Logs::capture();
        assert_eq!(
            send(&admin, &context("room-1", "admin1"), text).await,
            [reply]
        );
        assert_eq!(logs.count("admin_chat_command_failed"), 1);
        assert_eq!(
            logs.field("admin_chat_command_failed", "user_id"),
            chatbot_platform::digest::log_ref("admin1")
        );
        logs.assert_absent(&["sensitive backend detail"]);
    }
}

#[tokio::test]
async fn reset_reports_failure_when_audit_append_fails() {
    let (logs, _guard) = Logs::capture();
    let admin = controller(
        chat(&[("u1", Role::Admin)]),
        Fake {
            append_fails: true,
            ..Fake::default()
        },
        Catalog::default(),
    );
    let replies = send(&admin, &context("room-1", "u1"), "!관리자 세션리셋 r t u").await;
    assert_eq!(
        replies,
        ["admin session_reset command: 세션 리셋 실패: session reset audit unavailable"]
    );
    assert_eq!(logs.count("admin_chat_command_failed"), 1);
    assert_eq!(
        admin
            .runtime
            .fake
            .recorded()
            .lock()
            .expect("recorded")
            .resets
            .len(),
        0
    );
}
