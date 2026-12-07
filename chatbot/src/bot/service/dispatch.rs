use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use iris_client::webhook::ROOM_TYPE_DIRECT_CHAT;

use crate::bot::answer::Ask;
use crate::bot::draw;
use crate::bot::parse::{AdminCommand, Command};
use crate::bot::question::Dashboard;
use crate::bot::types::{LockScope, Locker, MessageContext, PolicyReplier, ReplyPolicy};
use crate::inbox::Processing;
use crate::platform::observability::Event;

use super::assembly::Service;
use super::commands::help::{HelpCards, QuestionHelp};
use super::commands::preferences::{ImageQuota, StatusBoard};
use super::commands::{convert, emoticon, hangang, persona, stock};
use super::jobs::{ASK, CommandJob, STOCK};
use super::ports::Ports;
use super::queuefull::Notice;
use super::scope::Attribution;

pub use route::{
    ChatRoute, CoreRoute, DrawRoute, ImageRoute, ProfileRoute, QuestionRoute, Route, SessionRoute,
};

mod route;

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
    pub async fn dispatch(&self, dispatch: Dispatch<'_>, command: Command<'_>) -> bool {
        let Some(route) = Route::of(command) else {
            return false;
        };
        let Dispatch {
            processing,
            meta,
            question,
        } = dispatch;
        let pending: Pending<'_> = match route {
            Route::Question(QuestionRoute::Ask) => Box::pin(self.ask(processing, meta, question)),
            Route::Question(QuestionRoute::Usage { text_only }) => {
                Box::pin(self.ask_usage(meta, text_only))
            }
            Route::Core(route) => self.core(processing, meta, route),
            Route::Image(ImageRoute::Ask) => {
                Box::pin(self.controllers.image.ask_without_image(meta))
            }
            Route::Image(ImageRoute::Usage) => Box::pin(self.controllers.image.tip(meta)),
            Route::Draw(route) => Box::pin(self.draw(processing, meta, route)),
            Route::Profile(route) => self.profile(meta, route),
            Route::Session(route) => self.session(meta, route),
            Route::Chat(route) => Box::pin(self.chat(processing, meta, route)),
            Route::Admin(admin) => Box::pin(self.admin(meta, admin)),
        };
        pending.await;
        true
    }

    async fn admin(&self, meta: &MessageContext, admin: AdminCommand<'_>) {
        self.controllers.admin.handle(meta, &admin).await;
    }

    fn core<'a>(
        &'a self,
        processing: &'a Processing,
        meta: &'a mut MessageContext,
        route: CoreRoute<'a>,
    ) -> Pending<'a> {
        let replies = &self.handle.replies;
        let preferences = &self.handle.preferences;
        match route {
            CoreRoute::RoomId => {
                Box::pin(self.context_id(meta, &meta.room_id, "send_room_id_failed"))
            }
            CoreRoute::UserId => {
                Box::pin(self.context_id(meta, &meta.user_id, "send_user_id_failed"))
            }
            CoreRoute::ThreadReplies(enabled) => {
                Box::pin(self.toggle_thread_replies(meta, enabled))
            }
            CoreRoute::PersonaStatus => Box::pin(async move {
                persona::persona_status(replies, preferences, meta).await;
            }),
            CoreRoute::PersonaSet(prompt) => Box::pin(async move {
                Attribution::report(persona::persona_set(replies, preferences, meta, prompt).await);
            }),
            CoreRoute::Hangang => Box::pin(async move {
                hangang::hangang(replies, self.extras.hangang.as_ref(), meta).await;
            }),
            CoreRoute::Emoticon(command) => Box::pin(async move {
                emoticon::emoticon(replies, &self.extras.emoticons, meta, command).await;
            }),
            CoreRoute::Convert(prompt) => Box::pin(async move {
                convert::convert(replies, meta, prompt).await;
            }),
            CoreRoute::ConvertUsage => Box::pin(async move {
                convert::convert_tip(replies, meta).await;
            }),
            CoreRoute::Stock(prompt) => Box::pin(self.stock(processing, meta, prompt)),
        }
    }

    fn profile<'a>(&'a self, meta: &'a MessageContext, route: ProfileRoute<'a>) -> Pending<'a> {
        let profiles = &self.controllers.profiles;
        match route {
            ProfileRoute::Profile(prompt) => Box::pin(profiles.profile(meta, prompt)),
            ProfileRoute::ProfileUsage => Box::pin(profiles.profile_usage(meta)),
            ProfileRoute::Who(prompt) => Box::pin(profiles.who(meta, prompt)),
            ProfileRoute::WhoUsage => Box::pin(profiles.who_usage(meta)),
            ProfileRoute::NickSearch(prompt) => Box::pin(profiles.nick_search(meta, prompt)),
            ProfileRoute::NickSearchUsage => Box::pin(profiles.nick_search_usage(meta)),
            ProfileRoute::DesignatedList => Box::pin(profiles.designated_list(meta)),
            ProfileRoute::DesignatedSearch(prompt) => {
                Box::pin(profiles.designated_search(meta, prompt))
            }
        }
    }

    fn session<'a>(&'a self, meta: &'a mut MessageContext, route: SessionRoute<'a>) -> Pending<'a> {
        let sessions = &self.handle.sessions;
        match route {
            SessionRoute::Reset => Box::pin(sessions.reset(meta)),
            SessionRoute::List => Box::pin(sessions.list(meta)),
            SessionRoute::Load(prompt) => Box::pin(sessions.load(meta, prompt)),
            SessionRoute::New => Box::pin(sessions.create(meta)),
            SessionRoute::Delete(prompt) => Box::pin(sessions.delete(meta, prompt)),
            SessionRoute::Pin(prompt) => Box::pin(sessions.pin(meta, prompt)),
            SessionRoute::Unpin(prompt) => Box::pin(sessions.unpin(meta, prompt)),
        }
    }

    async fn chat(&self, processing: &Processing, meta: &MessageContext, route: ChatRoute<'_>) {
        let chats = &self.controllers.chats;
        match route {
            ChatRoute::Summary => self.chat_summary(processing, meta).await,
            ChatRoute::Volume => chats.handle_chat_volume(meta).await,
            ChatRoute::Stats(prompt) => chats.handle_chat_stats(meta, prompt).await,
        }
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
        let Some(meta) = self.handle.resolve_question_session(meta).await else {
            return;
        };
        let timeout = self.handle.options.ask_lock_timeout();
        let Some(lock) = self
            .handle
            .acquire_lock(&meta, LockScope::Ask, timeout)
            .await
        else {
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
        self.controllers.answer.ask(ask).await;
    }

    async fn draw(&self, processing: &Processing, meta: &MessageContext, route: DrawRoute<'_>) {
        let replies = &self.handle.replies;
        match (&self.controllers.draw, route) {
            (Some(controller), DrawRoute::Create(prompt)) => {
                let command = draw::Command {
                    prompt: prompt.to_owned(),
                    base: draw::Base::Previous,
                };
                controller.handle(processing, meta, command).await;
            }
            (Some(controller), DrawRoute::Usage) => controller.usage(meta).await,
            (None, DrawRoute::Create(_)) => {
                replies
                    .send_message(
                        meta,
                        "bot.draw.unavailable",
                        "send_draw_unavailable_message_failed",
                    )
                    .await;
            }
            (None, DrawRoute::Usage) => {
                replies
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
