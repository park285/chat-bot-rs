use std::future::Future;

use chatbot_commands::answer::{Ask, ImagePreparation};
use chatbot_commands::image::{self, UrlDownload};
use chatbot_features::draw;
use chatbot_features::media::DownloadLimit;
use chatbot_features::types::{JobOutcome, MessageContext};
use chatbot_state::inbox::{Outcome, Processing};

use crate::assembly::Generation;

use super::super::core::Handle;
use super::super::ports::Ports;

pub const DRAW_UNAVAILABLE_KEY: &str = "bot.draw.unavailable";
pub const DRAW_UNAVAILABLE_LOG: &str = "send_draw_unavailable_message_failed";

impl<P: Ports> image::Runtime for Handle<P> {
    type Commands = Generation<P>;

    async fn resolve_session(&self, context: &MessageContext) -> Option<MessageContext> {
        self.resolve_question_session(context).await
    }

    async fn download_image(&self, url: &str, limit: DownloadLimit) -> UrlDownload {
        self.media.download_image(url, limit).await
    }

    async fn settle_command(
        &self,
        context: &MessageContext,
        kind: &'static str,
        outcome: JobOutcome,
    ) -> Outcome {
        self.finalize_command(context, kind, outcome).await
    }
}

impl<P: Ports> image::Commands for Generation<P> {
    async fn ask_image<Prepare>(&self, ask: Ask<'_>, prepare: Prepare)
    where
        Prepare: Future<Output = ImagePreparation> + Send,
    {
        self.answer.ask_image(ask, prepare).await;
    }

    async fn draw(
        &self,
        processing: &Processing,
        context: &MessageContext,
        command: draw::Command,
    ) {
        if let Some(controller) = &self.draw {
            controller.handle(processing, context, command).await;
        } else {
            self.replies
                .send_message(context, DRAW_UNAVAILABLE_KEY, DRAW_UNAVAILABLE_LOG)
                .await;
        }
    }

    async fn has_previous_draw(&self, context: &MessageContext) -> Result<bool, draw::StateError> {
        match &self.draw {
            Some(controller) => controller.has_previous_state(context).await,
            None => Ok(false),
        }
    }
}
