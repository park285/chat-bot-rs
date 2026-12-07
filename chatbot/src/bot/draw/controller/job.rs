use std::sync::Arc;
use std::time::UNIX_EPOCH;

use tokio::time::{Instant, timeout};

use super::request::{Lineage, Request, answer_text, next_state};
use super::settle::{Cell, Finish, NO_IMAGE, SAFETY_BLOCKED, Stage, Ticket};
use super::{Controller, DEPENDENCY_TIMEOUT, FAILED, Notice, Runtime};
use crate::bot::draw::creator::{CreateError, GeneratedImage, Grounded, provider_deadline};
use crate::bot::draw::state::ImageState;
use crate::bot::irisreply::draw_image_client_request_id;
use crate::bot::quota::{self, DrawOperation};
use crate::bot::types::{
    ChildJob, ExecutionLane, ImageDownloadResult, ImageReplyCommand, MessageContext,
};
use crate::openaicompat::Error;
use crate::platform::observability::{DrawOutcome, Event};

const DELIVERY_REQUEST: &str = "draw-result";

pub(super) struct Admitted {
    pub(super) prompt: String,
    pub(super) request: Request,
    pub(super) operation: DrawOperation,
}

enum Call {
    Generate(Grounded),
    Edit {
        prompt: String,
        base: ImageDownloadResult,
    },
}

struct Attempt<'a> {
    meta: &'a MessageContext,
    operation: &'a DrawOperation,
    cell: &'a Cell,
}

struct Delivery {
    prompt: String,
    lineage: Option<Lineage>,
    image: GeneratedImage,
}

impl<R: Runtime> Controller<R> {
    pub(super) fn job(self: &Arc<Self>, admitted: Admitted, lock: R::Guard) -> ChildJob {
        let ticket = Ticket {
            operation: admitted.operation.clone(),
            cell: Cell::default(),
        };
        let (worker, settler) = (Arc::clone(self), Arc::clone(self));
        let run_cell = ticket.cell.clone();
        ChildJob {
            kind: admitted.request.kind(),
            timeout: self.settings.job_timeout,
            max_queue_age: self.settings.max_queue_age,
            paid_work: None,
            run: Box::new(move |meta| Box::pin(worker.run(meta, admitted, run_cell))),
            settle: Box::new(move |meta, outcome| {
                Box::pin(async move {
                    let settled = settler.settle(&meta, &ticket, outcome).await;
                    drop(lock);
                    settled
                })
            }),
        }
    }

    async fn run(self: Arc<Self>, meta: MessageContext, admitted: Admitted, cell: Cell) {
        let deadline = Instant::now() + self.settings.job_timeout;
        let paid_work = self
            .runtime
            .acquire_paid_work(&meta, ExecutionLane::Draw)
            .await;
        let Some(_paid_work) = paid_work else {
            return;
        };
        cell.set(Stage::Started);
        self.parts.metrics.observe_draw(DrawOutcome::Accepted);
        self.parts.metrics.count(Event::BotAskAccepted);
        let accepted = Notice {
            phase: "draw-accepted",
            ..Notice::new(
                admitted.request.accepted_key(),
                "send_draw_accepted_message_failed",
            )
        };
        self.say(&meta, accepted).await;
        let Admitted {
            prompt,
            request,
            operation,
        } = admitted;
        let attempt = Attempt {
            meta: &meta,
            operation: &operation,
            cell: &cell,
        };
        let finish = self.produce(&attempt, (prompt, request), deadline).await;
        cell.set(Stage::Done(finish));
    }

    async fn produce(
        &self,
        attempt: &Attempt<'_>,
        (prompt, request): (String, Request),
        deadline: Instant,
    ) -> Finish {
        let settings = &self.settings;
        let Some(deadline) = provider_deadline(
            Instant::now(),
            deadline,
            settings.primary_timeout,
            settings.cleanup_reserve,
        ) else {
            return Finish::refunded();
        };
        let (prepared, lineage) = match self.call(request, deadline).await {
            Ok(prepared) => prepared,
            Err(finish) => return finish,
        };
        if let Err(finish) = self.start(attempt, deadline).await {
            return finish;
        }
        match self.generate(prepared, deadline).await {
            Ok(image) => {
                let delivery = Delivery {
                    prompt,
                    lineage,
                    image,
                };
                self.deliver(attempt, delivery).await
            }
            Err(error) => self.generation_finish(attempt.meta, &error),
        }
    }

    async fn call(
        &self,
        request: Request,
        deadline: Instant,
    ) -> Result<(Call, Option<Lineage>), Finish> {
        match request {
            Request::Generate { prompt } => {
                match self.parts.creator.ground(&prompt, deadline).await {
                    Ok(grounded) => Ok((Call::Generate(grounded), None)),
                    Err(error) => {
                        self.parts.metrics.count(Event::BotGenerationFailure);
                        tracing::warn!(
                            error = &error as &(dyn std::error::Error + 'static),
                            "image_grounding_failed"
                        );
                        Err(Finish::refunded())
                    }
                }
            }
            Request::Edit {
                prompt,
                base,
                lineage,
            } => Ok((Call::Edit { prompt, base }, Some(lineage))),
        }
    }

    async fn start(&self, attempt: &Attempt<'_>, deadline: Instant) -> Result<(), Finish> {
        let Attempt {
            operation, cell, ..
        } = attempt;
        if Instant::now() >= deadline {
            return Err(Finish::refunded());
        }
        cell.set(Stage::ProviderRequested);
        match self.parts.quota.start_draw(operation, Some(deadline)).await {
            Ok(()) => Ok(()),
            Err(error @ quota::Error::CommitUnknown(_)) => {
                tracing::error!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "draw_operation_start_unknown"
                );
                Err(Finish::unknown())
            }
            Err(error) => {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "draw_operation_start_failed"
                );
                Err(Finish::refunded())
            }
        }
    }

    async fn generate(&self, call: Call, deadline: Instant) -> Result<GeneratedImage, CreateError> {
        let creator = &self.parts.creator;
        match call {
            Call::Generate(grounded) => creator.generate(&grounded, &self.system, deadline).await,
            Call::Edit { prompt, base } => creator.edit(&prompt, base, deadline).await,
        }
    }

    fn generation_finish(&self, meta: &MessageContext, error: &CreateError) -> Finish {
        self.parts.metrics.count(Event::BotGenerationFailure);
        let room = &meta.room_id;
        match error {
            CreateError::Refused => {
                tracing::warn!(reason = "provider_safety_refusal", %room, "draw_generation_refused");
                Finish::failed(SAFETY_BLOCKED)
            }
            CreateError::NoImage => {
                tracing::warn!(reason = "no_image_part", %room, "draw_generation_no_image");
                Finish::failed(NO_IMAGE)
            }
            CreateError::Provider(source) if never_sent(source) => {
                tracing::error!(error = error as &(dyn std::error::Error + 'static), %room, "draw_generation_failed");
                Finish::refunded()
            }
            CreateError::TooLarge(_) => {
                tracing::error!(error = error as &(dyn std::error::Error + 'static), %room, "draw_generation_failed");
                Finish::failed(FAILED)
            }
            CreateError::Provider(_) => {
                tracing::error!(error = error as &(dyn std::error::Error + 'static), %room, "draw_generation_failed");
                Finish::unknown()
            }
        }
    }

    async fn deliver(&self, attempt: &Attempt<'_>, delivery: Delivery) -> Finish {
        let Attempt {
            meta,
            operation,
            cell,
        } = attempt;
        if let Err(error) = self.parts.quota.check_draw(operation).await {
            tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "draw_operation_claim_lost"
            );
            return Finish::unknown();
        }
        self.runtime.send_mention(meta).await;
        let thread_id = meta
            .outbound_thread()
            .map_or("", |thread| thread.thread_id_str());
        let command = ImageReplyCommand {
            room_id: meta.room_id.clone(),
            image_data: delivery.image.image.data.clone(),
            mime_type: delivery.image.image.mime_type.clone(),
            client_request_id: draw_image_client_request_id(meta, DELIVERY_REQUEST)
                .unwrap_or_default(),
            thread_id: thread_id.to_owned(),
        };
        if let Err(error) = self.runtime.send_image_reply(command).await {
            tracing::error!(error = &error as &(dyn std::error::Error + 'static), room = %meta.room_id, "draw_image_send_failed");
            return Finish::unknown();
        }
        cell.set(Stage::Done(Finish::delivered()));
        self.remember(meta, delivery).await;
        Finish::delivered()
    }

    async fn remember(&self, meta: &MessageContext, delivery: Delivery) {
        let lineage = delivery.lineage.as_ref();
        let answer = answer_text(&delivery.image.text, lineage);
        let (prompt, edit_count) = next_state(&delivery.prompt, lineage);
        let state = ImageState {
            prompt,
            image: delivery.image.image,
            edit_count,
            stored_at: UNIX_EPOCH,
        };
        match timeout(DEPENDENCY_TIMEOUT, self.parts.states.store(state, meta)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "draw_state_store_failed"
            ),
            Err(_) => tracing::warn!("draw_state_store_timed_out"),
        }
        if !self
            .runtime
            .finalize_answer(meta, &delivery.prompt, &answer)
            .await
        {
            tracing::warn!(room = %meta.room_id, "draw_session_finalize_failed");
        }
    }
}

const fn never_sent(error: &Error) -> bool {
    matches!(
        error,
        Error::BreakerOpen
            | Error::InvalidRequest(_)
            | Error::Unsupported(_)
            | Error::Instructions(_)
    )
}
