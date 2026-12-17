use std::sync::Arc;

use chatbot_features::draw;
use chatbot_features::media::ChunkFetcher;
use chatbot_features::types::{ChildJob, ExecutionLane, LockScope, MessageContext};
use chatbot_platform::digest::log_ref;
use chatbot_platform::observability::Event;
use chatbot_platform::promptguard::{Enforcement, Source};
use tokio::time::Instant;

use super::route::{self, Action, Incoming, Intent, Missing, Origin, Sources};
use super::{Commands, Controller, JOB_KIND, QUEUE_FULL_KEY, QUEUE_FULL_LOG, Runtime};
use crate::answer::Ask;

struct Question {
    prompt: String,
    sources: Sources,
}

impl<R: Runtime, F: ChunkFetcher + Send + Sync + 'static> Controller<R, F> {
    pub async fn handle(self: &Arc<Self>, incoming: Incoming<'_>, origin: Origin<'_>) -> bool {
        let Some(intent) = Intent::of(incoming.command) else {
            return false;
        };
        let action = match origin {
            Origin::Attached(sources) => route::attached(intent, sources),
            Origin::Referenced { sources, thread } => route::referenced(intent, sources, thread),
            Origin::Unavailable {
                message_type,
                attachment_present,
            } => route::unavailable(
                intent,
                Missing {
                    message_type,
                    attachment_present,
                },
            ),
            Origin::Observed => self.observed(incoming.context, intent).await,
        };
        self.perform(incoming, intent, action).await
    }

    async fn perform(
        self: &Arc<Self>,
        incoming: Incoming<'_>,
        intent: Intent<'_>,
        action: Action<'_>,
    ) -> bool {
        let context = incoming.context;
        match action {
            Action::Decline => return false,
            Action::Notify(notice) => self.say_to_user(context, notice).await,
            Action::Unavailable(notice, missing) => {
                report_unavailable(context, missing);
                self.say_to_user(context, notice).await;
            }
            Action::Ask(sources) => self.ask(incoming, intent.prompt(), sources).await,
            Action::Draw(base) => {
                let command = draw::Command {
                    prompt: intent.prompt().to_owned(),
                    base,
                };
                self.commands
                    .draw(incoming.processing, context, command)
                    .await;
            }
        }
        true
    }

    async fn ask(self: &Arc<Self>, incoming: Incoming<'_>, prompt: &str, sources: Sources) {
        if incoming.context.user_id.trim().is_empty() {
            self.parts.metrics.count(Event::BotIgnored);
            return;
        }
        let Some(locks) = self.locks(incoming.context).await else {
            return;
        };
        let Some(context) = self.runtime.resolve_session(incoming.context).await else {
            return;
        };
        let question = Question {
            prompt: prompt.to_owned(),
            sources,
        };
        if self
            .runtime
            .enqueue(incoming.processing, &context, self.job(question, locks))
            .await
        {
            self.parts.metrics.count(Event::BotAskAccepted);
        } else {
            self.runtime
                .notify_queue_full(&context, QUEUE_FULL_KEY, QUEUE_FULL_LOG)
                .await;
        }
    }

    async fn locks(&self, context: &MessageContext) -> Option<(R::Guard, R::Guard)> {
        let ttl = self.settings.lock_timeout;
        let ask = self
            .runtime
            .acquire_lock(context, LockScope::Ask, ttl)
            .await?;
        let image = self
            .runtime
            .acquire_lock(context, LockScope::Image, ttl)
            .await?;
        Some((image, ask))
    }

    fn job(self: &Arc<Self>, question: Question, locks: (R::Guard, R::Guard)) -> ChildJob {
        let (worker, settler) = (Arc::clone(self), Arc::clone(self));
        ChildJob {
            kind: JOB_KIND,
            timeout: self.settings.job_timeout,
            max_queue_age: self.settings.max_queue_age,
            paid_work: None,
            run: Box::new(move |meta| Box::pin(async move { worker.run(&meta, &question).await })),
            settle: Box::new(move |meta, outcome| {
                Box::pin(async move {
                    let settled = settler
                        .runtime
                        .settle_command(&meta, JOB_KIND, outcome)
                        .await;
                    drop(locks);
                    settled
                })
            }),
        }
    }

    async fn run(&self, context: &MessageContext, question: &Question) {
        let deadline = Instant::now() + self.settings.job_timeout;
        let paid_work = self
            .runtime
            .acquire_paid_work(context, ExecutionLane::Standard)
            .await;
        let Some(_paid_work) = paid_work else {
            return;
        };
        let checked = self
            .parts
            .guard
            .check(
                question.prompt.clone(),
                Source::ImagePrompt,
                Enforcement::Interactive,
            )
            .await;
        if let Err(error) = checked {
            self.runtime.guard_failure(context, &error).await;
            return;
        }
        let ask = Ask {
            context,
            prompt: &question.prompt,
            deadline,
        };
        let prepare = self.prepare(context, &question.sources, deadline);
        self.commands.ask_image(ask, prepare).await;
    }
}

fn report_unavailable(context: &MessageContext, missing: Missing<'_>) {
    tracing::info!(
        room_ref = %log_ref(&context.room_id),
        user_id = %log_ref(context.user_id.trim()),
        r#type = missing.message_type.trim(),
        thread_scope = context.thread_scope,
        attachment_present = missing.attachment_present,
        "referenced_image_unavailable"
    );
}
