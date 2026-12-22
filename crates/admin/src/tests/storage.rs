use std::sync::Arc;
use std::time::Duration;

use chatbot_observability::analytics::{ReadError, Snapshot, Window};
use chatbot_session::Session;
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::testsupport::TempState;
use http::StatusCode;
use sqlitedb::WriteOptions;

use super::super::audit::{self, AuditLog, ListOptions, ListPage};
use super::super::{
    AnalyticsSource, AuditTrail, DependencySnapshot, SessionTargets, StatusSource, Target,
    TargetError,
};
use crate::fixture::{Fake, body_text, request};

struct Stored {
    fake: Fake,
    db: Arc<StateDb>,
    audit: AuditLog,
}

impl StatusSource for Stored {
    async fn dependency_status(&self) -> DependencySnapshot {
        self.fake.dependency_status().await
    }
}

impl SessionTargets for Stored {
    async fn load_session_target(&self, target: &Target) -> Result<Option<Session>, TargetError> {
        self.fake.load_session_target(target).await
    }

    async fn reset_session_target(
        &self,
        target: &Target,
        event: audit::Event,
    ) -> Result<(), TargetError> {
        let (audit, appended) = (self.audit.clone(), event.clone());
        self.db
            .write(WriteOptions::default(), move |tx| {
                audit.append_in_transaction(tx, appended)
            })
            .await
            .expect("append audit entry");
        self.fake.reset_session_target(target, event).await
    }
}

impl AuditTrail for Stored {
    async fn list_audit(&self, options: ListOptions) -> Result<ListPage, audit::Error> {
        self.audit.list_audit(options).await
    }
}

impl AnalyticsSource for Stored {
    async fn read_analytics(&self, window: Window) -> Result<Snapshot, ReadError> {
        self.fake.read_analytics(window).await
    }
}

fn admin(state: &TempState) -> super::super::Handler<Stored> {
    let audit = AuditLog::new(Arc::clone(&state.db), 50, Duration::from_hours(24));
    let stored = Stored {
        fake: Fake::default(),
        db: Arc::clone(&state.db),
        audit,
    };
    super::super::Handler::new(
        crate::fixture::authorizer(100),
        crate::fixture::runtime(),
        stored,
    )
}

#[tokio::test]
async fn reset_writes_an_audit_row_that_the_audit_route_lists() {
    let state = TempState::open().await;
    let admin = admin(&state);
    let body = r#"{"roomId":" room-1 ","threadId":"","userId":"user-1"}"#;
    let reset = admin
        .handle(request(
            "POST",
            "/admin/sessions/reset",
            Some("operator-1"),
            body,
        ))
        .await;
    assert_eq!(reset.status(), StatusCode::OK);
    let listed = admin
        .handle(request("GET", "/admin/audit", Some("viewer-1"), ""))
        .await;
    let page: serde_json::Value = serde_json::from_slice(listed.body()).expect("json");
    assert_eq!(page["totalCount"], 1);
    assert_eq!(page["items"][0]["action"], "session_reset");
    assert_eq!(page["items"][0]["adminUserId"], "operator-1");
    assert_eq!(
        page["items"][0]["target"],
        serde_json::json!({"roomId": "room-1", "userId": "user-1"})
    );
    assert_eq!(page["adminRole"], "viewer");
}

#[tokio::test]
async fn blank_cursor_falls_back_to_offset() {
    let state = TempState::open().await;
    let response = admin(&state)
        .handle(request(
            "GET",
            "/admin/audit?cursor=%20",
            Some("viewer-1"),
            "",
        ))
        .await;
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "{}",
        body_text(&response)
    );
}

#[tokio::test]
async fn garbage_cursor_is_rejected_before_the_store() {
    let state = TempState::open().await;
    let response = admin(&state)
        .handle(request(
            "GET",
            "/admin/audit?cursor=-1",
            Some("viewer-1"),
            "",
        ))
        .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_text(&response),
        r#"{"status":"error","error":"resolve effective offset: cursor is invalid"}"#
    );
}
