use std::collections::HashMap;
use std::fmt::Write as _;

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
        let mut message = self
            .messages
            .get_in(&context.room_id, "bot.session.list_header", &[]);
        render(&mut message, &refs, &metadata);
        message.push_str(
            &self
                .messages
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

pub(super) fn render(
    output: &mut String,
    refs: &[SessionRef],
    metadata: &HashMap<String, SessionMetadata>,
) {
    for (index, entry) in refs.iter().enumerate() {
        if index != 0 {
            output.push('\n');
        }
        let row = metadata.get(&entry.session_id);
        let seq = row.map_or(0, |row| row.seq);
        write!(output, "[{seq}] ").expect("writing to a String cannot fail");
        let preview = row.map_or_default(|row| display_name(&row.preview));
        if preview.is_empty() {
            let id = entry.session_id.trim();
            if id.is_empty() {
                output.push_str("unknown");
            } else {
                output.extend(id.chars().take(FALLBACK_ID_CHARS));
                output.push(ELLIPSIS);
            }
        } else if let Some((cut, _)) = preview.char_indices().nth(PREVIEW_CHARS) {
            output.push_str(&preview[..cut]);
            output.push(ELLIPSIS);
        } else {
            output.push_str(&preview);
        }
        write_kst_stamp(output, entry.last_activity);
    }
}

fn write_kst_stamp(output: &mut String, at: Timestamp) {
    if let Some(local) = OffsetDateTime::from_unix_timestamp(at.unix_seconds())
        .ok()
        .and_then(in_kst)
    {
        write!(
            output,
            " ({:02}-{:02} {:02}:{:02})",
            u8::from(local.month()),
            local.day(),
            local.hour(),
            local.minute()
        )
        .expect("writing to a String cannot fail");
    } else {
        output.push_str(" (--)");
    }
}
