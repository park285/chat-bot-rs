use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use chatbot_commands::answer::Ask;
use chatbot_commands::image::Commands;
use chatbot_commands::question::Dashboard;
use chatbot_emoticon::parse::{AdminCommand, Command, EmoticonCommand};
use chatbot_features::types::{LockScope, Locker, MessageContext, PolicyReplier, ReplyPolicy};
use chatbot_inbox::Processing;
use chatbot_observability::Event;
use iris_client::webhook::ROOM_TYPE_DIRECT_CHAT;

use super::assembly::Service;
use super::commands::help::{HelpCards, QuestionHelp};
use super::commands::preferences::{ImageQuota, StatusBoard};
use super::commands::{emoticon, hangang, persona, stock};
use super::jobs::{ASK, CommandJob, STOCK};
use super::ports::Ports;
use super::queuefull::Notice;
use super::scope::Attribution;

pub const DIRECT_CHAT_ONLY_REPLY: &str = "이 명령은 1:1 대화에서만 사용할 수 있습니다.";

type Pending<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

pub fn context_id_reply<'a>(meta: &MessageContext, value: &'a str) -> &'a str {
    if meta
        .room_type
        .trim()
        .eq_ignore_ascii_case(ROOM_TYPE_DIRECT_CHAT)
    {
        value
    } else {
        DIRECT_CHAT_ONLY_REPLY
    }
}

pub struct Dispatch<'a> {
    pub processing: &'a Processing,
    pub meta: &'a mut MessageContext,
    pub question: &'a str,
}

impl<P: Ports> Service<P> {
    pub fn dispatch<'a>(
        &'a self,
        Dispatch {
            processing,
            meta,
            question,
        }: Dispatch<'a>,
        command: Command<'a>,
    ) -> Pending<'a> {
        let image = &self.controllers.image;
        let profiles = &self.controllers.profiles;
        let chats = &self.controllers.chats;
        let sessions = &self.handle.sessions;
        match command {
            Command::AskUsage => Box::pin(self.ask_usage(meta, false)),
            Command::AskUsageText => Box::pin(self.ask_usage(meta, true)),
            Command::Ask(_) => Box::pin(self.ask(processing, meta, question)),
            Command::RoomId => {
                Box::pin(self.context_id(meta, &meta.room_id, "send_room_id_failed"))
            }
            Command::UserId => {
                Box::pin(self.context_id(meta, &meta.user_id, "send_user_id_failed"))
            }
            Command::ThreadRepliesOn => Box::pin(self.toggle_thread_replies(meta, true)),
            Command::ThreadRepliesOff => Box::pin(self.toggle_thread_replies(meta, false)),
            Command::AskImage(_) => Box::pin(image.ask_without_image(meta)),
            Command::AskImageTip => Box::pin(image.tip(meta)),
            Command::DrawImage(prompt) => Box::pin(self.draw(processing, meta, prompt)),
            Command::DrawImageTip => Box::pin(self.draw_usage(meta)),
            Command::Profile(prompt) => Box::pin(profiles.profile(meta, prompt)),
            Command::ProfileTip => Box::pin(profiles.profile_usage(meta)),
            Command::Who(prompt) => Box::pin(profiles.who(meta, prompt)),
            Command::WhoTip => Box::pin(profiles.who_usage(meta)),
            Command::NickSearch(prompt) => Box::pin(profiles.nick_search(meta, prompt)),
            Command::NickSearchTip => Box::pin(profiles.nick_search_usage(meta)),
            Command::DesignatedList => Box::pin(profiles.designated_list(meta)),
            Command::DesignatedSearch(prompt) => Box::pin(profiles.designated_search(meta, prompt)),
            Command::Reset => Box::pin(sessions.reset(meta)),
            Command::Admin(admin) => Box::pin(self.admin(meta, admin)),
            Command::Hangang => Box::pin(self.hangang(meta)),
            Command::Emoticon(command) => Box::pin(self.emoticon(meta, command)),
            Command::Stock(prompt) => Box::pin(self.stock(processing, meta, prompt)),
            Command::StockTip => Box::pin(self.stock(processing, meta, "")),
            Command::ChatSummary => Box::pin(self.chat_summary(processing, meta)),
            Command::ChatVolume => Box::pin(chats.handle_chat_volume(meta)),
            Command::ChatStats(prompt) => Box::pin(chats.handle_chat_stats(meta, prompt)),
            Command::SessionList => Box::pin(sessions.list(meta)),
            Command::SessionLoad(prompt) => Box::pin(sessions.load(meta, prompt)),
            Command::SessionNew => Box::pin(sessions.create(meta)),
            Command::SessionDelete(prompt) => Box::pin(sessions.delete(meta, prompt)),
            Command::SessionPin(prompt) => Box::pin(sessions.pin(meta, prompt)),
            Command::SessionUnpin(prompt) => Box::pin(sessions.unpin(meta, prompt)),
            Command::PersonaStatus => Box::pin(self.persona_status(meta)),
            Command::PersonaSet(prompt) => Box::pin(self.persona_set(meta, prompt)),
        }
    }

    async fn admin(&self, meta: &MessageContext, admin: AdminCommand<'_>) {
        self.controllers.admin.handle(meta, &admin).await;
    }

    async fn persona_status(&self, meta: &mut MessageContext) {
        persona::persona_status(&self.handle.replies, &self.handle.preferences, meta).await;
    }

    async fn persona_set(&self, meta: &mut MessageContext, prompt: &str) {
        let handle = &self.handle;
        Attribution::report(
            persona::persona_set(&handle.replies, &handle.preferences, meta, prompt).await,
        );
    }

    async fn hangang(&self, meta: &MessageContext) {
        hangang::hangang(&self.handle.replies, self.extras.hangang.as_ref(), meta).await;
    }

    async fn emoticon(&self, meta: &MessageContext, command: EmoticonCommand<'_>) {
        emoticon::emoticon(&self.handle.replies, &self.extras.emoticons, meta, command).await;
    }

    async fn context_id(&self, meta: &MessageContext, value: &str, failure_log: &'static str) {
        let policy = ReplyPolicy::new(failure_log);
        self.handle
            .replies
            .send_reply_with_policy(meta, context_id_reply(meta, value), policy)
            .await;
    }

    async fn toggle_thread_replies(&self, meta: &mut MessageContext, enabled: bool) {
        let outcome = self
            .handle
            .preferences
            .toggle_thread_replies(&self.handle.replies, meta, enabled)
            .await;
        Attribution::report(outcome);
    }

    async fn ask_usage(&self, meta: &mut MessageContext, text_only: bool) {
        let handle = &self.handle;
        let board = StatusBoard {
            preferences: &handle.preferences,
            usage: &handle.questions,
            dashboard: Dashboard::new(handle.replies.messages(), &self.extras.help_text),
            quota: ImageQuota {
                enforcer: handle.quota.as_deref(),
                exempt: handle.access.quota_exempt(meta),
            },
        };
        let cards = self.extras.help.as_ref().map(|help| HelpCards {
            cards: &help.cards,
            gate: &help.gate,
        });
        let help = QuestionHelp {
            replies: &handle.replies,
            board,
            cards,
        };
        Attribution::report(help.ask_usage(meta, text_only).await);
    }

    async fn ask(&self, processing: &Processing, meta: &MessageContext, prompt: &str) {
        let timeout = self.handle.options.ask_lock_timeout();
        let Some(lock) = self
            .handle
            .acquire_lock(meta, LockScope::Ask, timeout)
            .await
        else {
            return;
        };
        let Some(meta) = self.handle.resolve_question_session(meta).await else {
            return;
        };
        let prompt = prompt.to_owned();
        let budget = self.handle.options.command.ask_timeout;
        let job = CommandJob {
            kind: ASK,
            timeout: budget,
            lock,
            run: move |service: Self, meta: MessageContext| async move {
                service.answer_ask(&meta, &prompt, budget).await;
            },
        };
        if self.submit_command(processing, &meta, job).await {
            self.handle.replies.metrics().count(Event::BotAskAccepted);
            return;
        }
        let notice = Notice {
            message_key: "bot.errors.queue_full",
            failure_log: "send_ask_queue_full_message_failed",
        };
        self.handle
            .notices
            .notify(&self.handle.replies, &meta, notice)
            .await;
    }

    async fn answer_ask(&self, meta: &MessageContext, prompt: &str, budget: Duration) {
        let ask = Ask {
            context: meta,
            prompt,
            deadline: tokio::time::Instant::now() + budget,
        };
        self.controllers.generation.answer.ask(ask).await;
    }

    async fn draw(&self, processing: &Processing, meta: &MessageContext, prompt: &str) {
        let command = chatbot_draw::Command {
            prompt: prompt.to_owned(),
            base: chatbot_draw::Base::Previous,
        };
        self.controllers
            .generation
            .draw(processing, meta, command)
            .await;
    }

    async fn draw_usage(&self, meta: &MessageContext) {
        match &self.controllers.generation.draw {
            Some(controller) => controller.usage(meta).await,
            None => {
                self.handle
                    .replies
                    .send_message(meta, "bot.draw.usage", "send_draw_usage_message_failed")
                    .await;
            }
        }
    }

    async fn chat_summary(&self, processing: &Processing, meta: &MessageContext) {
        let timeout = self.handle.options.summary_lock_timeout();
        let Some(lock) = self
            .handle
            .acquire_lock(meta, LockScope::Summary, timeout)
            .await
        else {
            return;
        };
        self.controllers
            .chats
            .handle_chat_summary(processing, meta, lock)
            .await;
    }

    async fn stock(&self, processing: &Processing, meta: &MessageContext, prompt: &str) {
        let meta = stock::stock_context(meta);
        let configured = self.extras.stock.is_some();
        let query = match stock::admit_stock(&self.handle.replies, configured, &meta, prompt).await
        {
            Ok(query) => query,
            Err(outcome) => return Attribution::report(outcome),
        };
        let job = CommandJob {
            kind: STOCK,
            timeout: self.handle.options.command.stock_timeout,
            lock: (),
            run: move |service: Self, meta: MessageContext| async move {
                service.run_stock(&meta, &query).await;
            },
        };
        if self.submit_command(processing, &meta, job).await {
            return;
        }
        let notice = Notice {
            message_key: "bot.errors.queue_full",
            failure_log: "send_stock_queue_full_message_failed",
        };
        self.handle
            .notices
            .notify(&self.handle.replies, &meta, notice)
            .await;
    }

    async fn run_stock(&self, meta: &MessageContext, query: &str) {
        let (Some(cards), Some(stage)) = (self.extras.stock.as_ref(), Attribution::stage()) else {
            return;
        };
        let job = stock::StockJob {
            replies: &self.handle.replies,
            cards,
        };
        let outcome = job.run(meta, query, &stage).await;
        stage.report(outcome);
    }
}
