use chatbot_platform::plaintext::{MAX_DISPLAY_NAME_SCAN_BYTES, strip_bidi_controls};
use chatbot_session::messages::{Catalog, Param};

pub const STATUS_UNAVAILABLE: &str = "확인 불가";
const DEFAULT_STATUS_NAME: &str = "사용자";
const MAX_STATUS_NAME_CHARS: usize = 40;
const COMPACT_TEMPLATE: &str = "bot.status.dashboard";
const WITH_HELP_TEMPLATE: &str = "bot.status.dashboard_with_help";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusSnapshot {
    pub thread: String,
    pub image: String,
    pub usage: String,
}

impl Default for StatusSnapshot {
    fn default() -> Self {
        Self {
            thread: STATUS_UNAVAILABLE.to_owned(),
            image: STATUS_UNAVAILABLE.to_owned(),
            usage: STATUS_UNAVAILABLE.to_owned(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Compact,
    WithHelp,
}

#[derive(Clone, Copy, Debug)]
pub struct Dashboard<'a> {
    messages: &'a Catalog,
    help: &'a str,
    room: &'a str,
}

impl<'a> Dashboard<'a> {
    pub const fn new(messages: &'a Catalog, help: &'a str) -> Self {
        Self {
            messages,
            help,
            room: "",
        }
    }

    #[must_use]
    pub const fn for_room(self, room: &'a str) -> Self {
        Self { room, ..self }
    }

    pub fn render(&self, sender_name: &str, layout: Layout, status: &StatusSnapshot) -> String {
        let name = sanitized_status_name(sender_name);
        let params: &[Param<'_>] = &[
            ("Name", &name),
            ("Thread", &status.thread),
            ("Image", &status.image),
            ("Usage", &status.usage),
            ("Help", &self.help),
        ];
        let with_help = match layout {
            Layout::WithHelp => self
                .messages
                .get_if_present(self.room, WITH_HELP_TEMPLATE, params),
            Layout::Compact => None,
        };
        with_help
            .or_else(|| {
                self.messages
                    .get_if_present(self.room, COMPACT_TEMPLATE, params)
            })
            .unwrap_or_else(|| self.help.to_owned())
    }
}

pub const fn on_off(enabled: bool) -> &'static str {
    if enabled { "ON" } else { "OFF" }
}

pub fn sanitized_status_name(sender_name: &str) -> String {
    let scanned = &sender_name[..sender_name.floor_char_boundary(MAX_DISPLAY_NAME_SCAN_BYTES)];
    let visible: String = strip_bidi_controls(scanned)
        .chars()
        .filter(|letter| !letter.is_control())
        .collect();
    let trimmed = visible.trim();
    let end = trimmed
        .char_indices()
        .nth(MAX_STATUS_NAME_CHARS)
        .map_or(trimmed.len(), |(index, _)| index);
    let name = trimmed[..end].trim_end();
    if name.is_empty() {
        DEFAULT_STATUS_NAME.to_owned()
    } else {
        name.to_owned()
    }
}
