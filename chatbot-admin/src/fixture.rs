use std::future::{Future, ready};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use chatbot_platform::analytics::{Aggregate, ReadError, Snapshot, Window};
use chatbot_state::session::memoryv2::memtypes::{Role as TurnRole, Timestamp};
use chatbot_state::session::{Session, Turn};
use http::Request;
use tokio_util::bytes::Bytes;

use crate::audit::{self, Entry, ListOptions, ListPage, decode_cursor, encode_cursor};
use crate::{
    AnalyticsSource, AuditTrail, Authorizer, DependencySnapshot, HEADER_ADMIN_TOKEN,
    HEADER_ADMIN_USER_ID, Handler, RateLimiter, Role, RuntimeSummary, SessionTargets, Since,
    StatusSource, Target, TargetError,
};

pub const TOKEN: &str = "probe-token-value";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionFault {
    #[default]
    None,
    Busy,
    Failed,
}

#[derive(Debug)]
pub struct BackendDetail;

impl std::fmt::Display for BackendDetail {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("sensitive backend detail")
    }
}

impl std::error::Error for BackendDetail {}

#[derive(Default)]
pub struct Recorded {
    pub resets: Vec<Target>,
    pub loads: Vec<Target>,
    pub appended: Vec<audit::Event>,
    pub analytics_reads: usize,
}

#[derive(Default)]
pub struct Fake {
    pub turns: Vec<Turn>,
    pub entries: Vec<Entry>,
    pub session_fault: SessionFault,
    pub append_fails: bool,
    pub list_fails: bool,
    pub analytics_fails: bool,
    pub snapshot: DependencySnapshot,
    pub recorded: Arc<Mutex<Recorded>>,
}

impl Fake {
    pub fn recorded(&self) -> Arc<Mutex<Recorded>> {
        Arc::clone(&self.recorded)
    }

    fn record(&self) -> std::sync::MutexGuard<'_, Recorded> {
        self.recorded.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn page(&self, options: &ListOptions) -> Result<ListPage, audit::Error> {
        let cursor = options
            .cursor
            .as_deref()
            .map(str::trim)
            .filter(|cursor| !cursor.is_empty());
        let offset = match cursor {
            Some(cursor) => decode_cursor(cursor).map_err(audit::Error::InvalidCursor)?,
            None => options.offset,
        };
        let entries: Vec<Entry> = self
            .entries
            .iter()
            .filter(|entry| {
                options.since.is_none_or(|since| {
                    Since::parse(&entry.created_at).is_some_and(|at| at.system_time() >= since)
                })
            })
            .cloned()
            .collect();
        let total_count = entries.len();
        let start = offset.min(total_count);
        let end = start.saturating_add(options.limit).min(total_count);
        Ok(ListPage {
            items: entries[start..end].to_vec(),
            has_more: end < total_count,
            total_count,
            next_cursor: (end < total_count).then(|| encode_cursor(end)),
        })
    }
}

impl StatusSource for Fake {
    fn dependency_status(&self) -> impl Future<Output = DependencySnapshot> + Send {
        ready(self.snapshot.clone())
    }
}

impl SessionTargets for Fake {
    fn load_session_target(
        &self,
        target: &Target,
    ) -> impl Future<Output = Result<Option<Session>, TargetError>> + Send {
        self.record().loads.push(target.clone());
        ready(if self.session_fault == SessionFault::Failed {
            Err(TargetError::Failed(Box::new(BackendDetail)))
        } else {
            Ok((!self.turns.is_empty()).then(|| Session {
                revision: chatbot_state::session::SessionRevision::default(),
                summary: String::new(),
                turns: self.turns.clone(),
            }))
        })
    }

    fn reset_session_target(
        &self,
        target: &Target,
        event: audit::Event,
    ) -> impl Future<Output = Result<(), TargetError>> + Send {
        ready(match self.session_fault {
            SessionFault::None if self.append_fails => {
                Err(TargetError::Audit(Box::new(audit::Error::ClockOutOfRange)))
            }
            SessionFault::None => {
                let mut recorded = self.record();
                recorded.resets.push(target.clone());
                recorded.appended.push(event);
                Ok(())
            }
            SessionFault::Busy => Err(TargetError::Busy),
            SessionFault::Failed => Err(TargetError::Failed(Box::new(BackendDetail))),
        })
    }
}

impl AuditTrail for Fake {
    fn append_audit(
        &self,
        event: audit::Event,
    ) -> impl Future<Output = Result<(), audit::Error>> + Send {
        ready(if self.append_fails {
            Err(audit::Error::ClockOutOfRange)
        } else {
            self.record().appended.push(event);
            Ok(())
        })
    }

    fn list_audit(
        &self,
        options: ListOptions,
    ) -> impl Future<Output = Result<ListPage, audit::Error>> + Send {
        ready(if self.list_fails {
            Err(audit::Error::Sql(
                "list",
                sqlitedb::rusqlite::Error::InvalidQuery,
            ))
        } else {
            self.page(&options)
        })
    }
}

impl AnalyticsSource for Fake {
    fn read_analytics(
        &self,
        window: Window,
    ) -> impl Future<Output = Result<Snapshot, ReadError>> + Send {
        self.record().analytics_reads += 1;
        ready(if self.analytics_fails {
            Err(ReadError::Expired)
        } else {
            Ok(Self::snapshot_for(window))
        })
    }
}

impl Fake {
    fn snapshot_for(window: Window) -> Snapshot {
        Snapshot {
            status: "ok",
            window,
            from: 0,
            to: 0,
            bucket_seconds: 0,
            generated_at: 0,
            available_since: None,
            coverage: "recorded_calls",
            recording_errors: 0,
            aggregate: Aggregate::default(),
        }
    }
}

pub fn authorizer(limit: u64) -> Arc<Authorizer> {
    let users = [
        ("admin-1", Role::Admin),
        ("viewer-1", Role::Viewer),
        ("operator-1", Role::Operator),
    ]
    .map(|(id, role)| (id.to_owned(), role));
    let limiter = RateLimiter::new(limit, Duration::from_secs(90));
    Arc::new(Authorizer::new(TOKEN, users, limiter))
}

pub fn runtime() -> RuntimeSummary {
    RuntimeSummary {
        metrics_enabled: true,
        guard_enabled: true,
        handler_timeout: "1m30s".to_owned(),
        shutdown_timeout: "10s".to_owned(),
        worker_shutdown_timeout: "25s".to_owned(),
        transport: "h3".to_owned(),
        draw_counters: Some(crate::DrawCountersSummary::default()),
        ..RuntimeSummary::default()
    }
}

pub fn started() -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_hours(492_600)
}

pub fn handler(fake: Fake, limit: u64) -> Handler<Fake> {
    Handler::new(authorizer(limit), runtime(), fake).started_at(started())
}

pub fn turn(role: &str, content: &str, created_at: &str) -> Turn {
    Turn {
        role: if role == "user" {
            TurnRole::User
        } else {
            TurnRole::Assistant
        },
        content: content.to_owned(),
        created_at: Timestamp::parse(created_at).expect("fixture timestamp"),
        persona: None,
    }
}

pub fn entry(action: &str, admin: &str, target: [&str; 3], created_at: &str) -> Entry {
    let [room_id, thread_id, user_id] = target.map(str::to_owned);
    Entry {
        action: action.to_owned(),
        admin_user_id: admin.to_owned(),
        room_id,
        thread_id,
        user_id,
        created_at: created_at.to_owned(),
    }
}

pub fn request(method: &str, target: &str, user: Option<&str>, body: &str) -> Request<Bytes> {
    let mut builder = Request::builder()
        .method(method)
        .uri(format!("http://bot.local{target}"));
    if let Some(user) = user {
        builder = builder
            .header(HEADER_ADMIN_TOKEN, TOKEN)
            .header(HEADER_ADMIN_USER_ID, user);
    }
    builder
        .body(Bytes::from(body.to_owned()))
        .expect("valid request")
}

pub fn body_text(response: &http::Response<Bytes>) -> String {
    String::from_utf8(response.body().to_vec()).expect("utf-8 body")
}
