use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;

use chatbot_admin::MAX_BODY_BYTES;
use chatbot_inbox::Inbox;
use chatbot_observability::{Metrics, WebhookObserver};
use chatbot_state::storage::statedb::StateDb;
use chatbot_state::storage::webhook_inbox::ReplayStore;
use http::{Method, Request, Response, StatusCode};
use http_body_util::BodyExt;
use hyper::body::Body;
use iris_client::webhook::{BoxError, Handler};
use iris_h3::{DEFAULT_RELOAD_INTERVAL, Server, ServerOptions};
use tokio_util::bytes::{Buf, Bytes};

use super::auth::BearerToken;
use super::console::Mounted;
use super::metrics::Exposition;
use super::readiness::{self, Readiness};
use super::routes::{Route, Table};
use super::settings::Settings;
use super::{BindError, address, response};

pub(super) type WebhookHandler = Handler<Inbox, ReplayStore>;

const HEALTH: &str = r#"{"status":"ok"}"#;
const H3_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
const H3_MAX_CONNECTIONS: NonZeroUsize = NonZeroUsize::new(128).expect("non-zero");

pub(super) fn webhook_handler(
    inbox: Inbox,
    db: Arc<StateDb>,
    settings: &Settings,
    metrics: &Arc<Metrics>,
) -> Result<WebhookHandler, iris_client::Error> {
    Handler::builder(inbox, ReplayStore::new(db, settings.inbox.dedup_timeout))
        .token(settings.webhook_token.expose().trim())
        .metrics(WebhookObserver(Arc::clone(metrics)))
        .without_nonce_timeout()
        .max_body_bytes(settings.inbox.max_body_bytes)
        .without_admit_timeout()
        .build()
}

pub(super) fn bind(settings: &Settings) -> Result<Server, BindError> {
    let address = address::resolve(&settings.h3.addr).map_err(BindError::H3Address)?;
    let read = settings.http.read;
    Server::bind(&ServerOptions {
        address,
        cert_file: settings.h3.cert_file.clone(),
        key_file: settings.h3.key_file.clone(),
        reload_interval: DEFAULT_RELOAD_INTERVAL,
        body_read_timeout: (!read.is_zero()).then_some(read),
        header_read_timeout: H3_HEADER_READ_TIMEOUT,
        max_connections: Some(H3_MAX_CONNECTIONS),
    })
    .map_err(BindError::H3Server)
}

pub(super) struct Ingress {
    pub table: Table,
    pub handler: Arc<WebhookHandler>,
    pub readiness: Arc<Readiness>,
    pub exposition: Arc<Exposition>,
    pub token: BearerToken,
    pub admin: Option<Mounted>,
}

impl Ingress {
    pub(super) async fn respond<B>(&self, request: Request<B>) -> Response<Bytes>
    where
        B: Body,
        B::Error: Into<BoxError>,
    {
        let route = self.table.resolve(request.uri().path());
        match (route, self.admin.as_ref()) {
            (Some(Route::Webhook), _) => response::status_only(self.handler.handle(request).await),
            (Some(Route::Health), _) => response::json(StatusCode::OK, HEALTH),
            (Some(Route::Ready), _) => readiness::respond(&self.readiness.public()),
            (Some(Route::ReadyRuntime), _) => readiness::respond(&self.readiness.cached().await),
            (Some(Route::Metrics), _) => {
                self.exposition
                    .metrics(&self.token, request.headers())
                    .await
            }
            (Some(route), Some(admin)) => self.respond_admin(route, admin, request).await,
            _ => response::not_found(),
        }
    }

    async fn respond_admin<B>(
        &self,
        route: Route,
        admin: &Mounted,
        request: Request<B>,
    ) -> Response<Bytes>
    where
        B: Body,
        B::Error: Into<BoxError>,
    {
        match route {
            Route::ReadyRuntimeAdmin => admin.ready_runtime(request.headers()).await,
            Route::AdminMetrics => match admin.admit(request.headers()) {
                Ok(()) => self.exposition.scrape().await,
                Err(denied) => denied,
            },
            Route::Admin => route_admin(admin, request).await,
            _ => response::not_found(),
        }
    }
}

async fn route_admin<B>(admin: &Mounted, request: Request<B>) -> Response<Bytes>
where
    B: Body,
    B::Error: Into<BoxError>,
{
    match admitted(request).await {
        Ok(request) => admin.route(request).await,
        Err(rejected) => rejected,
    }
}

async fn admitted<B>(request: Request<B>) -> Result<Request<Bytes>, Response<Bytes>>
where
    B: Body,
    B::Error: Into<BoxError>,
{
    let (parts, body) = request.into_parts();
    let body = if parts.method == Method::POST {
        bounded(body).await?
    } else {
        Bytes::new()
    };
    Ok(Request::from_parts(parts, body))
}

async fn bounded<B>(body: B) -> Result<Bytes, Response<Bytes>>
where
    B: Body,
    B::Error: Into<BoxError>,
{
    let limit = MAX_BODY_BYTES + 1;
    let mut collected = Vec::new();
    let mut body = std::pin::pin!(body);
    while collected.len() < limit {
        let Some(frame) = body.frame().await else {
            break;
        };
        let frame =
            frame.map_err(|_| response::plain_error(StatusCode::BAD_REQUEST, "400 Bad Request"))?;
        if let Ok(mut data) = frame.into_data() {
            while data.has_remaining() && collected.len() < limit {
                let chunk = data.chunk();
                let taken = chunk.len().min(limit - collected.len());
                collected.extend_from_slice(&chunk[..taken]);
                data.advance(taken);
            }
        }
    }
    Ok(Bytes::from(collected))
}
