INSERT INTO chat_summary_cursors (room_id, user_id, thread_id, last_message_id, updated_at)
VALUES (?1, ?2, ?3, ?4, ?5)
ON CONFLICT (room_id, user_id, thread_id)
DO UPDATE SET
    last_message_id = max(chat_summary_cursors.last_message_id, excluded.last_message_id),
    updated_at = excluded.updated_at,
    revision = chat_summary_cursors.revision + 1
