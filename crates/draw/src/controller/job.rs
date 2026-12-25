use std::sync::Arc;
use std::time::UNIX_EPOCH;

use chatbot_observability::{DrawOutcome, Event};
use chatbot_quota::DrawOperation;
use tokio::time::{Instant, timeout};

use super::request::{Lineage, Request, answer_text, next_state};
use super::settle::{Cell, Finish, NO_IMAGE, SAFETY_BLOCKED, Stage, Ticket};
use super::{Controller, DEPENDENCY_TIMEOUT, FAILED, Notice, Runtime};
use crate::creator::{CreateError, GeneratedImage, Grounded, provider_deadline};
use crate::state::ImageState;
use chatbot_features::irisreply::draw_image_client_request_id;
use chatbot_features::types::{
    ChildJob, ExecutionLane, Handoff, HandoffGuard, ImageDownloadResult, ImageReplyCommand,
    MessageContext,
};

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

struct DrawHandoff<'a> {
    quota: &'a chatbot_quota::Enforcer,
    operation: &'a DrawOperation,
}

impl HandoffGuard for DrawHandoff<'_> {
    fn permits(&self) -> std::pin::Pin<Box<dyn Future<Output = bool> + Send + '_>> {
        Box::pin(async {
            if let Err(error) = self.quota.check_draw(self.operation).await {
                tracing::warn!(
                    error = &error as &(dyn std::error::Error + 'static),
                    "draw_operation_claim_lost"
                );
                return false;
            }
            true
        })
    }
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
        let finish = self.produce(&attempt, prompt, request, deadline).await;
        cell.set(Stage::Done(finish));
    }

    async fn produce(
        &self,
        attempt: &Attempt<'_>,
        prompt: String,
        request: Request,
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
        let (prepared, lineage) = match self.call(attempt.operation, request, deadline).await {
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
        operation: &DrawOperation,
        request: Request,
        deadline: Instant,
    ) -> Result<(Call, Option<Lineage>), Finish> {
        match request {
            Request::Generate { prompt } => {
                let grounded = self.ground(operation, &prompt, deadline).await?;
                Ok((Call::Generate(grounded), None))
            }
            Request::Edit {
                prompt,
                base,
                lineage,
            } => Ok((Call::Edit { prompt, base }, Some(lineage))),
        }
    }

    async fn ground(
        &self,
        operation: &DrawOperation,
        prompt: &str,
        deadline: Instant,
    ) -> Result<Grounded, Finish> {
        let creator = &self.parts.creator;
        if creator.requires_grounding()
            && let Err(error) = self.parts.quota.begin_grounding(operation, deadline).await
        {
            tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "draw_grounding_not_started"
            );
            return Err(Finish::refunded());
        }
        creator.ground(prompt, deadline).await.map_err(|error| {
            self.parts.metrics.count(Event::BotGenerationFailure);
            tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "image_grounding_failed"
            );
            Finish::refunded()
        })
    }

    async fn start(&self, attempt: &Attempt<'_>, deadline: Instant) -> Result<(), Finish> {
        let Attempt {
            operation, cell, ..
        } = attempt;
        if Instant::now() >= deadline {
            return Err(Finish::refunded());
        }
        match self.parts.quota.start_draw(operation, Some(deadline)).await {
            Ok(()) => {
                cell.set(Stage::ProviderRequested);
                Ok(())
            }
            Err(error @ chatbot_quota::Error::CommitUnknown(_)) => {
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
            CreateError::Provider(source) if source.never_sent() => {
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
        let guard = DrawHandoff {
            quota: &self.parts.quota,
            operation,
        };
        if !guard.permits().await {
            return Finish::unknown();
        }
        self.mention(meta, &guard).await;
        let handoff = Handoff {
            command: image_command(meta, &delivery),
            guard: Some(&guard),
        };
        match self.runtime.send_guarded_image(handoff).await {
            Some(Ok(())) => {}
            Some(Err(error)) => {
                tracing::error!(error = &error as &(dyn std::error::Error + 'static), room = %meta.room_id, "draw_image_send_failed");
                return Finish::unknown();
            }
            None => return Finish::unknown(),
        }
        cell.set(Stage::Done(Finish::delivered()));
        self.remember(meta, operation, delivery).await;
        Finish::delivered()
    }

    async fn mention(&self, meta: &MessageContext, guard: &DrawHandoff<'_>) {
        let send = self.runtime.send_guarded_mention(meta, guard);
        if timeout(DEPENDENCY_TIMEOUT, send).await.is_err() {
            tracing::warn!(room = %meta.room_id, "draw_mention_send_timed_out");
        }
    }

    async fn remember(&self, meta: &MessageContext, operation: &DrawOperation, delivery: Delivery) {
        let lineage = delivery.lineage.as_ref();
        let answer = answer_text(&delivery.image.text, lineage);
        let (prompt, edit_count) = next_state(&delivery.prompt, lineage);
        let state = ImageState {
            prompt,
            image: delivery.image.image,
            edit_count,
            stored_at: UNIX_EPOCH,
        };
        let write = self.parts.states.store_handoff(state, meta, operation);
        match timeout(DEPENDENCY_TIMEOUT, write).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!(
                error = &error as &(dyn std::error::Error + 'static),
                "draw_state_store_failed"
            ),
            Err(_) => tracing::warn!("draw_state_store_timed_out"),
        }
        let turn = super::DrawTurn {
            context: meta.clone(),
            operation: operation.clone(),
            prompt: delivery.prompt,
            answer,
        };
        if !self.runtime.finalize_draw(turn).await {
            tracing::warn!(room = %meta.room_id, "draw_session_finalize_failed");
        }
    }
}

fn image_command(meta: &MessageContext, delivery: &Delivery) -> ImageReplyCommand {
    let thread_id = meta
        .outbound_thread()
        .map_or("", |thread| thread.thread_id_str());
    ImageReplyCommand {
        room_id: meta.room_id.clone(),
        image_data: delivery.image.image.data.clone(),
        mime_type: delivery.image.image.mime_type.clone(),
        client_request_id: draw_image_client_request_id(meta, DELIVERY_REQUEST).unwrap_or_default(),
        thread_id: thread_id.to_owned(),
    }
}
