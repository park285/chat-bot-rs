INSERT INTO chat_summary_deliveries (
    canonical_message_id, client_request_id, room_id, user_id, thread_id, target_cursor,
    expected_revision, operation, state, updated_at, inbox_id
)
SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'sending', ?9, ?10
WHERE CASE WHEN ?10 IS NULL THEN NOT EXISTS (
    SELECT 1 FROM iris_webhook_inbox WHERE scope = 'chatbotrs' AND message_id = ?1
) ELSE EXISTS (
    SELECT 1 FROM chatbot_webhook_inbox_metadata WHERE inbox_id = ?10 AND command_effect = 'summary'
) END
AND ?7 = coalesce((
    SELECT revision FROM chat_summary_cursors
    WHERE room_id = ?3 AND user_id = ?4 AND thread_id = ?5
), 0)
AND NOT EXISTS (
    SELECT 1 FROM chat_summary_deliveries
    WHERE room_id = ?3 AND user_id = ?4 AND thread_id = ?5 AND state = 'confirmed'
)
