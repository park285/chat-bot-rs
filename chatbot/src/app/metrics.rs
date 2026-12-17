use std::sync::Arc;
use std::time::{Instant, SystemTime};

use chatbot_platform::observability::{Metrics, Moment, Scrape};
use chatbot_state::inbox::Diagnostics;
use http::{HeaderMap, Response, StatusCode};
use iris_client::webhook::SignatureVersionDiagnostics;
use tokio_util::bytes::Bytes;
use workercontract::Registry;

use super::auth::BearerToken;
use super::response;

pub(super) type SignatureSource = Box<dyn Fn() -> SignatureVersionDiagnostics + Send + Sync>;
pub(super) type InboxSource = Box<dyn Fn() -> Diagnostics + Send + Sync>;

const UNAVAILABLE: &str = r#"{"errorCode":"worker_registry_unavailable"}"#;

pub(super) struct Exposition {
    pub webhook: Arc<Metrics>,
    pub signatures: SignatureSource,
    pub inbox: Option<InboxSource>,
    pub registry: Option<Arc<Registry>>,
}

impl Exposition {
    pub(super) async fn render(&self, now: SystemTime) -> Vec<u8> {
        let inbox = self.inbox.as_ref().map(|source| source());
        let signatures = (self.signatures)();
        self.webhook
            .render_async(&Scrape {
                signatures,
                inbox: inbox.as_ref(),
                workers: self.registry.as_deref(),
                at: Moment {
                    wall: now,
                    monotonic: Instant::now(),
                },
            })
            .await
    }

    pub(super) async fn metrics(
        &self,
        token: &BearerToken,
        headers: &HeaderMap,
    ) -> Response<Bytes> {
        if !token.admits(headers) {
            return response::unauthorized();
        }
        self.scrape().await
    }

    pub(super) async fn scrape(&self) -> Response<Bytes> {
        let body = Bytes::from(self.render(SystemTime::now()).await);
        response::typed(StatusCode::OK, response::PROMETHEUS, body)
    }

    pub(super) fn workers(&self, token: &BearerToken, headers: &HeaderMap) -> Response<Bytes> {
        if !token.admits(headers) {
            return response::unauthorized();
        }
        self.registry
            .as_ref()
            .and_then(|registry| registry.response(workercontract::SampleTime::now()).ok())
            .unwrap_or_else(|| response::json(StatusCode::SERVICE_UNAVAILABLE, UNAVAILABLE))
    }
}
