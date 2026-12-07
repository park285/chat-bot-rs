use std::io;
use std::num::NonZeroUsize;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use http::uri::PathAndQuery;
use http::{Method, Request, Response, StatusCode, Uri};
use http_body_util::BodyExt;
use hyper::body::{Body, Frame, SizeHint};
use iris_client::webhook::{BoxError, Handler};
use iris_h3::{DEFAULT_RELOAD_INTERVAL, Kind, RequestBody, Server, ServerOptions};
use tokio_util::bytes::{Buf, Bytes};

use super::auth::BearerToken;
use super::console::Mounted;
use super::metrics::Exposition;
use super::readiness::{self, Readiness};
use super::routes::{Route, Table, Target, decoded_path};
use super::settings::Settings;
use super::{BindError, address, response};
use crate::admin::MAX_BODY_BYTES;
use crate::inbox::Inbox;
use crate::platform::observability::{Metrics, WebhookObserver};
use crate::storage::statedb::StateDb;
use crate::storage::webhook_inbox::ReplayStore;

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
    let nonce_timeout = settings.inbox.dedup_timeout;
    Handler::builder(inbox, ReplayStore::new(db, nonce_timeout))
        .token(settings.webhook_token.expose().trim())
        .metrics(WebhookObserver(Arc::clone(metrics)))
        .nonce_timeout(nonce_timeout)
        .max_body_bytes(settings.inbox.max_body_bytes)
        .admit_timeout(settings.inbox.admit_timeout)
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

pub(super) struct TimedBody(pub RequestBody);

impl Body for TimedBody {
    type Data = Bytes;
    type Error = io::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, io::Error>>> {
        Pin::new(&mut self.get_mut().0)
            .poll_frame(context)
            .map_err(|error| {
                let kind = if error.kind() == Kind::TimedOut {
                    io::ErrorKind::TimedOut
                } else {
                    io::ErrorKind::Other
                };
                io::Error::new(kind, error)
            })
    }

    fn is_end_stream(&self) -> bool {
        self.0.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.0.size_hint()
    }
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
        let target = self.table.resolve(request.method(), request.uri());
        match (target, self.admin.as_ref()) {
            (Target::Route(Route::Webhook), _) => {
                response::status_only(self.handler.handle(request).await)
            }
            (Target::Route(Route::Health), _) => response::json(StatusCode::OK, HEALTH),
            (Target::Route(Route::Ready), _) => readiness::respond(&self.readiness.public()),
            (Target::Route(Route::ReadyRuntime), _) => {
                readiness::respond(&self.readiness.cached().await)
            }
            (Target::Route(Route::Metrics), _) => {
                self.exposition
                    .metrics(&self.token, request.headers())
                    .await
            }
            (Target::Route(route), Some(admin)) => self.respond_admin(route, admin, request).await,
            (Target::Redirect(location), _) => response::redirect(request.method(), &location),
            (Target::Route(_) | Target::Missing, _) => response::not_found(),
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
    let (mut parts, body) = request.into_parts();
    if let Some(path) = decoded_path(parts.uri.path()) {
        parts.uri = with_path(&parts.uri, &path);
    }
    let body = if parts.method == Method::POST {
        bounded(body).await?
    } else {
        Bytes::new()
    };
    Ok(Request::from_parts(parts, body))
}

fn with_path(uri: &Uri, path: &str) -> Uri {
    let joined = uri
        .query()
        .map_or_else(|| path.to_owned(), |query| format!("{path}?{query}"));
    let Ok(path_and_query) = joined.parse::<PathAndQuery>() else {
        return uri.clone();
    };
    let mut parts = uri.clone().into_parts();
    parts.path_and_query = Some(path_and_query);
    Uri::from_parts(parts).unwrap_or_else(|_| uri.clone())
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
