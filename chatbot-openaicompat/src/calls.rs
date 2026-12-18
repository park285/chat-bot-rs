#[cfg(test)]
mod tests;

use std::mem::DropGuard;
use std::sync::{Mutex, PoisonError};

use chatbot_observability::analytics::{self, Observation};
use hyper::body::Bytes;
use reqwest::Response;
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde::Deserialize;

use super::Client;
use super::breaker::Verdict;
use super::edit::EditStream;
use super::error::{Error, Malformed};
use super::exchange::{ERROR_BODY_LIMIT, Events, Rejection, log_refusal, send, transport};
use super::image::ImageStream;
use super::meter::{Meter, Receipt};
use super::stream::{self, Handler, Order};
use super::text::TextStream;
use chatbot_provider::ai::attempt::{Abandonment, Probe};
use chatbot_provider::ai::exchange::{BodyError, read_limited};
use chatbot_provider::ai::{CompletionResult, Failure, ImageGenerationResult, StatusError};

pub const JSON: &str = "application/json";
const EVENT_STREAM: &str = "text/event-stream";
const EDIT_ERROR_BODY_LIMIT: usize = 4 << 10;
const TOKEN_COUNT_LIMIT: usize = 4 << 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    Responses,
    Image,
    Edit,
    InputTokens,
}

impl Route {
    pub const fn transport(self) -> &'static str {
        match self {
            Self::Responses => "streaming",
            Self::Image => "image generation streaming",
            Self::Edit => "image edit",
            Self::InputTokens => "input token",
        }
    }

    const fn path(self) -> &'static str {
        match self {
            Self::Responses | Self::Image => "responses",
            Self::Edit => "images/edits",
            Self::InputTokens => "responses/input_tokens",
        }
    }

    const fn accept(self) -> Option<&'static str> {
        match self {
            Self::Responses => Some(JSON),
            Self::Image | Self::Edit | Self::InputTokens => None,
        }
    }

    const fn error_limit(self) -> usize {
        match self {
            Self::Edit => EDIT_ERROR_BODY_LIMIT,
            _ => ERROR_BODY_LIMIT,
        }
    }

    fn reject(self, rejection: Rejection) -> Error {
        let status = rejection.status.status;
        match self {
            Self::Edit if rejection.detail.code.as_str().trim() == MODERATION_BLOCKED => {
                log_refusal(
                    "image_edit_moderation_blocked",
                    MODERATION_BLOCKED,
                    Some(&rejection.detail),
                );
                Error::Refused(Some(Box::new(StatusError {
                    failure: Some(Failure::ImageGenerationRefused),
                    ..rejection.status
                })))
            }
            Self::InputTokens if matches!(status, 400 | 404 | 422) => {
                Error::InputTokenCountUnavailable(Box::new(StatusError {
                    failure: Some(Failure::InputTokenCountUnsupported),
                    ..rejection.status
                }))
            }
            _ => Error::Status(Box::new(rejection.status)),
        }
    }
}

const MODERATION_BLOCKED: &str = "moderation_blocked";

pub struct Exchange<'a> {
    pub route: Route,
    pub body: Bytes,
    pub content_type: &'a str,
    pub model: &'a str,
    pub operation: &'a str,
    pub format: &'a str,
    pub required_search: bool,
    pub exempt_bad_request: bool,
}

impl Exchange<'_> {
    const fn cost_unknown(&self) -> bool {
        matches!(self.route, Route::Image | Route::Edit)
    }

    const fn observed(&self, receipt: &Receipt) -> Result<(), Error> {
        if self.required_search && receipt.search_requests < 1 {
            return Err(Error::WebSearchNotObserved);
        }
        Ok(())
    }
}

impl Client {
    async fn open(&self, exchange: &Exchange<'_>, probe: &Probe) -> Result<Response, Error> {
        let route = exchange.route;
        let mut request = self
            .http
            .post(format!("{}/{}", self.base_url, route.path()))
            .header(CONTENT_TYPE, exchange.content_type)
            .body(exchange.body.clone());
        request = request.header(AUTHORIZATION, self.authorization.clone());
        if let Some(accept) = route.accept() {
            request = request.header(ACCEPT, accept);
        }
        send(request, route.transport(), probe, route.error_limit())
            .await?
            .map_err(|rejection| route.reject(rejection))
    }

    async fn metered<T>(
        &self,
        exchange: &Exchange<'_>,
        probe: &Probe,
        run: impl AsyncFnOnce(&mut Receipt) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let mut receipt = Receipt::new(exchange.model);
        receipt.additional_cost_unknown = exchange.cost_unknown();
        let observation = Observation::start(
            analytics::Provider::OpenAi,
            receipt.model.clone(),
            "",
            exchange.operation,
        );
        let mut meter = Meter::start(
            self.recorder.as_deref(),
            observation,
            receipt,
            probe.abandonment(),
        );
        let result = self
            .guarded(
                run(&mut meter.receipt),
                exchange.exempt_bad_request,
                probe.abandonment(),
            )
            .await
            .and_then(|value| exchange.observed(&meter.receipt).map(|()| value));
        meter.finish(result.is_ok());
        result
    }

    async fn guarded<T>(
        &self,
        exchange: impl Future<Output = Result<T, Error>>,
        exempt_bad_request: bool,
        abandonment: Abandonment,
    ) -> Result<T, Error> {
        let permit = match &self.breaker {
            Some(breaker) => Some(breaker.admit(abandonment).map_err(|_| Error::BreakerOpen)?),
            None => None,
        };
        let result = exchange.await;
        if let Some(permit) = permit {
            permit.settle(verdict(&result, exempt_bad_request));
        }
        result
    }

    pub(super) async fn completion(
        &self,
        exchange: &Exchange<'_>,
        probe: &Probe,
        spent: &Mutex<Option<Receipt>>,
    ) -> Result<CompletionResult, Error> {
        *spent.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.metered(exchange, probe, async |receipt: &mut Receipt| {
            let mut receipt = DropGuard::new(receipt, |receipt| {
                *spent.lock().unwrap_or_else(PoisonError::into_inner) = Some(receipt.clone());
            });
            self.stream_completion(exchange, probe, &mut receipt).await
        })
        .await
    }

    async fn stream_completion(
        &self,
        exchange: &Exchange<'_>,
        probe: &Probe,
        receipt: &mut Receipt,
    ) -> Result<CompletionResult, Error> {
        let mut events = Events::new(
            self.open(exchange, probe).await?,
            exchange.route.transport(),
            probe,
        );
        let mut stream = TextStream::new(receipt);
        let mut order = Order::default();
        drive(&mut events, &mut order, &mut stream).await?;
        stream.finish(order.terminal())
    }

    pub(super) async fn image(
        &self,
        exchange: &Exchange<'_>,
        probe: &Probe,
    ) -> Result<ImageGenerationResult, Error> {
        self.metered(exchange, probe, async |receipt: &mut Receipt| {
            let response = self.open(exchange, probe).await?;
            if exchange.route == Route::Edit && !is_event_stream(&response) {
                return Err(Error::Malformed(Malformed::MediaType));
            }
            let mut events = Events::new(response, exchange.route.transport(), probe);
            let mut order = Order::default();
            if exchange.route == Route::Edit {
                let mut stream = EditStream::new(receipt);
                let outcome = drive(&mut events, &mut order, &mut stream).await;
                log_refused("image_edit_refused", stream.refusal.as_deref());
                return stream.finish(outcome, exchange.format);
            }
            let mut stream = ImageStream::new(receipt, exchange.format);
            let outcome = drive(&mut events, &mut order, &mut stream).await;
            log_refused("image_generation_refused", stream.refusal.as_deref());
            stream.finish(outcome)
        })
        .await
    }

    pub(super) async fn input_tokens(
        &self,
        exchange: &Exchange<'_>,
        probe: &Probe,
    ) -> Result<u64, Error> {
        let mut response = self.open(exchange, probe).await?;
        let body = read_limited(&mut response, TOKEN_COUNT_LIMIT, Some(probe))
            .await
            .map_err(|error| match error {
                BodyError::TooLarge => Error::OutputTooLarge,
                BodyError::Transport(error) => transport(exchange.route.transport(), &error),
            })?;
        decode_token_count(&body)
    }
}

fn log_refused(event: &'static str, code: Option<&str>) {
    if let Some(code) = code {
        log_refusal(event, code, None);
    }
}

fn is_event_stream(response: &Response) -> bool {
    response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case(EVENT_STREAM))
}

async fn drive(
    events: &mut Events<'_>,
    order: &mut Order,
    handler: &mut impl Handler,
) -> Result<(), Error> {
    while let Some(event) = events.next().await? {
        order.dispatch(&event, handler)?;
    }
    Ok(())
}

fn verdict<T>(result: &Result<T, Error>, exempt_bad_request: bool) -> Verdict {
    match result {
        Ok(_) => Verdict::Success,
        Err(Error::Output(_) | Error::NoImage | Error::Refused(_) | Error::OutputTooLarge) => {
            Verdict::Excluded
        }
        Err(Error::Status(status)) if exempt_bad_request && status.status == 400 => {
            Verdict::Excluded
        }
        Err(_) => Verdict::Failure,
    }
}

#[derive(Deserialize)]
struct TokenCount {
    #[serde(default, rename = "object")]
    _object: Option<String>,
    #[serde(default)]
    input_tokens: Option<i64>,
}

fn decode_token_count(body: &[u8]) -> Result<u64, Error> {
    stream::parse::<TokenCount>(body)
        .and_then(|count| count.input_tokens)
        .and_then(|tokens| u64::try_from(tokens).ok())
        .ok_or(Error::Malformed(Malformed::TokenCount))
}
