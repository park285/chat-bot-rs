use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use chatbot_observability::emoticon::Observer;
use chatbot_platform::background::Task;
use chatbot_state::storage::statedb::StateDb;

use super::catalog::is_reserved;
use super::ratelimit::{Admission, RateLimiter};
use super::reply::{
    format_rate_limited, format_unknown, format_unknown_with_inline, sanitize_query,
};
use super::store::{SelectedImage, Settings, Store};
use super::{error::Error, limits::PACK_PACKCON};

const NOT_READY: &str = "이모티콘 데이터가 아직 준비되지 않았습니다.";
const LOAD_FAILED: &str = "이모티콘을 불러오지 못했습니다. 잠시 후 다시 시도해주세요.";
const WARMUP_BUDGET: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub pack: &'static str,
    pub query: String,
    pub sub_arg: String,
    pub room: String,
    pub user: String,
    pub at: Instant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextReply {
    pub text: String,
    pub failure_log: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    Image(SelectedImage),
    Text(TextReply),
}

fn text(text: impl Into<String>, failure_log: &'static str) -> Response {
    Response::Text(TextReply {
        text: text.into(),
        failure_log,
    })
}

pub struct Emoticons {
    store: Store,
    limiter: RateLimiter,
}

impl Emoticons {
    pub const fn new(store: Store, limiter: RateLimiter) -> Self {
        Self { store, limiter }
    }

    pub fn open(db: Arc<StateDb>, settings: Settings, observer: Option<Arc<dyn Observer>>) -> Self {
        Self::new(Store::new(db, settings, observer), RateLimiter::default())
    }

    pub const fn store(&self) -> &Store {
        &self.store
    }

    pub async fn respond(&self, request: &Request) -> Response {
        if is_reserved(&request.query) {
            return self.catalog(request).await;
        }
        if !request.sub_arg.is_empty() && is_reserved(&request.sub_arg) {
            return self.category(request).await;
        }
        if request.sub_arg.is_empty() {
            self.image(request, &request.query).await
        } else {
            self.image(request, &format!("{} {}", request.query, request.sub_arg))
                .await
        }
    }

    pub fn release_unsent_image(&self, request: &Request) {
        self.limiter
            .release(&request.room, &request.user, request.at);
    }

    async fn catalog(&self, request: &Request) -> Response {
        match self
            .store
            .rendered_catalog(request.pack, self.limiter.limit())
            .await
        {
            Ok(rendered) => text(rendered.as_ref(), "send_emoticon_catalog_failed"),
            Err(error) => self.failure(request, "", &error).await,
        }
    }

    async fn category(&self, request: &Request) -> Response {
        match self
            .store
            .rendered_category(request.pack, &request.query)
            .await
        {
            Ok(Some(rendered)) => text(rendered.as_ref(), "send_emoticon_category_failed"),
            Ok(None) => self.unknown(request, &request.query).await,
            Err(error) => self.failure(request, &request.query, &error).await,
        }
    }

    async fn image(&self, request: &Request, lookup: &str) -> Response {
        let selection = match self.store.prepare(request.pack, lookup).await {
            Ok(selection) => selection,
            Err(error) => return self.failure(request, lookup, &error).await,
        };
        if let Admission::Limited { retry_after } =
            self.limiter.admit(&request.room, &request.user, request.at)
        {
            let message =
                format_rate_limited(selection.command(), self.limiter.limit(), retry_after);
            return text(message, "send_emoticon_rate_limit_failed");
        }
        let admission =
            std::mem::DropGuard::new(request, |request| self.release_unsent_image(request));
        let selected = match self.store.select(&selection, &request.room).await {
            Err(Error::MissingBlob) => match self.store.prepare(request.pack, lookup).await {
                Ok(fresh) => self.store.select(&fresh, &request.room).await,
                Err(error) => Err(error),
            },
            result => result,
        };
        match selected {
            Ok(image) => {
                std::mem::DropGuard::dismiss(admission);
                Response::Image(image)
            }
            Err(error) => {
                drop(admission);
                self.failure(request, lookup, &error).await
            }
        }
    }

    async fn failure(&self, request: &Request, query: &str, error: &Error) -> Response {
        match error {
            Error::NotFound => self.unknown(request, query).await,
            Error::PackNotFound(_) => {
                tracing::warn!(pack = request.pack, room = %request.room, error = error as &(dyn std::error::Error + 'static), "emoticon_pack_not_found");
                text(NOT_READY, "send_emoticon_not_ready_failed")
            }
            _ => {
                tracing::error!(pack = request.pack, room = %request.room, error = error as &(dyn std::error::Error + 'static), "select_emoticon_failed");
                text(LOAD_FAILED, "send_emoticon_load_error_failed")
            }
        }
    }

    async fn unknown(&self, request: &Request, query: &str) -> Response {
        let reply = match self.store.unknown_context(request.pack).await {
            Some((command, inline)) => {
                format_unknown_with_inline(&command, &inline, &sanitize_query(query))
            }
            None => format_unknown(query),
        };
        text(reply, "send_emoticon_unknown_failed")
    }

    pub fn start_warmup(self: &Arc<Self>) -> Warmup {
        let stop = Arc::new(AtomicBool::new(false));
        let emoticons = Arc::clone(self);
        let flag = Arc::clone(&stop);
        let task = Task::start(async move { emoticons.warm(&flag).await });
        Warmup { stop, task }
    }

    async fn warm(&self, stop: &AtomicBool) {
        let deadline = Instant::now() + WARMUP_BUDGET;
        match self.store.warm(PACK_PACKCON, stop, deadline).await {
            Ok(0) => tracing::info!(pack = PACK_PACKCON, "emoticon_warmup_empty"),
            Ok(warmed) => {
                let stats = self.store.stats();
                tracing::info!(
                    pack = PACK_PACKCON,
                    warmed,
                    cache_entries = stats.entries,
                    cache_bytes = stats.bytes,
                    "emoticon_warmup_completed"
                );
            }
            Err(_) if stop.load(Ordering::Acquire) => {}
            Err(error) => {
                tracing::warn!(
                    pack = PACK_PACKCON,
                    error = &error as &(dyn std::error::Error + 'static),
                    "emoticon_warmup_failed"
                );
            }
        }
    }
}

pub struct Warmup {
    stop: Arc<AtomicBool>,
    task: Task,
}

impl Warmup {
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    pub async fn stop(&self, deadline: tokio::time::Instant) -> bool {
        self.stop.store(true, Ordering::Release);
        let Ok(result) = self.task.join(deadline).await else {
            return false;
        };
        if let Err(error) = result {
            tracing::error!(%error, "emoticon_warmup_task_failed");
        }
        true
    }
}

impl Drop for Warmup {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
