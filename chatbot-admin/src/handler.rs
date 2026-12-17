mod bodies;

use std::sync::Arc;
use std::time::SystemTime;

use chatbot_platform::analytics::Window;
use chatbot_platform::observability::Metrics;
use http::{Method, Request, Response, StatusCode};
use tokio_util::bytes::Bytes;

use super::access::{Authorizer, Denial, Principal, Role};
use super::audit::{self, ListOptions, decode_cursor};
use super::backend::{Backend, Target, TargetError};
use super::paging::{Paging, PagingError, system_seconds, utc_seconds};
use super::query::{Query, QueryError};
use super::request::{BodyError, decode_reset};
use super::response::{error, json, no_store, status_only};
use super::runtime::{RuntimeSummary, StatusResponse};
use bodies::{AuditBody, ResetDone, SessionsBody};

const MAX_ID_CHARS: usize = 256;
const AUDIT_DEFAULT_LIMIT: usize = 50;
const SESSION_DEFAULT_LIMIT: usize = 10;
const SESSION_MAX_LIMIT: usize = 50;
const INVALID_TARGET: &str = "roomId and userId are required (max 256 characters)";

pub struct Handler<B> {
    authorizer: Arc<Authorizer>,
    started_at: SystemTime,
    runtime: RuntimeSummary,
    metrics: Option<Arc<Metrics>>,
    backend: B,
}

impl<B: Backend> Handler<B> {
    pub fn new(authorizer: Arc<Authorizer>, runtime: RuntimeSummary, backend: B) -> Self {
        Self {
            authorizer,
            started_at: SystemTime::now(),
            runtime,
            metrics: None,
            backend,
        }
    }

    #[must_use]
    pub const fn started_at(mut self, started_at: SystemTime) -> Self {
        self.started_at = started_at;
        self
    }

    #[must_use]
    pub fn with_metrics(mut self, metrics: Arc<Metrics>) -> Self {
        self.metrics = Some(metrics);
        self
    }

    pub async fn handle(&self, request: Request<Bytes>) -> Response<Bytes> {
        let path = request.uri().path();
        if path == "/admin/analytics" {
            return self.analytics(&request).await;
        }
        let Some(required) = required_role(path) else {
            return status_only(StatusCode::NOT_FOUND);
        };
        let principal = match self.authorize(&request, required) {
            Ok(principal) => principal,
            Err(denied) => return denied,
        };
        match path {
            "/admin/status" => self.status(&request, &principal).await,
            "/admin/audit" => self.audit(&request, &principal).await,
            "/admin/sessions" => self.sessions(&request).await,
            "/admin/sessions/reset" => self.reset(&request, &principal).await,
            _ => status_only(StatusCode::NOT_FOUND),
        }
    }

    fn authorize(
        &self,
        request: &Request<Bytes>,
        required: Role,
    ) -> Result<Principal, Response<Bytes>> {
        self.authorizer
            .authorize(request.headers(), required)
            .map_err(|denial: Denial| {
                tracing::warn!(
                    path = request.uri().path(),
                    method = request.method().as_str(),
                    http_status = denial.status().as_u16(),
                    "admin_request_denied"
                );
                self.authorizer.denied(denial)
            })
    }

    async fn analytics(&self, request: &Request<Bytes>) -> Response<Bytes> {
        if let Err(denied) = self.authorize(request, Role::Viewer) {
            return denied;
        }
        if request.method() != Method::GET {
            return no_store(status_only(StatusCode::METHOD_NOT_ALLOWED));
        }
        let window = Query::strict(request.uri().query())
            .ok()
            .and_then(|query| query.only("window").map(str::parse::<Window>));
        let Some(Ok(window)) = window else {
            return no_store(error(StatusCode::BAD_REQUEST, "invalid analytics window"));
        };
        no_store(match self.backend.read_analytics(window).await {
            Ok(snapshot) => json(StatusCode::OK, &snapshot),
            Err(failure) => {
                tracing::warn!(
                    error = &failure as &(dyn std::error::Error + 'static),
                    "admin_analytics_read_failed"
                );
                error(StatusCode::SERVICE_UNAVAILABLE, "analytics unavailable")
            }
        })
    }

    async fn status(&self, request: &Request<Bytes>, principal: &Principal) -> Response<Bytes> {
        if request.method() != Method::GET {
            return status_only(StatusCode::METHOD_NOT_ALLOWED);
        }
        let snapshot = self.backend.dependency_status().await;
        let counters = self.metrics.as_deref().map(Metrics::draw_counters);
        let runtime = self
            .runtime
            .clone()
            .with_draw_counters(counters.unwrap_or_default());
        let uptime = SystemTime::now()
            .duration_since(self.started_at)
            .unwrap_or_default();
        let body = StatusResponse {
            started_at: utc_seconds(system_seconds(self.started_at)),
            uptime_seconds: uptime.as_secs(),
            admin_user_id: principal.user_id.clone(),
            admin_role: principal.role.as_str(),
            ..StatusResponse::new(&snapshot, runtime)
        };
        json(StatusCode::OK, &body)
    }

    async fn audit(&self, request: &Request<Bytes>, principal: &Principal) -> Response<Bytes> {
        if request.method() != Method::GET {
            return status_only(StatusCode::METHOD_NOT_ALLOWED);
        }
        let query = match Query::parse(request.uri().query()) {
            Ok(query) => query,
            Err(rejected) => return query_rejected(rejected),
        };
        let paging = match Paging::parse(
            |key| query.get(key),
            AUDIT_DEFAULT_LIMIT,
            audit::LIST_MAX_LIMIT,
        ) {
            Ok(paging) => paging,
            Err(invalid) => return paging_rejected(invalid),
        };
        let cursor = query
            .get("cursor")
            .map(str::trim)
            .filter(|cursor| !cursor.is_empty());
        let offset = match cursor.map(decode_cursor) {
            None => paging.offset,
            Some(Ok(offset)) => offset,
            Some(Err(_)) => {
                return error(
                    StatusCode::BAD_REQUEST,
                    "resolve effective offset: cursor is invalid",
                );
            }
        };
        let options = ListOptions {
            limit: paging.limit,
            offset: paging.offset,
            since: paging.since.map(super::paging::Since::system_time),
            cursor: cursor.map(str::to_owned),
        };
        match self.backend.list_audit(options).await {
            Ok(page) => json(
                StatusCode::OK,
                &AuditBody::new(principal, &paging, offset, page),
            ),
            Err(audit::Error::InvalidCursor(_)) => {
                error(StatusCode::BAD_REQUEST, "cursor is invalid")
            }
            Err(failure) => Self::audit_failed(&failure),
        }
    }

    fn audit_failed(failure: &audit::Error) -> Response<Bytes> {
        tracing::warn!(
            error = failure as &(dyn std::error::Error + 'static),
            "admin_audit_list_failed"
        );
        error(StatusCode::INTERNAL_SERVER_ERROR, "admin audit list failed")
    }

    async fn sessions(&self, request: &Request<Bytes>) -> Response<Bytes> {
        if request.method() != Method::GET {
            return status_only(StatusCode::METHOD_NOT_ALLOWED);
        }
        let query = match Query::parse(request.uri().query()) {
            Ok(query) => query,
            Err(rejected) => return query_rejected(rejected),
        };
        let field = |key| query.get(key).unwrap_or_default();
        let Some(target) = valid_target(field("roomId"), field("threadId"), field("userId")) else {
            return error(StatusCode::BAD_REQUEST, INVALID_TARGET);
        };
        let paging = match Paging::parse(
            |key| query.get(key),
            SESSION_DEFAULT_LIMIT,
            SESSION_MAX_LIMIT,
        ) {
            Ok(paging) => paging,
            Err(invalid) => return paging_rejected(invalid),
        };
        match self.backend.load_session_target(&target).await {
            Ok(session) => json(
                StatusCode::OK,
                &SessionsBody::new(&target, &paging, &session.unwrap_or_default()),
            ),
            Err(failure) => {
                tracing::warn!(
                    error = &failure as &(dyn std::error::Error + 'static),
                    "admin_session_lookup_failed"
                );
                error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "admin session lookup failed",
                )
            }
        }
    }

    async fn reset(&self, request: &Request<Bytes>, principal: &Principal) -> Response<Bytes> {
        if request.method() != Method::POST {
            return status_only(StatusCode::METHOD_NOT_ALLOWED);
        }
        let body = match decode_reset(request.headers(), request.body()) {
            Ok(body) => body,
            Err(rejected) => return body_rejected(rejected),
        };
        let field = |value: &Option<String>| value.clone().unwrap_or_default();
        let Some(target) =
            valid_target(&field(&body.room), &field(&body.thread), &field(&body.user))
        else {
            return error(StatusCode::BAD_REQUEST, INVALID_TARGET);
        };
        let event = audit::Event {
            action: "session_reset".to_owned(),
            admin_user_id: principal.user_id.clone(),
            room_id: target.room_id.as_str().to_owned(),
            thread_id: target.thread_id_str().to_owned(),
            user_id: target.user_id.as_str().to_owned(),
        };
        match self.backend.reset_session_target(&target, event).await {
            Ok(()) => {}
            Err(TargetError::Busy) => return error(StatusCode::CONFLICT, "session target busy"),
            Err(TargetError::Audit(failure)) => {
                tracing::warn!(
                    action = "session_reset",
                    error = &*failure as &(dyn std::error::Error + 'static),
                    "admin_audit_append_failed"
                );
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "admin session audit failed",
                );
            }
            Err(failure) => {
                tracing::warn!(
                    error = &failure as &(dyn std::error::Error + 'static),
                    "admin_session_reset_failed"
                );
                return error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "admin session reset failed",
                );
            }
        }
        json(StatusCode::OK, &ResetDone::new(&target))
    }
}

fn required_role(path: &str) -> Option<Role> {
    match path {
        "/admin/sessions/reset" => Some(Role::Operator),
        _ if path.starts_with("/admin/") => Some(Role::Viewer),
        _ => None,
    }
}

fn valid_target(room_id: &str, thread_id: &str, user_id: &str) -> Option<Target> {
    let within = |value: &str| value.chars().nth(MAX_ID_CHARS).is_none();
    let target = Target::parse(room_id, thread_id, user_id)?;
    let valid = within(target.room_id.as_str())
        && within(target.thread_id_str())
        && within(target.user_id.as_str());
    valid.then_some(target)
}

fn query_rejected(rejected: QueryError) -> Response<Bytes> {
    match rejected {
        QueryError::TooLong => error(StatusCode::BAD_REQUEST, "query too long"),
        QueryError::Malformed => error(StatusCode::BAD_REQUEST, "invalid query"),
    }
}

fn paging_rejected(invalid: PagingError) -> Response<Bytes> {
    let message = format!("{}: {}", invalid.query_context(), invalid.reason());
    error(StatusCode::BAD_REQUEST, &message)
}

fn body_rejected(rejected: BodyError) -> Response<Bytes> {
    match rejected {
        BodyError::TooLarge => error(StatusCode::PAYLOAD_TOO_LARGE, "request body too large"),
        BodyError::UnsupportedMediaType => error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "content type must be application/json",
        ),
        BodyError::Invalid => error(StatusCode::BAD_REQUEST, "invalid admin reset request"),
    }
}
