INSERT INTO chatbot_webhook_inbox_metadata (inbox_id)
SELECT id FROM iris_webhook_inbox WHERE scope = ?1 AND message_id = ?2
RETURNING (SELECT inbox.created_at FROM iris_webhook_inbox AS inbox WHERE inbox.id = inbox_id)
