use std::collections::HashMap;

use chatbot_features::types::{MessageContext, in_kst};
use chatbot_platform::plaintext::display_name;
use chatbot_session::memoryv2::memtypes::Timestamp;
use chatbot_session::{SessionMetadata, SessionRef};
use time::OffsetDateTime;

use super::{Controller, Runtime, owner};

const PREVIEW_CHARS: usize = 40;
const FALLBACK_ID_CHARS: usize = 8;
const ELLIPSIS: char = '\u{2026}';

impl<R: Runtime> Controller<R> {
    pub async fn list(&self, context: &MessageContext) {
        let listed = self
            .stores
            .catalog
            .list_sessions(owner(context), self.limits.max_list)
            .await;
        let refs = match listed {
            Ok(refs) => refs,
            Err(error) => {
                tracing::warn!(room = %context.room_id, error = &error as &(dyn std::error::Error + 'static), "session_list_failed");
                let failed = "bot.session.errors.list_failed";
                return self
                    .reply_key(context, failed, "send_session_list_error_message_failed")
                    .await;
            }
        };
        if refs.is_empty() {
            let empty = "bot.session.list_empty";
            return self
                .reply_key(context, empty, "send_session_list_empty_message_failed")
                .await;
        }
        let metadata = self.list_metadata(context, &refs).await;
        let message = format!(
            "{}{}{}",
            self.messages
                .get_in(&context.room_id, "bot.session.list_header", &[]),
            render(&refs, &metadata),
            self.messages
                .get_in(&context.room_id, "bot.session.list_footer", &[]),
        );
        self.reply(context, &message, "send_session_list_message_failed")
            .await;
    }

    async fn list_metadata(
        &self,
        context: &MessageContext,
        refs: &[SessionRef],
    ) -> HashMap<String, SessionMetadata> {
        let ids: Vec<String> = refs.iter().map(|entry| entry.session_id.clone()).collect();
        match self.stores.metadata.get_by_session_ids(&ids).await {
            Ok(rows) => rows
                .into_iter()
                .map(|row| (row.session_id.clone(), row))
                .collect(),
            Err(error) => {
                tracing::warn!(room = %context.room_id, error = &error as &(dyn std::error::Error + 'static), "session_list_metadata_failed");
                HashMap::new()
            }
        }
    }
}

pub(super) fn render(refs: &[SessionRef], metadata: &HashMap<String, SessionMetadata>) -> String {
    refs.iter()
        .map(|entry| line(entry, metadata.get(&entry.session_id)))
        .collect::<Vec<_>>()
        .join("\n")
}

fn line(entry: &SessionRef, metadata: Option<&SessionMetadata>) -> String {
    let seq = metadata.map_or(0, |row| row.seq);
    let preview = metadata
        .map(|row| display_name(&row.preview))
        .filter(|preview| !preview.is_empty())
        .map_or_else(
            || fallback_preview(&entry.session_id),
            |preview| shortened(&preview, PREVIEW_CHARS),
        );
    format!("[{seq}] {preview} ({})", kst_stamp(entry.last_activity))
}

fn fallback_preview(session_id: &str) -> String {
    let session_id = session_id.trim();
    if session_id.is_empty() {
        return "unknown".to_owned();
    }
    let mut preview: String = session_id.chars().take(FALLBACK_ID_CHARS).collect();
    preview.push(ELLIPSIS);
    preview
}

fn shortened(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((cut, _)) => {
            let mut short = text[..cut].to_owned();
            short.push(ELLIPSIS);
            short
        }
        None => text.to_owned(),
    }
}

fn kst_stamp(at: Timestamp) -> String {
    OffsetDateTime::from_unix_timestamp(at.unix_seconds())
        .ok()
        .and_then(in_kst)
        .map_or_else(
            || "--".to_owned(),
            |local| {
                format!(
                    "{:02}-{:02} {:02}:{:02}",
                    u8::from(local.month()),
                    local.day(),
                    local.hour(),
                    local.minute()
                )
            },
        )
}
