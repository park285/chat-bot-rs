use chatbot_features::types::ReplyPolicy;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notice {
    pub key: &'static str,
    pub failure_log: &'static str,
}

impl Notice {
    const fn new(key: &'static str, failure_log: &'static str) -> Self {
        Self { key, failure_log }
    }

    pub(super) const fn policy(self) -> ReplyPolicy {
        ReplyPolicy::new(self.failure_log)
    }
}

pub const USAGE: Notice = Notice::new("bot.image.usage", "send_image_usage_message_failed");

pub const DOWNLOAD_FAILED: Notice = Notice::new(
    "bot.image.download_failed",
    "send_image_download_failure_message_failed",
);

pub const MULTIPLE_REFERENCES: Notice = Notice::new(
    "bot.draw.multiple_references_unsupported",
    "send_draw_multiple_references_unsupported_failed",
);

pub const IMAGE_REFERENCE_UNAVAILABLE: Notice = Notice::new(
    "bot.image.reference_unavailable",
    "send_image_reference_unavailable_message_failed",
);

pub const DRAW_REFERENCE_UNAVAILABLE: Notice = Notice::new(
    "bot.draw.reference_unavailable",
    "send_draw_reference_unavailable_message_failed",
);
